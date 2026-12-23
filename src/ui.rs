use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::env;
use std::fs;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use gdk::keys::constants as keys;
use gdk_pixbuf::prelude::PixbufLoaderExt;
use gdk_pixbuf::{Pixbuf, PixbufLoader};
use gtk::prelude::*;
use ksni::blocking::TrayMethods as _;

use crate::config::{
    is_autostart_enabled, load_config, lock, migrate_autostart_if_needed, normalize_url,
    save_config, set_autostart_enabled, sha256_bytes, sha256_hex, sock_path, Config,
    MAX_IMAGE_BYTES, MAX_IMAGE_DIM, MAX_IMAGE_PIXELS, MAX_TEXT_BYTES,
};
use crate::icons::{
    svg_icon_button, svg_icon_toggle_button, svg_icon_toggle_button_switchable, Icon,
};
use crate::picker::{filter_items, EMOJIS, SYMBOLS};
use crate::store::{is_meaningful_html, is_meaningful_rtf, ClipRow, LastDigests, Store};
use crate::sync::{probe_gboard_routes, spawn_sync_worker, SyncCmd};
use crate::theme::{
    apply_theme, draw_rounded_rect, load_app_icon_pixbuf, load_tray_icon_pixmap, parse_hex_color,
    position_window, resize_edge_at,
};
use crate::tray::{
    clear_ui_drainer, send_ipc, set_ui_drainer, start_ipc_server, LinclipTray, UiBus, UiEvent,
};

fn pixbuf_png_digest(pb: &Pixbuf) -> Option<(Vec<u8>, String)> {
    let png = pb.save_to_bufferv("png", &[]).ok()?;
    if png.is_empty() || png.len() > MAX_IMAGE_BYTES {
        return None;
    }
    let mut tagged = Vec::with_capacity(4 + png.len());
    tagged.extend_from_slice(b"img:");
    tagged.extend_from_slice(&png);
    Some((png, sha256_bytes(&tagged)))
}

fn decode_clipboard_text(bytes: &[u8]) -> Option<String> {
    if bytes.is_empty() || bytes.len() > MAX_TEXT_BYTES.saturating_mul(2) {
        return None;
    }
    let decoded = if bytes.len() >= 2 && bytes[0] == 0xFF && bytes[1] == 0xFE {
        let units: Vec<u16> = bytes[2..]
            .chunks_exact(2)
            .map(|c| u16::from_le_bytes([c[0], c[1]]))
            .collect();
        String::from_utf16_lossy(&units)
    } else if bytes.len() >= 2 && bytes[0] == 0xFE && bytes[1] == 0xFF {
        let units: Vec<u16> = bytes[2..]
            .chunks_exact(2)
            .map(|c| u16::from_be_bytes([c[0], c[1]]))
            .collect();
        String::from_utf16_lossy(&units)
    } else {
        let mut slice = bytes;
        while slice.ends_with(&[0]) {
            slice = &slice[..slice.len() - 1];
        }
        let s = std::str::from_utf8(slice).ok()?;
        s.strip_prefix('\u{FEFF}').unwrap_or(s).to_string()
    };
    let trimmed = decoded.trim_end_matches('\0');
    if trimmed.trim().is_empty() || trimmed.len() > MAX_TEXT_BYTES {
        return None;
    }
    Some(trimmed.to_string())
}

fn read_clipboard_target_text(clipboard: &gtk::Clipboard, atom_name: &str) -> Option<String> {
    let atom = gdk::Atom::intern(atom_name);
    let sel = clipboard.wait_for_contents(&atom)?;
    decode_clipboard_text(&sel.data())
}

fn set_item_on_clipboard(
    item: &ClipRow,
    last_digests: &Mutex<LastDigests>,
    clipboard: &gtk::Clipboard,
    plain_only: bool,
) -> bool {
    let copied = if item.kind == "image" {
        if let Some(ref p) = item.image_path {
            if let Ok(pb) = Pixbuf::from_file(p) {
                lock(last_digests).image = item.sha256.clone();
                clipboard.set_image(&pb);
                clipboard.store();
                true
            } else {
                false
            }
        } else {
            false
        }
    } else if plain_only || !item.has_rich_text() {
        lock(last_digests).text = Store::text_digest(&item.content, None, None);
        clipboard.set_text(&item.content);
        clipboard.store();
        true
    } else {
        lock(last_digests).text = item.sha256.clone();
        let mut targets = vec![
            gtk::TargetEntry::new("UTF8_STRING", gtk::TargetFlags::empty(), 0),
            gtk::TargetEntry::new("text/plain;charset=utf-8", gtk::TargetFlags::empty(), 0),
            gtk::TargetEntry::new("text/plain", gtk::TargetFlags::empty(), 0),
            gtk::TargetEntry::new("STRING", gtk::TargetFlags::empty(), 0),
            gtk::TargetEntry::new("TEXT", gtk::TargetFlags::empty(), 0),
        ];
        let has_html = item.has_meaningful_html();
        let has_rtf = item.has_meaningful_rtf();
        if has_html {
            targets.push(gtk::TargetEntry::new("text/html", gtk::TargetFlags::empty(), 1));
        }
        if has_rtf {
            targets.push(gtk::TargetEntry::new("text/rtf", gtk::TargetFlags::empty(), 2));
            targets.push(gtk::TargetEntry::new(
                "application/rtf",
                gtk::TargetFlags::empty(),
                2,
            ));
        }
        let plain_data = item.content.clone();
        let html_data = if has_html {
            item.html_content.clone()
        } else {
            None
        };
        let rtf_data = if has_rtf {
            item.rtf_content.clone()
        } else {
            None
        };
        let ok = clipboard.set_with_data(&targets, move |_, sel, info| match info {
            0 => {
                if !sel.set_text(&plain_data) {
                    sel.set(&sel.target(), 8, plain_data.as_bytes());
                }
            }
            1 => {
                if let Some(ref html) = html_data {
                    sel.set(&sel.target(), 8, html.as_bytes());
                }
            }
            2 => {
                if let Some(ref rtf) = rtf_data {
                    sel.set(&sel.target(), 8, rtf.as_bytes());
                }
            }
            _ => {}
        });
        if ok {
            clipboard.store();
        } else {
            lock(last_digests).text = Store::text_digest(&item.content, None, None);
            clipboard.set_text(&item.content);
            clipboard.store();
        }
        true
    };
    if copied {
        if let Some(display) = gdk::Display::default() {
            display.flush();
        }
    }
    copied
}

fn copy_item_to_clipboard(
    item: &ClipRow,
    store: &Store,
    last_digests: &Mutex<LastDigests>,
    clipboard: &gtk::Clipboard,
    plain_only: bool,
    reorder: bool,
) -> bool {
    if set_item_on_clipboard(item, last_digests, clipboard, plain_only) {
        if reorder {
            store.touch(item.id);
        }
        true
    } else {
        false
    }
}

fn capture_current_clipboard(
    clipboard: &gtk::Clipboard,
    store: &Store,
    cfg: &Config,
    last_digests: &Mutex<LastDigests>,
) -> (Vec<SyncCmd>, bool) {
    // Use a single targets round-trip instead of multiple blocking wait_is_* calls
    // so slow clipboard owners (browsers, IDEs, office apps) don't stall the UI.
    let Some(targets) = clipboard.wait_for_targets() else {
        return (Vec::new(), false);
    };

    let secret_hint = gdk::Atom::intern("x-kde-passwordManagerHint");
    if targets.contains(&secret_hint) {
        return (Vec::new(), false);
    }

    let has_text = [
        "UTF8_STRING",
        "STRING",
        "TEXT",
        "COMPOUND_TEXT",
        "text/plain",
        "text/plain;charset=utf-8",
        "text/plain;charset=UTF-8",
    ]
    .iter()
    .any(|name| targets.contains(&gdk::Atom::intern(name)));

    let has_html = targets.contains(&gdk::Atom::intern("text/html"));
    let rtf_atom_name = ["text/rtf", "application/rtf"]
        .iter()
        .copied()
        .find(|name| targets.contains(&gdk::Atom::intern(name)));

    let has_image = cfg.capture_images
        && [
            "image/png",
            "image/jpeg",
            "image/webp",
            "image/gif",
            "image/bmp",
            "image/tiff",
            "image/x-bmp",
        ]
        .iter()
        .any(|name| targets.contains(&gdk::Atom::intern(name)));

    let mut pushed_cmds = Vec::new();
    let mut changed = false;

    if !has_text {
        lock(last_digests).text.clear();
    }
    if !has_image {
        lock(last_digests).image.clear();
    }

    if has_text {
        if let Some(txt) = clipboard.wait_for_text() {
            let s = txt.to_string();
            if !s.trim().is_empty() && s.len() <= MAX_TEXT_BYTES {
                let html = if has_html {
                    read_clipboard_target_text(clipboard, "text/html")
                        .filter(|h| is_meaningful_html(h))
                } else {
                    None
                };
                let rtf = rtf_atom_name
                    .and_then(|name| read_clipboard_target_text(clipboard, name))
                    .filter(|r| is_meaningful_rtf(r));
                let d = Store::text_digest(&s, html.as_deref(), rtf.as_deref());
                let is_diff = {
                    let mut g = lock(last_digests);
                    if g.text != d {
                        g.text = d;
                        true
                    } else {
                        false
                    }
                };
                if is_diff {
                    changed = true;
                    let _is_new = store.upsert_text_rich(
                        &s,
                        html.as_deref(),
                        rtf.as_deref(),
                        "local",
                        cfg.max_items,
                    );
                    if cfg.auto_push && cfg.gboard_enabled {
                        pushed_cmds.push(SyncCmd::PushText(s));
                    }
                }
            }
        }
    }

    if has_image {
        if let Some(pb) = clipboard.wait_for_image() {
            if let Some((png, digest)) = pixbuf_png_digest(&pb) {
                let is_diff = {
                    let mut g = lock(last_digests);
                    if g.image != digest {
                        g.image = digest;
                        true
                    } else {
                        false
                    }
                };
                if is_diff {
                    if let Some((_, path_str, _is_new)) =
                        store.upsert_image(&png, "local", cfg.max_items)
                    {
                        changed = true;
                        if cfg.auto_push && cfg.gboard_enabled {
                            pushed_cmds.push(SyncCmd::PushImage(path_str));
                        }
                    }
                }
            }
        }
    }

    (pushed_cmds, changed)
}

fn trigger_auto_paste(ui_bus: UiBus) {
    thread::spawn(move || {
        // Give the window manager and target browser/app time to restore focus.
        thread::sleep(Duration::from_millis(220));
        let is_wayland = env::var("XDG_SESSION_TYPE")
            .map(|v| v.eq_ignore_ascii_case("wayland"))
            .unwrap_or(false);
        let tool = if is_wayland { "wtype" } else { "xdotool" };
        let res = if is_wayland {
            std::process::Command::new("wtype")
                .args(["-M", "ctrl", "v", "-m", "ctrl"])
                .status()
        } else {
            std::process::Command::new("xdotool")
                .args(["key", "--clearmodifiers", "ctrl+v"])
                .status()
        };
        match res {
            Ok(status) if !status.success() => {
                let code = status.code().unwrap_or(-1);
                ui_bus.send(UiEvent::Status(format!(
                    "Auto-paste failed ({tool} exit {code})"
                )));
            }
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
                ui_bus.send(UiEvent::Status(format!("Install {tool} for auto-paste")));
            }
            Err(err) => {
                ui_bus.send(UiEvent::Status(format!("Auto-paste error: {err}")));
            }
            Ok(_) => {}
        }
    });
}

fn make_setting_switch_row(title: &str, desc: &str, active: bool) -> (gtk::Box, gtk::Switch) {
    let row = gtk::Box::new(gtk::Orientation::Horizontal, 12);
    row.set_margin_top(10);
    row.set_margin_bottom(10);
    row.set_margin_start(13);
    row.set_margin_end(13);

    let info = gtk::Box::new(gtk::Orientation::Vertical, 2);
    let lbl_title = gtk::Label::new(Some(title));
    lbl_title.set_halign(gtk::Align::Start);
    lbl_title.set_xalign(0.0);
    lbl_title.style_context().add_class("setting-title");

    let lbl_desc = gtk::Label::new(Some(desc));
    lbl_desc.set_halign(gtk::Align::Start);
    lbl_desc.set_xalign(0.0);
    lbl_desc.set_line_wrap(true);
    lbl_desc.style_context().add_class("setting-desc");

    info.pack_start(&lbl_title, false, false, 0);
    info.pack_start(&lbl_desc, false, false, 0);

    let sw = gtk::Switch::new();
    sw.set_active(active);
    sw.set_valign(gtk::Align::Center);

    row.pack_start(&info, true, true, 0);
    row.pack_end(&sw, false, false, 0);
    (row, sw)
}

fn make_setting_spin_row(
    title: &str,
    desc: &str,
    value: f64,
    min: f64,
    max: f64,
    step: f64,
) -> (gtk::Box, gtk::SpinButton) {
    let row = gtk::Box::new(gtk::Orientation::Horizontal, 12);
    row.set_margin_top(10);
    row.set_margin_bottom(10);
    row.set_margin_start(13);
    row.set_margin_end(13);

    let info = gtk::Box::new(gtk::Orientation::Vertical, 2);
    let lbl_title = gtk::Label::new(Some(title));
    lbl_title.set_halign(gtk::Align::Start);
    lbl_title.set_xalign(0.0);
    lbl_title.style_context().add_class("setting-title");

    let lbl_desc = gtk::Label::new(Some(desc));
    lbl_desc.set_halign(gtk::Align::Start);
    lbl_desc.set_xalign(0.0);
    lbl_desc.set_line_wrap(true);
    lbl_desc.style_context().add_class("setting-desc");

    info.pack_start(&lbl_title, false, false, 0);
    info.pack_start(&lbl_desc, false, false, 0);

    let spin = gtk::SpinButton::with_range(min, max, step);
    spin.set_digits(0);
    spin.set_numeric(true);
    spin.set_value(value);
    spin.set_valign(gtk::Align::Center);
    spin.set_width_chars(5);

    row.pack_start(&info, true, true, 0);
    row.pack_end(&spin, false, false, 0);
    (row, spin)
}

fn make_section_label(text: &str) -> gtk::Label {
    let lbl = gtk::Label::new(Some(text));
    lbl.set_halign(gtk::Align::Start);
    lbl.set_margin_top(6);
    lbl.set_margin_bottom(2);
    lbl.set_margin_start(4);
    lbl.style_context().add_class("section-label");
    lbl
}

type RowStateList = Rc<RefCell<Vec<(gtk::Box, Rc<Cell<bool>>, Rc<Cell<bool>>)>>>;

fn update_row_actions(states: &[(gtk::Box, Rc<Cell<bool>>, Rc<Cell<bool>>)], selected: Option<i32>) {
    for (idx, (act_box, row_hov, btn_hov)) in states.iter().enumerate() {
        let show = row_hov.get() || btn_hov.get() || selected == Some(idx as i32);
        act_box.set_visible(show);
    }
}

fn open_tag_dialog(
    parent: &gtk::Window,
    current_tag: Option<&str>,
    modal_open: &Rc<Cell<bool>>,
    store: &Arc<Store>,
    cid: i64,
    ui_bus: &UiBus,
) {
    modal_open.set(true);
    let has_existing = current_tag.map(|t| !t.trim().is_empty()).unwrap_or(false);
    let title = if has_existing { "Edit tag" } else { "Add tag" };
    let dialog = gtk::Dialog::with_buttons(
        Some(title),
        Some(parent),
        gtk::DialogFlags::MODAL,
        &[
            ("Cancel", gtk::ResponseType::Cancel),
            ("Save tag", gtk::ResponseType::Accept),
        ],
    );
    if has_existing {
        dialog.add_button("Remove", gtk::ResponseType::Reject);
    }
    dialog.set_default_response(gtk::ResponseType::Accept);
    dialog.set_keep_above(true);
    dialog.set_default_size(300, -1);

    let area = dialog.content_area();
    area.set_spacing(8);
    area.set_margin_top(12);
    area.set_margin_bottom(8);
    area.set_margin_start(14);
    area.set_margin_end(14);

    let desc = gtk::Label::new(Some("Label this clip so you can remember & search it:"));
    desc.set_halign(gtk::Align::Start);
    desc.set_xalign(0.0);
    desc.set_line_wrap(true);
    desc.style_context().add_class("setting-desc");

    let entry = gtk::Entry::new();
    entry.set_placeholder_text(Some("e.g. API key, Wi-Fi, Address"));
    entry.set_max_length(32);
    entry.set_activates_default(true);
    entry.style_context().add_class("mintclip-input");
    if let Some(tag) = current_tag {
        entry.set_text(tag);
        entry.select_region(0, -1);
    }

    area.pack_start(&desc, false, false, 0);
    area.pack_start(&entry, false, false, 0);
    area.show_all();
    entry.grab_focus();

    let resp = dialog.run();
    let val = entry.text().to_string();
    dialog.close();
    modal_open.set(false);

    match resp {
        gtk::ResponseType::Accept => {
            store.set_tag(cid, &val);
            ui_bus.send(UiEvent::Refresh);
        }
        gtk::ResponseType::Reject => {
            store.set_tag(cid, "");
            ui_bus.send(UiEvent::Refresh);
        }
        _ => {}
    }
}

fn hook_action_hover<W: IsA<gtk::Widget>>(
    w: &W,
    btn_hov: &Rc<Cell<bool>>,
    row_states: &RowStateList,
    listbox: &gtk::ListBox,
) {
    w.add_events(gdk::EventMask::ENTER_NOTIFY_MASK | gdk::EventMask::LEAVE_NOTIFY_MASK);
    let bh1 = btn_hov.clone();
    let rs1 = row_states.clone();
    let lb1 = listbox.clone();
    w.connect_enter_notify_event(move |_, _| {
        bh1.set(true);
        let sel = lb1.selected_row().map(|r| r.index());
        update_row_actions(&rs1.borrow(), sel);
        glib::Propagation::Proceed
    });

    let bh2 = btn_hov.clone();
    let rs2 = row_states.clone();
    let lb2 = listbox.clone();
    w.connect_leave_notify_event(move |_, _| {
        bh2.set(false);
        let sel = lb2.selected_row().map(|r| r.index());
        update_row_actions(&rs2.borrow(), sel);
        glib::Propagation::Proceed
    });
}

pub(crate) fn run() {
    let args: Vec<String> = env::args().collect();
    if let Some(pos) = args.iter().position(|a| a == "--probe") {
        if let Some(url) = args.get(pos + 1) {
            probe_gboard_routes(url);
        } else {
            eprintln!("Usage: linclip --probe http://<phone-ip>:<port>");
            std::process::exit(2);
        }
        return;
    }

    let launched_by_autostart = env::var_os("DESKTOP_AUTOSTART_ID")
        .map(|v| !v.is_empty())
        .unwrap_or(false);
    let explicit_show = args.iter().any(|a| a == "--show");
    let start_hidden = !explicit_show
        && (launched_by_autostart
            || args
                .iter()
                .any(|a| matches!(a.as_str(), "--background" | "--hidden" | "--tray")));

    if start_hidden {
        if send_ipc("PING") {
            return;
        }
    } else if send_ipc("TOGGLE") {
        return;
    }

    if gtk::init().is_err() {
        eprintln!("Linclip could not connect to a graphical desktop session.");
        std::process::exit(1);
    }

    migrate_autostart_if_needed();

    let provider = gtk::CssProvider::new();
    if let Some(screen) = gdk::Screen::default() {
        gtk::StyleContext::add_provider_for_screen(
            &screen,
            &provider,
            gtk::STYLE_PROVIDER_PRIORITY_APPLICATION,
        );
    }

    let cfg = Arc::new(Mutex::new(load_config()));
    apply_theme(&provider, &lock(&cfg).theme_mode);
    let store = match Store::open() {
        Ok(store) => Arc::new(store),
        Err(err) => {
            eprintln!("Linclip could not open its history database: {err}");
            std::process::exit(1);
        }
    };
    let last_digests = Arc::new(Mutex::new(LastDigests::default()));
    let thumb_cache: Rc<RefCell<HashMap<String, (i32, Pixbuf)>>> =
        Rc::new(RefCell::new(HashMap::new()));
    let large_thumb_cache: Rc<RefCell<HashMap<String, Pixbuf>>> =
        Rc::new(RefCell::new(HashMap::new()));
    let filter_mode = Rc::new(RefCell::new(String::from("all")));
    let paused = Arc::new(AtomicBool::new(false));
    let modal_open = Rc::new(Cell::new(false));
    let menu_open = Rc::new(Cell::new(false));
    let menu_gen = Rc::new(Cell::new(0u64));
    let active_menu: Rc<RefCell<Option<gtk::Menu>>> = Rc::new(RefCell::new(None));
    let phone_paired = Rc::new(Cell::new(false));
    let phone_status_gen = Rc::new(Cell::new(0u64));
    let last_picker_status: Rc<RefCell<String>> = Rc::new(RefCell::new(String::new()));
    let alt_held = Rc::new(Cell::new(false));
    let last_focus_hide: Rc<Cell<Option<Instant>>> = Rc::new(Cell::new(None));
    let copied_flash_gen: Rc<Cell<u64>> = Rc::new(Cell::new(0));

    let clipboard = gtk::Clipboard::get(&gdk::SELECTION_CLIPBOARD);
    {
        let c = lock(&cfg).clone();
        let _ = capture_current_clipboard(&clipboard, &store, &c, &last_digests);
    }

    let (cmd_tx, cmd_rx) = mpsc::channel::<SyncCmd>();
    let ui_bus = UiBus::new();

    if !start_ipc_server(ui_bus.clone()) {
        if !start_hidden {
            let _ = send_ipc("TOGGLE");
        }
        return;
    }

    spawn_sync_worker(cfg.clone(), cmd_rx, ui_bus.clone());

    let tray_icons = load_tray_icon_pixmap();
    let tray_handle = Arc::new(
        LinclipTray {
            ui_bus: ui_bus.clone(),
            paused: paused.clone(),
            tray_icons,
        }
        .spawn()
        .ok(),
    );

    let win = gtk::Window::new(gtk::WindowType::Toplevel);
    win.set_title("Linclip");
    if let Some(icon_pb) = load_app_icon_pixbuf() {
        win.set_icon(Some(&icon_pb));
    }
    win.style_context().add_class("mintclip-popup");
    win.set_decorated(false);
    win.set_keep_above(true);
    win.set_accept_focus(true);
    win.set_focus_on_map(true);
    win.set_size_request(360, 400);
    win.set_default_size(410, 540);
    win.set_skip_taskbar_hint(true);
    win.add_events(
        gdk::EventMask::KEY_PRESS_MASK
            | gdk::EventMask::KEY_RELEASE_MASK
            | gdk::EventMask::FOCUS_CHANGE_MASK
            | gdk::EventMask::BUTTON_PRESS_MASK
            | gdk::EventMask::POINTER_MOTION_MASK
            | gdk::EventMask::LEAVE_NOTIFY_MASK,
    );
    // RGBA visual + app_paintable + Clear lets GTK clip smooth anti-aliased
    // rounded outer corners with zero sharp background pixels while
    // .mintclip-root paints the 100% solid opaque rounded window surface.
    if let Some(screen) = gdk::Screen::default() {
        if screen.is_composited() {
            if let Some(visual) = screen.rgba_visual() {
                win.set_visual(Some(&visual));
                win.set_app_paintable(true);
                win.style_context().add_class("composited");
                win.connect_draw(|_, cr| {
                    cr.set_operator(gtk::cairo::Operator::Clear);
                    let _ = cr.paint();
                    cr.set_operator(gtk::cairo::Operator::Over);
                    glib::Propagation::Proceed
                });
            }
        }
    }

    // Drag header to move, drag 7px edges/corners to resize
    win.connect_motion_notify_event(|w, ev| {
        let (width, height) = w.size();
        let (x, y) = ev.position();
        if let Some(gw) = WidgetExt::window(w) {
            let cursor = resize_edge_at(x, y, width, height).and_then(|(_, name)| {
                gdk::Display::default().and_then(|d| gdk::Cursor::from_name(&d, name))
            });
            gw.set_cursor(cursor.as_ref());
        }
        glib::Propagation::Proceed
    });
    win.connect_leave_notify_event(|w, ev| {
        if ev.detail() != gdk::NotifyType::Inferior {
            if let Some(gw) = WidgetExt::window(w) {
                gw.set_cursor(None);
            }
        }
        glib::Propagation::Proceed
    });
    win.connect_button_press_event(|w, ev| {
        if ev.button() == 1 {
            let (width, height) = w.size();
            let (x, y) = ev.position();
            let (rx, ry) = ev.root();
            if let Some((edge, _)) = resize_edge_at(x, y, width, height) {
                w.begin_resize_drag(edge, 1, rx as i32, ry as i32, ev.time());
                return glib::Propagation::Stop;
            }
            if y <= 46.0 {
                w.begin_move_drag(1, rx as i32, ry as i32, ev.time());
                return glib::Propagation::Stop;
            }
        }
        glib::Propagation::Proceed
    });

    let root = gtk::Box::new(gtk::Orientation::Vertical, 0);
    root.style_context().add_class("mintclip-root");
    win.add(&root);

    // Header Stack (non-homogeneous so Settings header stays compact)
    let header_stack = gtk::Stack::new();
    header_stack.set_homogeneous(false);
    root.pack_start(&header_stack, false, false, 0);

    let main_header = gtk::Box::new(gtk::Orientation::Vertical, 0);
    main_header.style_context().add_class("mintclip-header");

    let top_bar = gtk::Box::new(gtk::Orientation::Horizontal, 6);
    top_bar.style_context().add_class("top-bar");
    let mode_track = gtk::Box::new(gtk::Orientation::Horizontal, 2);
    mode_track.style_context().add_class("filter-track");
    mode_track.set_valign(gtk::Align::Center);
    let btn_mode_clips = gtk::ToggleButton::with_label("Clips");
    btn_mode_clips.set_active(true);
    let btn_mode_emoji = gtk::ToggleButton::with_label("Emoji");
    let btn_mode_symbols = gtk::ToggleButton::with_label("Symbols");
    for b in [&btn_mode_clips, &btn_mode_emoji, &btn_mode_symbols] {
        b.style_context().add_class("filter-tab");
        mode_track.pack_start(b, false, false, 0);
    }
    top_bar.pack_start(&mode_track, false, false, 0);

    let btn_search = svg_icon_toggle_button(Icon::Search, 16, "Search (Ctrl+F)");
    btn_search.style_context().add_class("header-icon-btn");
    top_bar.pack_start(&btn_search, false, false, 0);

    let btn_pin_win = svg_icon_toggle_button(
        Icon::Pin,
        16,
        "Keep window open when clicking outside",
    );
    let (btn_pause, pause_active_icon, pause_icon_sync) =
        svg_icon_toggle_button_switchable(Icon::Pause, 16, "Pause capture");
    let btn_clear = svg_icon_button(Icon::Clear, 16, "Clear all unpinned clips");
    let btn_settings = svg_icon_button(Icon::Settings, 16, "Settings");
    for b in [&btn_pin_win, &btn_pause] {
        b.style_context().add_class("header-icon-btn");
    }
    for b in [&btn_clear, &btn_settings] {
        b.style_context().add_class("header-icon-btn");
    }
    // Right-to-left pack order produces visual left-to-right: pin, pause, clear, settings.
    top_bar.pack_end(&btn_settings, false, false, 0);
    top_bar.pack_end(&btn_clear, false, false, 0);
    top_bar.pack_end(&btn_pause, false, false, 0);
    top_bar.pack_end(&btn_pin_win, false, false, 0);
    main_header.pack_start(&top_bar, false, false, 0);

    let search_entry = gtk::SearchEntry::new();
    search_entry.set_placeholder_text(Some("Search clips or tags…  Enter to paste"));
    search_entry.style_context().add_class("mintclip-search");
    search_entry.set_margin_start(12);
    search_entry.set_margin_end(12);
    search_entry.set_margin_bottom(6);
    search_entry.set_no_show_all(true);
    search_entry.set_visible(false);
    main_header.pack_start(&search_entry, false, false, 0);

    let filter_track = gtk::Box::new(gtk::Orientation::Horizontal, 2);
    filter_track.set_homogeneous(true);
    filter_track.style_context().add_class("filter-strip");
    let btn_all = gtk::ToggleButton::with_label("All");
    btn_all.set_active(true);
    let btn_pin = gtk::ToggleButton::with_label("Pinned");
    let btn_gboard = gtk::ToggleButton::with_label("Phone");
    let btn_imgs = gtk::ToggleButton::with_label("Images");
    for b in [&btn_all, &btn_pin, &btn_gboard, &btn_imgs] {
        b.style_context().add_class("filter-chip");
        filter_track.pack_start(b, true, true, 0);
    }
    main_header.pack_start(&filter_track, false, false, 0);
    header_stack.add_named(&main_header, "history");

    let settings_header = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    settings_header
        .style_context()
        .add_class("mintclip-settings-header");
    let btn_back = svg_icon_button(Icon::ArrowLeft, 16, "Back to Clipboard");
    btn_back.style_context().add_class("header-icon-btn");
    let settings_title = gtk::Label::new(Some("Settings"));
    settings_title.set_halign(gtk::Align::Start);
    settings_title.set_valign(gtk::Align::Center);
    settings_title.style_context().add_class("mintclip-title");
    settings_header.pack_start(&btn_back, false, false, 0);
    settings_header.pack_start(&settings_title, true, true, 0);
    header_stack.add_named(&settings_header, "settings");

    // Pause banner
    let pause_banner = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    pause_banner.style_context().add_class("pause-banner");
    pause_banner.set_no_show_all(true);
    let pause_lbl = gtk::Label::new(Some("Capture paused — new copies aren't saved"));
    pause_lbl.set_halign(gtk::Align::Start);
    let btn_resume_banner = gtk::Button::with_label("Resume");
    pause_banner.pack_start(&pause_lbl, true, true, 0);
    pause_banner.pack_end(&btn_resume_banner, false, false, 0);
    root.pack_start(&pause_banner, false, false, 0);

    // Content Stack (5px side margins allow smooth left/right edge resizing)
    let stack = gtk::Stack::new();
    stack.set_margin_start(5);
    stack.set_margin_end(5);
    root.pack_start(&stack, true, true, 0);

    let scroll = gtk::ScrolledWindow::new(gtk::Adjustment::NONE, gtk::Adjustment::NONE);
    scroll.set_kinetic_scrolling(true);
    scroll.set_overlay_scrolling(true);
    let listbox = gtk::ListBox::new();
    listbox.style_context().add_class("mintclip-list");
    listbox.set_selection_mode(gtk::SelectionMode::Single);
    let empty_state = gtk::Label::new(Some("No clips yet\nCopy text or an image to get started."));
    empty_state.set_justify(gtk::Justification::Center);
    empty_state.style_context().add_class("mintclip-subtitle");
    empty_state.show();
    listbox.set_placeholder(Some(&empty_state));
    scroll.add(&listbox);
    stack.add_named(&scroll, "history");

    let emoji_scroll = gtk::ScrolledWindow::new(gtk::Adjustment::NONE, gtk::Adjustment::NONE);
    emoji_scroll.set_policy(gtk::PolicyType::Never, gtk::PolicyType::Automatic);
    emoji_scroll.set_kinetic_scrolling(true);
    emoji_scroll.set_overlay_scrolling(true);
    let emoji_flow = gtk::FlowBox::new();
    emoji_flow.set_valign(gtk::Align::Start);
    emoji_flow.set_min_children_per_line(5);
    emoji_flow.set_max_children_per_line(8);
    emoji_flow.set_column_spacing(4);
    emoji_flow.set_row_spacing(4);
    emoji_flow.set_homogeneous(true);
    emoji_flow.set_selection_mode(gtk::SelectionMode::None);
    emoji_flow.style_context().add_class("picker-grid");
    emoji_scroll.add(&emoji_flow);
    stack.add_named(&emoji_scroll, "emoji");

    let symbol_scroll = gtk::ScrolledWindow::new(gtk::Adjustment::NONE, gtk::Adjustment::NONE);
    symbol_scroll.set_policy(gtk::PolicyType::Never, gtk::PolicyType::Automatic);
    symbol_scroll.set_kinetic_scrolling(true);
    symbol_scroll.set_overlay_scrolling(true);
    let symbol_flow = gtk::FlowBox::new();
    symbol_flow.set_valign(gtk::Align::Start);
    symbol_flow.set_min_children_per_line(5);
    symbol_flow.set_max_children_per_line(8);
    symbol_flow.set_column_spacing(4);
    symbol_flow.set_row_spacing(4);
    symbol_flow.set_homogeneous(true);
    symbol_flow.set_selection_mode(gtk::SelectionMode::None);
    symbol_flow.style_context().add_class("picker-grid");
    symbol_scroll.add(&symbol_flow);
    stack.add_named(&symbol_scroll, "symbols");

    // Settings Page
    let settings_box = gtk::Box::new(gtk::Orientation::Vertical, 6);
    settings_box.set_margin_top(8);
    settings_box.set_margin_bottom(14);
    settings_box.set_margin_start(6);
    settings_box.set_margin_end(6);

    // Section 1: Appearance
    settings_box.pack_start(&make_section_label("APPEARANCE"), false, false, 0);
    let appearance_card = gtk::Box::new(gtk::Orientation::Vertical, 0);
    appearance_card.style_context().add_class("settings-card");

    let theme_row = gtk::Box::new(gtk::Orientation::Horizontal, 12);
    theme_row.set_margin_top(10);
    theme_row.set_margin_bottom(10);
    theme_row.set_margin_start(13);
    theme_row.set_margin_end(13);
    let theme_info = gtk::Box::new(gtk::Orientation::Vertical, 2);
    let theme_title = gtk::Label::new(Some("Theme"));
    theme_title.set_halign(gtk::Align::Start);
    theme_title.style_context().add_class("setting-title");
    let theme_desc = gtk::Label::new(Some("Match system or pick Day / Night"));
    theme_desc.set_halign(gtk::Align::Start);
    theme_desc.style_context().add_class("setting-desc");
    theme_info.pack_start(&theme_title, false, false, 0);
    theme_info.pack_start(&theme_desc, false, false, 0);
    let theme_choice = gtk::ComboBoxText::new();
    theme_choice.append(Some("system"), "System");
    theme_choice.append(Some("light"), "Day");
    theme_choice.append(Some("dark"), "Night");
    theme_choice.set_active_id(Some(&lock(&cfg).theme_mode));
    theme_choice.set_valign(gtk::Align::Center);
    theme_row.pack_start(&theme_info, true, true, 0);
    theme_row.pack_end(&theme_choice, false, false, 0);
    appearance_card.pack_start(&theme_row, false, false, 0);

    appearance_card.pack_start(
        &gtk::Separator::new(gtk::Orientation::Horizontal),
        false,
        false,
        0,
    );

    let pos_row = gtk::Box::new(gtk::Orientation::Horizontal, 12);
    pos_row.set_margin_top(10);
    pos_row.set_margin_bottom(10);
    pos_row.set_margin_start(13);
    pos_row.set_margin_end(13);
    let pos_info = gtk::Box::new(gtk::Orientation::Vertical, 2);
    let pos_title = gtk::Label::new(Some("Window position"));
    pos_title.set_halign(gtk::Align::Start);
    pos_title.style_context().add_class("setting-title");
    let pos_desc = gtk::Label::new(Some("Center on screen or open near mouse cursor"));
    pos_desc.set_halign(gtk::Align::Start);
    pos_desc.style_context().add_class("setting-desc");
    pos_info.pack_start(&pos_title, false, false, 0);
    pos_info.pack_start(&pos_desc, false, false, 0);
    let pos_choice = gtk::ComboBoxText::new();
    pos_choice.append(Some("center"), "Center of screen");
    pos_choice.append(Some("cursor"), "Near mouse cursor");
    pos_choice.set_active_id(Some(&lock(&cfg).window_position));
    pos_choice.set_valign(gtk::Align::Center);
    pos_row.pack_start(&pos_info, true, true, 0);
    pos_row.pack_end(&pos_choice, false, false, 0);
    appearance_card.pack_start(&pos_row, false, false, 0);

    settings_box.pack_start(&appearance_card, false, false, 0);

    // Section 2: Behavior
    settings_box.pack_start(&make_section_label("BEHAVIOR"), false, false, 0);
    let behavior_card = gtk::Box::new(gtk::Orientation::Vertical, 0);
    behavior_card.style_context().add_class("settings-card");

    let (row_autostart, sw_autostart) = make_setting_switch_row(
        "Start automatically on login",
        "Run quietly in the background tray when you log in",
        is_autostart_enabled(),
    );
    let (row_focus, sw_focus) = make_setting_switch_row(
        "Click outside to close",
        "Hide popup when clicking another window",
        lock(&cfg).close_on_focus_out,
    );
    let (row_bg, sw_bg) = make_setting_switch_row(
        "Keep running in background",
        "Continue capturing after closing the window",
        lock(&cfg).keep_in_background,
    );
    let (row_paste, sw_autopaste) = make_setting_switch_row(
        "Auto-paste on select",
        "Paste into the previous app (xdotool on X11, wtype on wlroots)",
        lock(&cfg).auto_paste,
    );
    let (row_reorder, sw_reorder) = make_setting_switch_row(
        "Move pasted item to top",
        "Keep off to preserve clip positions (like Windows 11)",
        lock(&cfg).reorder_on_paste,
    );
    let (row_imgs, sw_imgs) = make_setting_switch_row(
        "Capture images & screenshots",
        "Save copied images to clip history",
        lock(&cfg).capture_images,
    );

    behavior_card.pack_start(&row_autostart, false, false, 0);
    behavior_card.pack_start(
        &gtk::Separator::new(gtk::Orientation::Horizontal),
        false,
        false,
        0,
    );
    behavior_card.pack_start(&row_focus, false, false, 0);
    behavior_card.pack_start(
        &gtk::Separator::new(gtk::Orientation::Horizontal),
        false,
        false,
        0,
    );
    behavior_card.pack_start(&row_bg, false, false, 0);
    behavior_card.pack_start(
        &gtk::Separator::new(gtk::Orientation::Horizontal),
        false,
        false,
        0,
    );
    behavior_card.pack_start(&row_paste, false, false, 0);
    behavior_card.pack_start(
        &gtk::Separator::new(gtk::Orientation::Horizontal),
        false,
        false,
        0,
    );
    behavior_card.pack_start(&row_reorder, false, false, 0);
    behavior_card.pack_start(
        &gtk::Separator::new(gtk::Orientation::Horizontal),
        false,
        false,
        0,
    );
    let (row_max_items, spin_max_items) = make_setting_spin_row(
        "Max history items",
        "Unpinned clips to keep before pruning (10–5000)",
        lock(&cfg).max_items as f64,
        10.0,
        5000.0,
        10.0,
    );

    behavior_card.pack_start(&row_imgs, false, false, 0);
    behavior_card.pack_start(
        &gtk::Separator::new(gtk::Orientation::Horizontal),
        false,
        false,
        0,
    );
    behavior_card.pack_start(&row_max_items, false, false, 0);
    settings_box.pack_start(&behavior_card, false, false, 0);

    // Section 3: Phone Clipboard
    settings_box.pack_start(
        &make_section_label("PHONE CLIPBOARD (WI-FI SYNC)"),
        false,
        false,
        0,
    );
    let phone_card = gtk::Box::new(gtk::Orientation::Vertical, 0);
    phone_card.style_context().add_class("settings-card");

    let phone_form = gtk::Box::new(gtk::Orientation::Vertical, 8);
    phone_form.set_margin_top(12);
    phone_form.set_margin_bottom(12);
    phone_form.set_margin_start(13);
    phone_form.set_margin_end(13);

    let phone_intro = gtk::Label::new(Some(
        "Enter the phone's Web Clipboard address and pair code. Keep both devices on the same Wi-Fi.",
    ));
    phone_intro.set_halign(gtk::Align::Start);
    phone_intro.set_xalign(0.0);
    phone_intro.set_line_wrap(true);
    phone_intro.style_context().add_class("setting-desc");
    phone_form.pack_start(&phone_intro, false, false, 0);

    let url_label = gtk::Label::new(Some("Portal Address"));
    url_label.set_halign(gtk::Align::Start);
    url_label.style_context().add_class("field-label");
    let url_entry = gtk::Entry::new();
    url_entry.set_text(&lock(&cfg).gboard_url);
    url_entry.set_placeholder_text(Some("http://192.168.1.24:8080"));
    url_entry.style_context().add_class("mintclip-input");
    let btn_open_portal = gtk::Button::with_label("Open official phone portal");
    btn_open_portal.style_context().add_class("secondary-btn");

    phone_form.pack_start(&url_label, false, false, 0);
    phone_form.pack_start(&url_entry, false, false, 0);
    phone_form.pack_start(&btn_open_portal, false, false, 0);

    let code_label = gtk::Label::new(Some("4-Digit Pairing Code"));
    code_label.set_halign(gtk::Align::Start);
    code_label.style_context().add_class("field-label");
    let pair_row = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    let code_entry = gtk::Entry::new();
    code_entry.set_placeholder_text(Some("••••"));
    code_entry.set_max_length(4);
    code_entry.set_width_chars(6);
    code_entry.set_alignment(0.5);
    code_entry.set_input_purpose(gtk::InputPurpose::Digits);
    code_entry.set_visibility(false);
    code_entry.set_text(&lock(&cfg).pairing_code);
    code_entry.style_context().add_class("mintclip-input");

    let btn_pair = gtk::Button::with_label("Pair bridge");
    btn_pair.style_context().add_class("suggested-action");

    let btn_disconnect = gtk::Button::with_label("Disconnect");
    btn_disconnect.style_context().add_class("secondary-btn");
    btn_disconnect.set_tooltip_text(Some("Disconnect and clear saved pairing code"));
    btn_disconnect
        .set_sensitive(lock(&cfg).gboard_enabled || !lock(&cfg).pairing_code.is_empty());

    pair_row.pack_start(&code_entry, false, false, 0);
    pair_row.pack_start(&btn_pair, true, true, 0);
    pair_row.pack_start(&btn_disconnect, false, false, 0);

    let pair_error_lbl = gtk::Label::new(Some(""));
    pair_error_lbl.set_halign(gtk::Align::Start);
    pair_error_lbl.set_xalign(0.0);
    pair_error_lbl.set_line_wrap(true);
    pair_error_lbl.set_line_wrap_mode(gtk::pango::WrapMode::WordChar);
    pair_error_lbl.set_max_width_chars(38);
    pair_error_lbl.style_context().add_class("error-text");
    pair_error_lbl.set_no_show_all(true);

    phone_form.pack_start(&code_label, false, false, 0);
    phone_form.pack_start(&pair_row, false, false, 0);
    phone_form.pack_start(&pair_error_lbl, false, false, 0);

    phone_card.pack_start(&phone_form, false, false, 0);
    phone_card.pack_start(
        &gtk::Separator::new(gtk::Orientation::Horizontal),
        false,
        false,
        0,
    );

    let (row_pull, sw_pull) = make_setting_switch_row(
        "Auto-copy incoming phone clips",
        "Put incoming phone clips onto desktop clipboard",
        lock(&cfg).auto_pull,
    );
    let (row_push, sw_push) = make_setting_switch_row(
        "Auto-send new clips to phone",
        "Push desktop text and screenshot copies to phone automatically",
        lock(&cfg).auto_push,
    );
    phone_card.pack_start(&row_pull, false, false, 0);
    phone_card.pack_start(
        &gtk::Separator::new(gtk::Orientation::Horizontal),
        false,
        false,
        0,
    );
    let (row_poll_ms, spin_poll_ms) = make_setting_spin_row(
        "Poll interval (ms)",
        "Check phone bridge for updates every N ms (400–60000)",
        lock(&cfg).poll_interval_ms as f64,
        400.0,
        60000.0,
        100.0,
    );
    phone_card.pack_start(&row_push, false, false, 0);
    phone_card.pack_start(
        &gtk::Separator::new(gtk::Orientation::Horizontal),
        false,
        false,
        0,
    );
    phone_card.pack_start(&row_poll_ms, false, false, 0);

    settings_box.pack_start(&phone_card, false, false, 0);

    let config_note = gtk::Label::new(Some(
        "Advanced API routes and field names are in ~/.config/linclip/config.json.",
    ));
    config_note.set_halign(gtk::Align::Start);
    config_note.set_xalign(0.0);
    config_note.set_line_wrap(true);
    config_note.set_margin_top(4);
    config_note.set_margin_start(4);
    config_note.style_context().add_class("setting-desc");
    settings_box.pack_start(&config_note, false, false, 0);

    // Section 4: Keyboard Shortcut Helper
    settings_box.pack_start(&make_section_label("KEYBOARD SHORTCUT"), false, false, 0);
    let shortcut_card = gtk::Box::new(gtk::Orientation::Vertical, 8);
    shortcut_card.style_context().add_class("settings-card");
    let shortcut_inner = gtk::Box::new(gtk::Orientation::Vertical, 8);
    shortcut_inner.set_margin_top(11);
    shortcut_inner.set_margin_bottom(11);
    shortcut_inner.set_margin_start(13);
    shortcut_inner.set_margin_end(13);

    let shortcut_desc = gtk::Label::new(Some(
        "Bind this command in your desktop's Keyboard Shortcuts to toggle Linclip with Super+V or any key combo:",
    ));
    shortcut_desc.set_halign(gtk::Align::Start);
    shortcut_desc.set_xalign(0.0);
    shortcut_desc.set_line_wrap(true);
    shortcut_desc.style_context().add_class("setting-desc");

    let shortcut_row = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    let shortcut_cmd_lbl = gtk::Label::new(Some("linclip"));
    shortcut_cmd_lbl.set_halign(gtk::Align::Start);
    shortcut_cmd_lbl.set_xalign(0.0);
    shortcut_cmd_lbl.set_selectable(true);
    shortcut_cmd_lbl.style_context().add_class("shortcut-cmd");
    let btn_copy_cmd = gtk::Button::with_label("Copy command");
    btn_copy_cmd.style_context().add_class("secondary-btn");
    shortcut_row.pack_start(&shortcut_cmd_lbl, true, true, 0);
    shortcut_row.pack_end(&btn_copy_cmd, false, false, 0);

    let shortcut_tip = gtk::Label::new(Some(
        "GNOME / Cinnamon / KDE / XFCE → Settings → Keyboard → Custom Shortcuts",
    ));
    shortcut_tip.set_halign(gtk::Align::Start);
    shortcut_tip.set_xalign(0.0);
    shortcut_tip.set_line_wrap(true);
    shortcut_tip.style_context().add_class("setting-desc");

    shortcut_inner.pack_start(&shortcut_desc, false, false, 0);
    shortcut_inner.pack_start(&shortcut_row, false, false, 0);
    shortcut_inner.pack_start(&shortcut_tip, false, false, 0);
    shortcut_card.pack_start(&shortcut_inner, false, false, 0);
    settings_box.pack_start(&shortcut_card, false, false, 0);

    // Section 5: About
    settings_box.pack_start(&make_section_label("ABOUT"), false, false, 0);
    let about_card = gtk::Box::new(gtk::Orientation::Vertical, 0);
    about_card.style_context().add_class("settings-card");

    let release_date = option_env!("LINCLIP_RELEASE_DATE").unwrap_or("2026-12-20");
    let about_rows = [
        ("App name", "Linclip"),
        ("Version", env!("CARGO_PKG_VERSION")),
        ("Release date", release_date),
    ];
    for (i, (label, value)) in about_rows.iter().enumerate() {
        if i > 0 {
            about_card.pack_start(
                &gtk::Separator::new(gtk::Orientation::Horizontal),
                false,
                false,
                0,
            );
        }
        let row = gtk::Box::new(gtk::Orientation::Horizontal, 12);
        row.set_margin_top(10);
        row.set_margin_bottom(10);
        row.set_margin_start(13);
        row.set_margin_end(13);

        let lbl_key = gtk::Label::new(Some(label));
        lbl_key.set_halign(gtk::Align::Start);
        lbl_key.style_context().add_class("setting-title");

        let lbl_val = gtk::Label::new(Some(value));
        lbl_val.set_halign(gtk::Align::End);
        lbl_val.set_selectable(true);
        lbl_val.style_context().add_class("setting-desc");

        row.pack_start(&lbl_key, true, true, 0);
        row.pack_end(&lbl_val, false, false, 0);
        about_card.pack_start(&row, false, false, 0);
    }

    settings_box.pack_start(&about_card, false, false, 0);

    let settings_scroll = gtk::ScrolledWindow::new(gtk::Adjustment::NONE, gtk::Adjustment::NONE);
    settings_scroll.set_policy(gtk::PolicyType::Never, gtk::PolicyType::Automatic);
    settings_scroll.add(&settings_box);
    stack.add_named(&settings_scroll, "settings");

    // Footer Status Bar
    let status_bar = gtk::Box::new(gtk::Orientation::Horizontal, 5);
    status_bar.style_context().add_class("status-bar");
    root.pack_start(&status_bar, false, false, 0);

    let status_lbl = gtk::Label::new(Some("0 clips"));
    status_lbl.set_halign(gtk::Align::Start);
    let alt_hint = gtk::Label::new(Some("· Alt+1–9"));

    let status_dot = gtk::Box::new(gtk::Orientation::Horizontal, 0);
    status_dot.set_size_request(7, 7);
    status_dot.set_valign(gtk::Align::Center);
    status_dot.style_context().add_class("status-dot");
    status_dot.style_context().add_class("dot-idle");

    let gboard_lbl = gtk::Label::new(Some("Phone: Not connected"));
    gboard_lbl.set_ellipsize(gtk::pango::EllipsizeMode::End);
    gboard_lbl.set_max_width_chars(24);
    gboard_lbl.set_xalign(1.0);
    gboard_lbl.set_tooltip_text(Some("Phone: Not connected"));
    let btn_quit = svg_icon_button(Icon::Power, 14, "Quit Linclip completely");
    btn_quit.style_context().add_class("footer-icon-btn");

    status_bar.pack_start(&status_lbl, false, false, 0);
    status_bar.pack_start(&alt_hint, false, false, 0);
    status_bar.pack_end(&btn_quit, false, false, 0);
    status_bar.pack_end(&gboard_lbl, true, true, 4);
    status_bar.pack_end(&status_dot, false, false, 2);

    let row_items: Rc<RefCell<Vec<ClipRow>>> = Rc::new(RefCell::new(Vec::new()));
    let row_states: RowStateList = Rc::new(RefCell::new(Vec::new()));
    let alt_badges: Rc<RefCell<Vec<gtk::Label>>> = Rc::new(RefCell::new(Vec::new()));

    let pending_quit_scheduled = Rc::new(Cell::new(false));
    let close_or_hide = {
        let cfg = cfg.clone();
        let listbox = listbox.clone();
        let row_items = row_items.clone();
        let row_states = row_states.clone();
        let alt_badges = alt_badges.clone();
        let alt_held = alt_held.clone();
        let menu_open = menu_open.clone();
        let menu_gen = menu_gen.clone();
        let active_menu = active_menu.clone();
        let pending_quit_scheduled = pending_quit_scheduled.clone();
        move |w: &gtk::Window| {
            alt_held.set(false);
            menu_gen.set(menu_gen.get().wrapping_add(1));
            if let Some(menu) = active_menu.borrow_mut().take() {
                menu.popdown();
            }
            menu_open.set(false);
            let (keep_bg, do_auto_paste) = {
                let c = lock(&cfg);
                (c.keep_in_background, c.auto_paste)
            };
            w.hide();
            if let Some(display) = gdk::Display::default() {
                display.flush();
            }
            if keep_bg {
                // Defer widget teardown so unmap/focus return isn't blocked by many rows.
                let w_c = w.clone();
                let lb = listbox.clone();
                let ri = row_items.clone();
                let rs = row_states.clone();
                let ab = alt_badges.clone();
                glib::idle_add_local(move || {
                    if !w_c.is_visible() {
                        for child in lb.children() {
                            lb.remove(&child);
                        }
                        ri.borrow_mut().clear();
                        rs.borrow_mut().clear();
                        ab.borrow_mut().clear();
                    }
                    glib::ControlFlow::Break
                });
            } else if !pending_quit_scheduled.get() {
                // Allow clipboard transfer and auto-paste keystroke to finish before exiting.
                pending_quit_scheduled.set(true);
                let delay_ms = if do_auto_paste { 450 } else { 150 };
                let w_c = w.clone();
                let pq = pending_quit_scheduled.clone();
                glib::timeout_add_local(Duration::from_millis(delay_ms), move || {
                    pq.set(false);
                    if !w_c.is_visible() {
                        gtk::main_quit();
                    }
                    glib::ControlFlow::Break
                });
            }
        }
    };

    {
        let close_fn = close_or_hide.clone();
        win.connect_delete_event(move |w, _| {
            close_fn(w);
            glib::Propagation::Stop
        });
    }

    let refresh_ui = {
        let store = store.clone();
        let listbox = listbox.clone();
        let empty_state = empty_state.clone();
        let search_entry = search_entry.clone();
        let filter_mode = filter_mode.clone();
        let status_lbl = status_lbl.clone();
        let row_items = row_items.clone();
        let row_states = row_states.clone();
        let alt_badges = alt_badges.clone();
        let thumb_cache = thumb_cache.clone();
        let large_thumb_cache = large_thumb_cache.clone();
        let alt_held = alt_held.clone();
        let modal_open = modal_open.clone();
        let menu_open = menu_open.clone();
        let menu_gen = menu_gen.clone();
        let active_menu = active_menu.clone();
        let cmd_tx = cmd_tx.clone();
        let ui_bus = ui_bus.clone();
        move || {
            for child in listbox.children() {
                listbox.remove(&child);
            }
            let q = search_entry.text().to_string();
            let f = filter_mode.borrow().clone();
            let rows = store.list(&q, &f);

            if q.trim().is_empty() && f == "all" {
                empty_state.set_text("No clips yet\nCopy text or an image to get started.");
            } else {
                empty_state
                    .set_text("No matching clips\nTry clearing your search or switching filters.");
            }

            let mut new_items = Vec::with_capacity(rows.len());
            let mut new_states = Vec::with_capacity(rows.len());
            let mut new_badges = Vec::new();

            let alt_is_down = alt_held.get();

            for (idx, r) in rows.iter().enumerate() {
                new_items.push(r.clone());
                let row = gtk::ListBoxRow::new();
                row.style_context().add_class("mintclip-row");
                if r.pinned {
                    row.style_context().add_class("mintclip-row-pinned");
                }
                if idx == 0 && r.pinned && f != "pinned" {
                    let hdr = gtk::Box::new(gtk::Orientation::Horizontal, 6);
                    hdr.style_context().add_class("group-header");
                    let lbl = gtk::Label::new(Some("PINNED"));
                    lbl.set_halign(gtk::Align::Start);
                    lbl.style_context().add_class("group-header-label");
                    hdr.pack_start(&lbl, false, false, 0);
                    hdr.show_all();
                    row.set_header(Some(&hdr));
                } else if !r.pinned && idx > 0 && rows[idx - 1].pinned {
                    let hdr = gtk::Box::new(gtk::Orientation::Vertical, 4);
                    hdr.style_context().add_class("group-header");
                    let sep = gtk::Separator::new(gtk::Orientation::Horizontal);
                    let lbl = gtk::Label::new(Some("RECENT"));
                    lbl.set_halign(gtk::Align::Start);
                    lbl.style_context().add_class("group-header-label");
                    hdr.pack_start(&sep, false, false, 0);
                    hdr.pack_start(&lbl, false, false, 0);
                    hdr.show_all();
                    row.set_header(Some(&hdr));
                }

                let row_hov = Rc::new(Cell::new(false));
                let btn_hov = Rc::new(Cell::new(false));

                let actions = gtk::Box::new(gtk::Orientation::Horizontal, 2);
                actions.style_context().add_class("float-actions");
                actions.set_halign(gtk::Align::End);
                actions.set_valign(gtk::Align::Center);
                actions.set_margin_top(0);
                actions.set_margin_end(2);
                actions.set_no_show_all(true);
                actions.set_visible(false);

                let star_tip = match (r.pinned, r.tag.is_some()) {
                    (true, true) => "Unpin clip  ·  Right-click to edit tag",
                    (true, false) => "Unpin clip  ·  Right-click to add tag",
                    (false, true) => "Pin clip  ·  Right-click to edit tag",
                    (false, false) => "Pin clip  ·  Right-click to add tag",
                };
                let btn_p = svg_icon_button(
                    if r.pinned {
                        Icon::StarFilled
                    } else {
                        Icon::Star
                    },
                    15,
                    star_tip,
                );
                btn_p.style_context().add_class("star-btn");
                if r.pinned {
                    btn_p.style_context().add_class("action-pinned");
                }
                let cid = r.id;
                let st_c = store.clone();
                let ubus_p = ui_bus.clone();
                btn_p.connect_clicked(move |_| {
                    st_c.toggle_pin(cid);
                    ubus_p.send(UiEvent::Refresh);
                });
                {
                    let cur_tag = r.tag.clone();
                    let st_t = store.clone();
                    let ubus_t = ui_bus.clone();
                    let modal_open_t = modal_open.clone();
                    let menu_open_t = menu_open.clone();
                    let menu_gen_t = menu_gen.clone();
                    let active_menu_t = active_menu.clone();
                    btn_p.connect_button_press_event(move |btn, ev| {
                        if ev.button() != 3 {
                            return glib::Propagation::Proceed;
                        }
                        let my_gen = menu_gen_t.get().wrapping_add(1);
                        menu_gen_t.set(my_gen);
                        if let Some(prev) = active_menu_t.borrow_mut().take() {
                            prev.popdown();
                        }
                        let menu = gtk::Menu::new();
                        let has_tag = cur_tag
                            .as_deref()
                            .map(|t| !t.trim().is_empty())
                            .unwrap_or(false);
                        let mi_tag = gtk::MenuItem::with_label(if has_tag {
                            "Edit tag…"
                        } else {
                            "Add tag…"
                        });
                        let btn_dlg = btn.clone();
                        let cur_tag_c = cur_tag.clone();
                        let st_dlg = st_t.clone();
                        let ubus_dlg = ubus_t.clone();
                        let mo_dlg = modal_open_t.clone();
                        mi_tag.connect_activate(move |_| {
                            if let Some(parent) = btn_dlg.toplevel().and_downcast::<gtk::Window>() {
                                open_tag_dialog(
                                    &parent,
                                    cur_tag_c.as_deref(),
                                    &mo_dlg,
                                    &st_dlg,
                                    cid,
                                    &ubus_dlg,
                                );
                            }
                        });
                        menu.append(&mi_tag);

                        if has_tag {
                            let mi_rm = gtk::MenuItem::with_label("Remove tag");
                            let st_rm = st_t.clone();
                            let ubus_rm = ubus_t.clone();
                            mi_rm.connect_activate(move |_| {
                                st_rm.set_tag(cid, "");
                                ubus_rm.send(UiEvent::Refresh);
                            });
                            menu.append(&mi_rm);
                        }

                        let menu_open_d = menu_open_t.clone();
                        let menu_gen_d = menu_gen_t.clone();
                        let active_menu_d = active_menu_t.clone();
                        menu.connect_deactivate(move |_| {
                            let mo = menu_open_d.clone();
                            let mg = menu_gen_d.clone();
                            let am = active_menu_d.clone();
                            glib::idle_add_local(move || {
                                if mg.get() == my_gen {
                                    mo.set(false);
                                    let _ = am.borrow_mut().take();
                                }
                                glib::ControlFlow::Break
                            });
                        });
                        menu.show_all();
                        menu_open_t.set(true);
                        *active_menu_t.borrow_mut() = Some(menu.clone());
                        menu.popup_at_widget(
                            btn,
                            gdk::Gravity::SouthEast,
                            gdk::Gravity::NorthEast,
                            None,
                        );
                        glib::Propagation::Stop
                    });
                }
                hook_action_hover(&btn_p, &btn_hov, &row_states, &listbox);
                actions.pack_start(&btn_p, false, false, 0);

                if r.kind == "text" {
                    let send = svg_icon_button(Icon::Phone, 15, "Send to phone");
                    let txt_c = r.content.clone();
                    let tx_c = cmd_tx.clone();
                    send.connect_clicked(move |_| {
                        let _ = tx_c.send(SyncCmd::PushText(txt_c.clone()));
                    });
                    hook_action_hover(&send, &btn_hov, &row_states, &listbox);
                    actions.pack_start(&send, false, false, 0);
                } else if let Some(ref img_p) = r.image_path {
                    let send = svg_icon_button(Icon::Phone, 15, "Send image to phone");
                    let path_c = img_p.clone();
                    let tx_c = cmd_tx.clone();
                    send.connect_clicked(move |_| {
                        let _ = tx_c.send(SyncCmd::PushImage(path_c.clone()));
                    });
                    hook_action_hover(&send, &btn_hov, &row_states, &listbox);
                    actions.pack_start(&send, false, false, 0);
                }

                if r.kind == "text" && r.has_rich_text() {
                    let btn_more = svg_icon_button(Icon::Ellipsis, 15, "More actions");
                    let ubus_m = ui_bus.clone();
                    let menu_open_m = menu_open.clone();
                    let menu_gen_m = menu_gen.clone();
                    let active_menu_m = active_menu.clone();
                    btn_more.connect_clicked(move |btn| {
                        let my_gen = menu_gen_m.get().wrapping_add(1);
                        menu_gen_m.set(my_gen);
                        if let Some(prev) = active_menu_m.borrow_mut().take() {
                            prev.popdown();
                        }
                        let menu = gtk::Menu::new();
                        let mi_paste_plain = gtk::MenuItem::with_label("Paste as plain text");
                        let mi_copy_plain = gtk::MenuItem::with_label("Copy as plain text");
                        let ubus_pp = ubus_m.clone();
                        mi_paste_plain.connect_activate(move |_| {
                            ubus_pp.send(UiEvent::PastePlain(cid));
                        });
                        let ubus_cp = ubus_m.clone();
                        mi_copy_plain.connect_activate(move |_| {
                            ubus_cp.send(UiEvent::CopyPlain(cid));
                        });
                        menu.append(&mi_paste_plain);
                        menu.append(&mi_copy_plain);
                        let menu_open_d = menu_open_m.clone();
                        let menu_gen_d = menu_gen_m.clone();
                        let active_menu_d = active_menu_m.clone();
                        menu.connect_deactivate(move |_| {
                            let mo = menu_open_d.clone();
                            let mg = menu_gen_d.clone();
                            let am = active_menu_d.clone();
                            glib::idle_add_local(move || {
                                if mg.get() == my_gen {
                                    mo.set(false);
                                    let _ = am.borrow_mut().take();
                                }
                                glib::ControlFlow::Break
                            });
                        });
                        menu.show_all();
                        menu_open_m.set(true);
                        *active_menu_m.borrow_mut() = Some(menu.clone());
                        menu.popup_at_widget(
                            btn,
                            gdk::Gravity::SouthEast,
                            gdk::Gravity::NorthEast,
                            None,
                        );
                    });
                    hook_action_hover(&btn_more, &btn_hov, &row_states, &listbox);
                    actions.pack_start(&btn_more, false, false, 0);
                }

                let delete = svg_icon_button(Icon::Trash, 15, "Delete clip");
                delete.style_context().add_class("action-delete");
                let st_d = store.clone();
                let tc_d = thumb_cache.clone();
                let ltc_d = large_thumb_cache.clone();
                let ubus_d = ui_bus.clone();
                delete.connect_clicked(move |_| {
                    if let Some(p) = st_d.delete(cid) {
                        tc_d.borrow_mut().remove(&p);
                        ltc_d.borrow_mut().remove(&p);
                    }
                    ubus_d.send(UiEvent::Refresh);
                });
                hook_action_hover(&delete, &btn_hov, &row_states, &listbox);
                actions.pack_start(&delete, false, false, 0);
                // Because `actions` has no_show_all(true), reveal its child buttons now so toggling
                // `actions.set_visible(true)` shows the full toolbar immediately.
                actions.foreach(|w| w.show_all());

                let hbox = gtk::Box::new(gtk::Orientation::Horizontal, 8);
                if idx < 9 {
                    let q_lbl = gtk::Label::new(Some(&(idx + 1).to_string()));
                    q_lbl.set_valign(gtk::Align::Start);
                    q_lbl.set_no_show_all(true);
                    q_lbl.set_visible(alt_is_down);
                    q_lbl.style_context().add_class("quick-num");
                    hbox.pack_start(&q_lbl, false, false, 0);
                    new_badges.push(q_lbl);
                }

                let vbox = gtk::Box::new(gtk::Orientation::Vertical, 4);
                let hex_rgba = if r.kind == "text" {
                    parse_hex_color(&r.content)
                } else {
                    None
                };

                if r.kind == "image" {
                    actions.set_halign(gtk::Align::End);
                    actions.set_valign(gtk::Align::Start);
                    actions.set_margin_top(2);
                    actions.set_margin_end(2);

                    let overlay = gtk::Overlay::new();
                    overlay.add_events(gdk::EventMask::BUTTON_PRESS_MASK);
                    let ubus_rc = ui_bus.clone();
                    overlay.connect_button_press_event(move |_, ev| {
                        if ev.button() == 3 {
                            ubus_rc.send(UiEvent::CopyClip(cid));
                            return glib::Propagation::Stop;
                        }
                        glib::Propagation::Proceed
                    });

                    if let Some(ref p) = r.image_path {
                        let scale = listbox.scale_factor().max(1);
                        let cached = thumb_cache.borrow().get(p).and_then(|(cs, pb)| {
                            if *cs == scale {
                                Some(pb.clone())
                            } else {
                                None
                            }
                        });
                        let pb_opt = cached.or_else(|| {
                            Pixbuf::from_file_at_scale(p, 330 * scale, 118 * scale, true)
                                .ok()
                                .map(|pb| {
                                    let mut tc = thumb_cache.borrow_mut();
                                    if tc.len() > 200 {
                                        tc.clear();
                                    }
                                    tc.insert(p.clone(), (scale, pb.clone()));
                                    pb
                                })
                        });
                        if let Some(pb) = pb_opt {
                            let tw = (pb.width() as f64 / scale as f64).round().max(1.0) as i32;
                            let th = (pb.height() as f64 / scale as f64).round().max(1.0) as i32;
                            let thumb = gtk::DrawingArea::new();
                            thumb.set_size_request(tw, th);
                            thumb.set_halign(gtk::Align::Start);
                            thumb.set_valign(gtk::Align::Start);
                            thumb.style_context().add_class("clip-thumb");
                            let pb_draw = pb.clone();
                            let draw_scale = scale as f64;
                            thumb.connect_draw(move |_, cr| {
                                let w = tw as f64;
                                let h = th as f64;
                                let r = 9.0_f64.min(w * 0.5).min(h * 0.5);
                                draw_rounded_rect(cr, 0.0, 0.0, w, h, r);
                                let _ = cr.save();
                                cr.clip();
                                if draw_scale > 1.0 {
                                    let _ = cr.save();
                                    cr.scale(1.0 / draw_scale, 1.0 / draw_scale);
                                    gdk::prelude::GdkContextExt::set_source_pixbuf(
                                        cr, &pb_draw, 0.0, 0.0,
                                    );
                                    let _ = cr.paint();
                                    let _ = cr.restore();
                                } else {
                                    gdk::prelude::GdkContextExt::set_source_pixbuf(
                                        cr, &pb_draw, 0.0, 0.0,
                                    );
                                    let _ = cr.paint();
                                }
                                let gloss = gtk::cairo::LinearGradient::new(0.0, 0.0, 0.0, h * 0.28);
                                gloss.add_color_stop_rgba(0.0, 1.0, 1.0, 1.0, 0.08);
                                gloss.add_color_stop_rgba(1.0, 1.0, 1.0, 1.0, 0.0);
                                let _ = cr.set_source(&gloss);
                                cr.rectangle(0.0, 0.0, w, h * 0.28);
                                let _ = cr.fill();
                                let _ = cr.restore();
                                draw_rounded_rect(
                                    cr,
                                    0.5,
                                    0.5,
                                    (w - 1.0).max(1.0),
                                    (h - 1.0).max(1.0),
                                    (r - 0.5).max(0.0),
                                );
                                cr.set_source_rgba(1.0, 1.0, 1.0, 0.12);
                                cr.set_line_width(1.0);
                                let _ = cr.stroke();
                                glib::Propagation::Stop
                            });
                            overlay.add(&thumb);
                        }
                        overlay.set_has_tooltip(true);
                        let tip_path = p.clone();
                        let tip_cache = large_thumb_cache.clone();
                        overlay.connect_query_tooltip(move |_, _, _, _, tooltip| {
                            let dims = Pixbuf::file_info(&tip_path).map(|(_, w, h)| (w, h));
                            let cached = tip_cache.borrow().get(&tip_path).cloned();
                            let pb_opt = cached.or_else(|| {
                                Pixbuf::from_file_at_scale(&tip_path, 480, 360, true)
                                    .ok()
                                    .map(|pb| {
                                        let mut tc = tip_cache.borrow_mut();
                                        if tc.len() > 60 {
                                            tc.clear();
                                        }
                                        tc.insert(tip_path.clone(), pb.clone());
                                        pb
                                    })
                            });
                            if let Some(large_pb) = pb_opt {
                                let tip_box = gtk::Box::new(gtk::Orientation::Vertical, 5);
                                tip_box.set_margin_top(4);
                                tip_box.set_margin_bottom(4);
                                tip_box.set_margin_start(4);
                                tip_box.set_margin_end(4);
                                let preview_img = gtk::Image::from_pixbuf(Some(&large_pb));
                                tip_box.pack_start(&preview_img, false, false, 0);
                                if let Some((w, h)) = dims {
                                    let size_lbl = gtk::Label::new(Some(&format!(
                                        "{w} × {h} px  ·  Right-click to copy"
                                    )));
                                    size_lbl.set_halign(gtk::Align::Center);
                                    tip_box.pack_start(&size_lbl, false, false, 0);
                                }
                                tip_box.show_all();
                                tooltip.set_custom(Some(&tip_box));
                                return true;
                            }
                            false
                        });
                    }
                    overlay.add_overlay(&actions);
                    vbox.pack_start(&overlay, false, false, 0);
                    hbox.pack_start(&vbox, true, true, 0);
                } else {
                    if let Some((cr_r, cr_g, cr_b, cr_a)) = hex_rgba {
                        let hex_row = gtk::Box::new(gtk::Orientation::Horizontal, 9);
                        let swatch = gtk::DrawingArea::new();
                        swatch.set_size_request(22, 22);
                        swatch.set_valign(gtk::Align::Center);
                        swatch.add_events(gdk::EventMask::BUTTON_PRESS_MASK);
                        let ubus_sw = ui_bus.clone();
                        swatch.connect_button_press_event(move |_, ev| {
                            if ev.button() == 3 {
                                ubus_sw.send(UiEvent::CopyClip(cid));
                                return glib::Propagation::Stop;
                            }
                            glib::Propagation::Proceed
                        });
                        swatch.connect_draw(move |_, cr| {
                            draw_rounded_rect(cr, 0.5, 0.5, 21.0, 21.0, 5.5);
                            cr.set_source_rgba(cr_r, cr_g, cr_b, cr_a);
                            let _ = cr.fill_preserve();
                            cr.set_source_rgb(0.45, 0.47, 0.52);
                            cr.set_line_width(1.0);
                            let _ = cr.stroke();
                            glib::Propagation::Stop
                        });
                        let hex_lbl =
                            gtk::Label::new(Some(&r.content.trim().to_ascii_uppercase()));
                        hex_lbl.set_halign(gtk::Align::Start);
                        hex_lbl.style_context().add_class("hex-code");
                        hex_row.pack_start(&swatch, false, false, 0);
                        hex_row.pack_start(&hex_lbl, false, false, 0);
                        vbox.pack_start(&hex_row, false, false, 0);
                    } else {
                        let preview_lines: Vec<String> = r
                            .content
                            .lines()
                            .map(|line| line.split_whitespace().collect::<Vec<_>>().join(" "))
                            .filter(|line| !line.is_empty())
                            .take(2)
                            .collect();
                        let preview: String = preview_lines.join("\n").chars().take(180).collect();
                        let lbl = gtk::Label::new(Some(&preview));
                        lbl.set_halign(gtk::Align::Start);
                        lbl.set_xalign(0.0);
                        lbl.set_line_wrap(true);
                        lbl.set_line_wrap_mode(gtk::pango::WrapMode::WordChar);
                        lbl.set_lines(2);
                        lbl.set_ellipsize(gtk::pango::EllipsizeMode::End);
                        lbl.style_context().add_class("clip-text");
                        if r.content.chars().count() > 60 || r.content.lines().count() > 2 {
                            let tip: String = r.content.trim().chars().take(800).collect();
                            lbl.set_tooltip_text(Some(&tip));
                        }
                        vbox.pack_start(&lbl, false, false, 0);
                    }

                    hbox.pack_start(&vbox, true, true, 0);
                }

                let has_tag = r
                    .tag
                    .as_deref()
                    .map(|t| !t.trim().is_empty())
                    .unwrap_or(false);
                if r.pinned
                    || r.source == "phone"
                    || has_tag
                    || hex_rgba.is_some()
                    || r.has_rich_text()
                {
                    let meta = gtk::Box::new(gtk::Orientation::Horizontal, 5);
                    if r.pinned {
                        let b = gtk::Label::new(Some("★ Pinned"));
                        b.style_context().add_class("badge-pin");
                        meta.pack_start(&b, false, false, 0);
                    }
                    if r.source == "phone" {
                        let b = gtk::Label::new(Some("Phone"));
                        b.style_context().add_class("badge-phone");
                        meta.pack_start(&b, false, false, 0);
                    }
                    if let Some(ref tag) = r.tag {
                        let t = tag.trim();
                        if !t.is_empty() {
                            let label = if t.starts_with('#') {
                                t.to_string()
                            } else {
                                format!("#{t}")
                            };
                            let b = gtk::Label::new(Some(&label));
                            b.set_ellipsize(gtk::pango::EllipsizeMode::End);
                            b.set_max_width_chars(24);
                            b.set_tooltip_text(Some(t));
                            b.style_context().add_class("badge-tag");
                            meta.pack_start(&b, false, false, 0);
                        }
                    }
                    if r.has_rich_text() {
                        let lbl = match (r.has_meaningful_html(), r.has_meaningful_rtf()) {
                            (true, true) => "Rich",
                            (true, false) => "HTML",
                            (false, true) => "RTF",
                            (false, false) => "Rich",
                        };
                        let b = gtk::Label::new(Some(lbl));
                        b.style_context().add_class("badge-muted");
                        meta.pack_start(&b, false, false, 0);
                    }
                    if hex_rgba.is_some() {
                        let b = gtk::Label::new(Some("Color"));
                        b.style_context().add_class("badge-muted");
                        meta.pack_start(&b, false, false, 0);
                    }
                    vbox.pack_start(&meta, false, false, 0);
                }

                if r.kind == "image" {
                    row.add(&hbox);
                } else {
                    let text_overlay = gtk::Overlay::new();
                    text_overlay.add_events(gdk::EventMask::BUTTON_PRESS_MASK);
                    let ubus_rc = ui_bus.clone();
                    text_overlay.connect_button_press_event(move |_, ev| {
                        if ev.button() == 3 {
                            ubus_rc.send(UiEvent::CopyClip(cid));
                            return glib::Propagation::Stop;
                        }
                        glib::Propagation::Proceed
                    });
                    text_overlay.add(&hbox);
                    text_overlay.add_overlay(&actions);
                    row.add(&text_overlay);
                }
                new_states.push((actions.clone(), row_hov.clone(), btn_hov));

                {
                    let row_hov = row_hov.clone();
                    let row_states = row_states.clone();
                    let listbox_c = listbox.clone();
                    row.connect_state_flags_changed(move |r, _| {
                        row_hov.set(r.state_flags().contains(gtk::StateFlags::PRELIGHT));
                        let sel = listbox_c.selected_row().map(|sr| sr.index());
                        update_row_actions(&row_states.borrow(), sel);
                    });
                }

                listbox.add(&row);
            }

            *row_items.borrow_mut() = new_items;
            *row_states.borrow_mut() = new_states;
            *alt_badges.borrow_mut() = new_badges;

            listbox.show_all();
            if let Some(first) = listbox.row_at_index(0) {
                listbox.select_row(Some(&first));
            }
            let sel = listbox.selected_row().map(|r| r.index());
            update_row_actions(&row_states.borrow(), sel);

            let count_lbl = if rows.len() == 1 {
                "1 clip".to_string()
            } else {
                format!("{} clips", rows.len())
            };
            status_lbl.set_text(&count_lbl);
        }
    };

    {
        let row_states = row_states.clone();
        listbox.connect_row_selected(move |_, row| {
            let sel = row.map(|r| r.index());
            update_row_actions(&row_states.borrow(), sel);
        });
    }

    refresh_ui();

    let activate_row_idx = {
        let row_items = row_items.clone();
        let store = store.clone();
        let last_digests = last_digests.clone();
        let clipboard = clipboard.clone();
        let cfg = cfg.clone();
        let ui_bus = ui_bus.clone();
        let close_fn = close_or_hide.clone();
        move |w: &gtk::Window, idx: usize| {
            let item = row_items.borrow().get(idx).cloned();
            if let Some(item) = item {
                if set_item_on_clipboard(&item, &last_digests, &clipboard, false) {
                    let (do_paste, do_reorder) = {
                        let c = lock(&cfg);
                        (c.auto_paste, c.reorder_on_paste)
                    };
                    close_fn(w);
                    if do_paste {
                        trigger_auto_paste(ui_bus.clone());
                    }
                    if do_reorder {
                        let store_c = store.clone();
                        let id = item.id;
                        glib::idle_add_local(move || {
                            store_c.touch(id);
                            glib::ControlFlow::Break
                        });
                    }
                }
            }
        }
    };

    // Right-click any entry to copy it to clipboard without closing the window
    {
        let row_items = row_items.clone();
        let ui_bus = ui_bus.clone();
        listbox.connect_button_press_event(move |lb, ev| {
            if ev.button() == 3 && ev.window() == WidgetExt::window(lb) {
                let (_, y) = ev.position();
                if let Some(row) = lb.row_at_y(y as i32) {
                    if let Some(item) = row_items.borrow().get(row.index() as usize) {
                        ui_bus.send(UiEvent::CopyClip(item.id));
                    }
                    return glib::Propagation::Stop;
                }
            }
            glib::Propagation::Proceed
        });
    }

    {
        let act = activate_row_idx.clone();
        let win = win.clone();
        listbox.connect_row_activated(move |_, row| {
            act(&win, row.index() as usize);
        });
    }

    // Event-driven clipboard capture on owner-change (debounced 45ms)
    {
        let clipboard_c = clipboard.clone();
        let store_c = store.clone();
        let cfg_c = cfg.clone();
        let digests_c = last_digests.clone();
        let cmd_tx_c = cmd_tx.clone();
        let ubus_c = ui_bus.clone();
        let paused_c = paused.clone();
        let win_c = win.clone();
        let scheduled = Rc::new(Cell::new(false));

        clipboard.connect_local("owner-change", false, move |_| {
            if paused_c.load(Ordering::Relaxed) || scheduled.get() {
                return None;
            }
            scheduled.set(true);
            let clipboard = clipboard_c.clone();
            let store = store_c.clone();
            let cfg = cfg_c.clone();
            let digests = digests_c.clone();
            let cmd_tx = cmd_tx_c.clone();
            let ui_bus = ubus_c.clone();
            let paused = paused_c.clone();
            let win = win_c.clone();
            let scheduled = scheduled.clone();
            glib::timeout_add_local(Duration::from_millis(45), move || {
                scheduled.set(false);
                if !paused.load(Ordering::Relaxed) {
                    let c = lock(&cfg).clone();
                    if c.keep_in_background || win.is_visible() {
                        let (pushed, changed) =
                            capture_current_clipboard(&clipboard, &store, &c, &digests);
                        for cmd in pushed {
                            let _ = cmd_tx.send(cmd);
                        }
                        if changed && win.is_visible() {
                            ui_bus.send(UiEvent::Refresh);
                        }
                    }
                }
                glib::ControlFlow::Break
            });
            None
        });
    }

    let first_picker_glyph: Rc<RefCell<Option<&'static str>>> = Rc::new(RefCell::new(None));
    let mode_syncing = Rc::new(Cell::new(false));
    let copy_cmd_gen = Rc::new(Cell::new(0u64));

    let insert_glyph = {
        let clipboard = clipboard.clone();
        let last_digests = last_digests.clone();
        let cfg = cfg.clone();
        let ui_bus = ui_bus.clone();
        let close_fn = close_or_hide.clone();
        let status_lbl = status_lbl.clone();
        let copied_flash_gen = copied_flash_gen.clone();
        let last_picker_status = last_picker_status.clone();
        let win = win.clone();
        move |glyph: &'static str, close_and_paste: bool| {
            lock(&last_digests).text = Store::text_digest(glyph, None, None);
            clipboard.set_text(glyph);
            clipboard.store();
            if let Some(display) = gdk::Display::default() {
                display.flush();
            }
            if close_and_paste {
                let do_paste = lock(&cfg).auto_paste;
                close_fn(&win);
                if do_paste {
                    trigger_auto_paste(ui_bus.clone());
                }
            } else {
                let gen = copied_flash_gen.get().wrapping_add(1);
                copied_flash_gen.set(gen);
                status_lbl.set_text(&format!("Copied {glyph}"));
                let sl = status_lbl.clone();
                let fg = copied_flash_gen.clone();
                let lps = last_picker_status.clone();
                glib::timeout_add_local(Duration::from_millis(1200), move || {
                    if fg.get() == gen {
                        let restore = lps.borrow().clone();
                        if !restore.is_empty() {
                            sl.set_text(&restore);
                        }
                    }
                    glib::ControlFlow::Break
                });
            }
        }
    };

    let refresh_picker = {
        let stack = stack.clone();
        let search_entry = search_entry.clone();
        let emoji_flow = emoji_flow.clone();
        let symbol_flow = symbol_flow.clone();
        let status_lbl = status_lbl.clone();
        let last_picker_status = last_picker_status.clone();
        let first_picker_glyph = first_picker_glyph.clone();
        let insert_glyph = insert_glyph.clone();
        move || {
            let view = stack.visible_child_name().map(|s| s.to_string());
            let (flow, source, unit_class, noun) = match view.as_deref() {
                Some("emoji") => (&emoji_flow, EMOJIS, "picker-emoji", "emoji"),
                Some("symbols") => (&symbol_flow, SYMBOLS, "picker-symbol", "symbol"),
                _ => return,
            };
            for child in flow.children() {
                flow.remove(&child);
            }
            let q = search_entry.text().to_string();
            let filtered = filter_items(source, &q);
            *first_picker_glyph.borrow_mut() = filtered.first().map(|it| it.glyph);
            for item in &filtered {
                let btn = gtk::Button::with_label(item.glyph);
                btn.style_context().add_class("picker-tile");
                btn.style_context().add_class(unit_class);
                btn.set_tooltip_text(Some(&format!("{} ({})", item.name, item.group)));
                let glyph = item.glyph;
                let ins_l = insert_glyph.clone();
                btn.connect_clicked(move |_| {
                    ins_l(glyph, true);
                });
                let ins_r = insert_glyph.clone();
                btn.connect_button_press_event(move |_, ev| {
                    if ev.button() == 3 {
                        ins_r(glyph, false);
                        return glib::Propagation::Stop;
                    }
                    glib::Propagation::Proceed
                });
                flow.add(&btn);
            }
            flow.show_all();
            let n = filtered.len();
            let lbl = if n == 1 {
                format!("1 {noun}")
            } else {
                format!("{n} {noun}s")
            };
            *last_picker_status.borrow_mut() = lbl.clone();
            status_lbl.set_text(&lbl);
        }
    };

    {
        let clipboard = clipboard.clone();
        let last_digests = last_digests.clone();
        let copy_cmd_gen = copy_cmd_gen.clone();
        btn_copy_cmd.connect_clicked(move |btn| {
            lock(&last_digests).text = Store::text_digest("linclip", None, None);
            clipboard.set_text("linclip");
            clipboard.store();
            if let Some(display) = gdk::Display::default() {
                display.flush();
            }
            let gen = copy_cmd_gen.get().wrapping_add(1);
            copy_cmd_gen.set(gen);
            btn.set_label("Copied ✓");
            let btn_c = btn.clone();
            let gen_c = copy_cmd_gen.clone();
            glib::timeout_add_local(Duration::from_millis(1600), move || {
                if gen_c.get() == gen {
                    btn_c.set_label("Copy command");
                }
                glib::ControlFlow::Break
            });
        });
    }

    {
        let search_entry = search_entry.clone();
        let listbox = listbox.clone();
        let stack = stack.clone();
        btn_search.connect_toggled(move |b| {
            if b.is_active() {
                search_entry.set_visible(true);
                search_entry.grab_focus();
            } else {
                if !search_entry.text().is_empty() {
                    search_entry.set_text("");
                }
                search_entry.set_visible(false);
                if stack.visible_child_name().as_deref() == Some("history") {
                    if let Some(row) = listbox.selected_row() {
                        row.grab_focus();
                    }
                }
            }
        });
    }

    {
        let refresh = refresh_ui.clone();
        let refresh_p = refresh_picker.clone();
        let stack = stack.clone();
        let mode_syncing = mode_syncing.clone();
        search_entry.connect_search_changed(move |_| {
            if mode_syncing.get() {
                return;
            }
            match stack.visible_child_name().as_deref() {
                Some("emoji") | Some("symbols") => refresh_p(),
                _ => refresh(),
            }
        });
    }

    {
        let paused = paused.clone();
        let pause_banner = pause_banner.clone();
        let stack = stack.clone();
        let tray_handle = tray_handle.clone();
        let pause_active_icon = pause_active_icon.clone();
        let pause_icon_sync = pause_icon_sync.clone();
        btn_pause.connect_toggled(move |b| {
            let is_paused = b.is_active();
            paused.store(is_paused, Ordering::Relaxed);
            let tooltip = if is_paused {
                pause_active_icon.set(Icon::Play);
                "Resume capture"
            } else {
                pause_active_icon.set(Icon::Pause);
                "Pause capture"
            };
            pause_icon_sync();
            b.set_tooltip_text(Some(tooltip));
            let on_history = stack.visible_child_name().as_deref() == Some("history");
            pause_banner.set_visible(is_paused && on_history);
            if let Some(ref h) = *tray_handle {
                let _ = h.update(|_| {});
            }
        });
    }
    {
        let btn_pause = btn_pause.clone();
        btn_resume_banner.connect_clicked(move |_| {
            btn_pause.set_active(false);
        });
    }

    btn_quit.connect_clicked(|_| gtk::main_quit());

    {
        let store = store.clone();
        let thumb_cache = thumb_cache.clone();
        let large_thumb_cache = large_thumb_cache.clone();
        let refresh = refresh_ui.clone();
        let modal_open = modal_open.clone();
        btn_clear.connect_clicked(move |button| {
            if let Some(parent) = button.toplevel().and_downcast::<gtk::Window>() {
                modal_open.set(true);
                let dialog = gtk::MessageDialog::new(
                    Some(&parent),
                    gtk::DialogFlags::MODAL,
                    gtk::MessageType::Question,
                    gtk::ButtonsType::Cancel,
                    "Clear unpinned clips?",
                );
                dialog.set_secondary_text(Some(
                    "All unpinned text and image clips will be permanently deleted. Pinned items will stay safe.",
                ));
                dialog.add_button("Clear clips", gtk::ResponseType::Accept);
                dialog.set_keep_above(true);
                let response = dialog.run();
                dialog.close();
                modal_open.set(false);
                if response == gtk::ResponseType::Accept {
                    store.clear_unpinned();
                    thumb_cache.borrow_mut().clear();
                    large_thumb_cache.borrow_mut().clear();
                    refresh();
                }
            }
        });
    }

    let switch_view = {
        let header_stack = header_stack.clone();
        let stack = stack.clone();
        let scroll = scroll.clone();
        let emoji_scroll = emoji_scroll.clone();
        let symbol_scroll = symbol_scroll.clone();
        let settings_scroll = settings_scroll.clone();
        let filter_track = filter_track.clone();
        let pause_banner = pause_banner.clone();
        let paused = paused.clone();
        let alt_hint = alt_hint.clone();
        let search_entry = search_entry.clone();
        let btn_mode_clips = btn_mode_clips.clone();
        let btn_mode_emoji = btn_mode_emoji.clone();
        let btn_mode_symbols = btn_mode_symbols.clone();
        let mode_syncing = mode_syncing.clone();
        let refresh = refresh_ui.clone();
        let refresh_p = refresh_picker.clone();
        move |target: &str| {
            let is_settings = target == "settings";
            let is_history = target == "history";
            let is_emoji = target == "emoji";
            let is_symbols = target == "symbols";
            let prev = stack.visible_child_name().map(|s| s.to_string());
            header_stack.set_visible_child_name(if is_settings { "settings" } else { "history" });
            stack.set_visible_child_name(target);
            filter_track.set_visible(is_history);
            pause_banner.set_visible(is_history && paused.load(Ordering::Relaxed));
            alt_hint.set_visible(is_history);

            mode_syncing.set(true);
            btn_mode_clips.set_active(is_history);
            btn_mode_emoji.set_active(is_emoji);
            btn_mode_symbols.set_active(is_symbols);
            if prev.as_deref() != Some(target) && !is_settings {
                search_entry.set_text("");
            }
            mode_syncing.set(false);

            if is_history {
                search_entry.set_placeholder_text(Some("Search clips or tags…  Enter to paste"));
                refresh();
                ScrolledWindowExt::vadjustment(&scroll).set_value(0.0);
                if WidgetExt::is_visible(&search_entry) {
                    search_entry.grab_focus();
                }
            } else if is_emoji {
                search_entry.set_placeholder_text(Some("Search emojis…  Click to insert"));
                refresh_p();
                ScrolledWindowExt::vadjustment(&emoji_scroll).set_value(0.0);
                if WidgetExt::is_visible(&search_entry) {
                    search_entry.grab_focus();
                }
            } else if is_symbols {
                search_entry.set_placeholder_text(Some("Search symbols…  Click to insert"));
                refresh_p();
                ScrolledWindowExt::vadjustment(&symbol_scroll).set_value(0.0);
                if WidgetExt::is_visible(&search_entry) {
                    search_entry.grab_focus();
                }
            } else {
                ScrolledWindowExt::vadjustment(&settings_scroll).set_value(0.0);
            }
        }
    };

    for (btn, target) in [
        (&btn_mode_clips, "history"),
        (&btn_mode_emoji, "emoji"),
        (&btn_mode_symbols, "symbols"),
    ] {
        let sw_view = switch_view.clone();
        let mode_syncing = mode_syncing.clone();
        let stack = stack.clone();
        let tgt = target.to_string();
        btn.connect_toggled(move |b| {
            if mode_syncing.get() {
                return;
            }
            if b.is_active() {
                sw_view(&tgt);
            } else if stack.visible_child_name().as_deref() == Some(tgt.as_str()) {
                b.set_active(true);
            }
        });
    }

    {
        let sw_view = switch_view.clone();
        btn_settings.connect_clicked(move |_| {
            sw_view("settings");
        });
    }
    {
        let sw_view = switch_view.clone();
        btn_back.connect_clicked(move |_| {
            sw_view("history");
        });
    }

    let filter_btns = [
        btn_all.clone(),
        btn_pin.clone(),
        btn_gboard.clone(),
        btn_imgs.clone(),
    ];
    for (idx, (btn, mode)) in [
        (&btn_all, "all"),
        (&btn_pin, "pinned"),
        (&btn_gboard, "phone"),
        (&btn_imgs, "images"),
    ]
    .iter()
    .enumerate()
    {
        let fm = filter_mode.clone();
        let refresh = refresh_ui.clone();
        let m = mode.to_string();
        let peers = filter_btns.clone();
        btn.connect_toggled(move |b| {
            if b.is_active() {
                for (j, peer) in peers.iter().enumerate() {
                    if j != idx && peer.is_active() {
                        peer.set_active(false);
                    }
                }
                *fm.borrow_mut() = m.clone();
                refresh();
            } else if *fm.borrow() == m {
                b.set_active(true);
            }
        });
    }

    sw_autostart.connect_active_notify(|s| {
        set_autostart_enabled(s.is_active());
    });

    for (sw, field) in [
        (&sw_focus, "focus"),
        (&sw_bg, "bg"),
        (&sw_autopaste, "paste"),
        (&sw_reorder, "reorder"),
        (&sw_imgs, "imgs"),
        (&sw_pull, "pull"),
        (&sw_push, "push"),
    ] {
        let cfg = cfg.clone();
        let f = field.to_string();
        sw.connect_active_notify(move |s| {
            let mut c = lock(&cfg);
            match f.as_str() {
                "focus" => c.close_on_focus_out = s.is_active(),
                "bg" => c.keep_in_background = s.is_active(),
                "paste" => c.auto_paste = s.is_active(),
                "reorder" => c.reorder_on_paste = s.is_active(),
                "imgs" => c.capture_images = s.is_active(),
                "pull" => c.auto_pull = s.is_active(),
                "push" => c.auto_push = s.is_active(),
                _ => {}
            }
            save_config(&c);
        });
    }

    {
        let cfg = cfg.clone();
        spin_max_items.connect_value_changed(move |s| {
            let mut c = lock(&cfg);
            c.max_items = (s.value().round() as usize).clamp(10, 5_000);
            save_config(&c);
        });
    }
    {
        let cfg = cfg.clone();
        spin_poll_ms.connect_value_changed(move |s| {
            let mut c = lock(&cfg);
            c.poll_interval_ms = (s.value().round() as u64).clamp(400, 60_000);
            save_config(&c);
        });
    }

    {
        let cfg = cfg.clone();
        let provider = provider.clone();
        theme_choice.connect_changed(move |choice| {
            if let Some(mode) = choice.active_id() {
                let mode = mode.to_string();
                {
                    let mut c = lock(&cfg);
                    c.theme_mode = mode.clone();
                    save_config(&c);
                }
                apply_theme(&provider, &mode);
            }
        });
    }
    {
        let cfg = cfg.clone();
        let win_pos = win.clone();
        pos_choice.connect_changed(move |choice| {
            if let Some(mode) = choice.active_id() {
                let mode = mode.to_string();
                {
                    let mut c = lock(&cfg);
                    c.window_position = mode.clone();
                    save_config(&c);
                }
                if mode == "center" {
                    position_window(&win_pos, "center");
                }
            }
        });
    }

    if let Some(settings) = gtk::Settings::default() {
        let cfg_theme = cfg.clone();
        let provider_theme = provider.clone();
        settings.connect_notify_local(Some("gtk-theme-name"), move |_, _| {
            let mode = lock(&cfg_theme).theme_mode.clone();
            apply_theme(&provider_theme, &mode);
        });
        let cfg_preference = cfg.clone();
        let provider_preference = provider.clone();
        settings.connect_notify_local(Some("gtk-application-prefer-dark-theme"), move |_, _| {
            let mode = lock(&cfg_preference).theme_mode.clone();
            if mode == "system" {
                apply_theme(&provider_preference, &mode);
            }
        });
    }

    {
        let cfg = cfg.clone();
        let cmd_tx = cmd_tx.clone();
        let portal_url_entry = url_entry.clone();
        let code_entry_c = code_entry.clone();
        let pair_error_lbl_portal = pair_error_lbl.clone();
        let gboard_lbl_portal = gboard_lbl.clone();
        btn_open_portal.connect_clicked(move |_| {
            let raw_url = portal_url_entry.text().to_string();
            if raw_url.trim().is_empty() {
                pair_error_lbl_portal.set_text("Enter the phone portal address first.");
                pair_error_lbl_portal.set_visible(true);
                return;
            }
            pair_error_lbl_portal.set_visible(false);
            let url = normalize_url(&raw_url);
            match std::process::Command::new("xdg-open").arg(&url).spawn() {
                Ok(_) => {
                    gboard_lbl_portal.set_text("Phone: Opened portal");
                    gboard_lbl_portal.set_tooltip_text(Some("Phone: Opened portal in browser"));
                }
                Err(e) => {
                    pair_error_lbl_portal.set_text(&format!("Could not open browser: {e}"));
                    pair_error_lbl_portal.set_visible(true);
                }
            }
        });

        let err_lbl_u = pair_error_lbl.clone();
        let btn_pair_u = btn_pair.clone();
        url_entry.connect_changed(move |_| {
            err_lbl_u.set_visible(false);
            btn_pair_u.style_context().remove_class("paired-btn");
            btn_pair_u.set_label("Pair bridge");
        });
        let err_lbl_c = pair_error_lbl.clone();
        let btn_pair_c = btn_pair.clone();
        code_entry.connect_changed(move |_| {
            err_lbl_c.set_visible(false);
            btn_pair_c.style_context().remove_class("paired-btn");
            btn_pair_c.set_label("Pair bridge");
        });

        let btn_pair_enter_u = btn_pair.clone();
        url_entry.connect_activate(move |_| btn_pair_enter_u.clicked());
        let btn_pair_enter_c = btn_pair.clone();
        code_entry.connect_activate(move |_| btn_pair_enter_c.clicked());

        {
            let cfg_d = cfg.clone();
            let cmd_tx_d = cmd_tx.clone();
            let code_entry_d = code_entry_c.clone();
            let err_lbl_d = pair_error_lbl.clone();
            let btn_pair_d = btn_pair.clone();
            let btn_disc_self = btn_disconnect.clone();
            let gboard_lbl_d = gboard_lbl.clone();
            let status_dot_d = status_dot.clone();
            let phone_paired_d = phone_paired.clone();
            let phone_status_gen_d = phone_status_gen.clone();
            btn_disconnect.connect_clicked(move |_| {
                {
                    let mut c = lock(&cfg_d);
                    c.gboard_enabled = false;
                    c.pairing_code.clear();
                    save_config(&c);
                }
                phone_paired_d.set(false);
                phone_status_gen_d.set(phone_status_gen_d.get().wrapping_add(1));
                code_entry_d.set_text("");
                err_lbl_d.set_visible(false);
                btn_pair_d.style_context().remove_class("paired-btn");
                btn_pair_d.set_label("Pair bridge");
                btn_disc_self.set_sensitive(false);
                let ctx = status_dot_d.style_context();
                ctx.remove_class("dot-paired");
                ctx.remove_class("dot-error");
                ctx.add_class("dot-idle");
                gboard_lbl_d.set_text("Phone: Not connected");
                gboard_lbl_d.set_tooltip_text(Some("Phone: Not connected"));
                let _ = cmd_tx_d.send(SyncCmd::Disconnect);
            });
        }

        let gboard_lbl = gboard_lbl.clone();
        let status_dot = status_dot.clone();
        let btn_pair_click = btn_pair.clone();
        let btn_disc_pair = btn_disconnect.clone();
        let phone_paired_p = phone_paired.clone();
        let phone_status_gen_p = phone_status_gen.clone();
        btn_pair.connect_clicked(move |_| {
            let raw_url = url_entry.text().to_string();
            if raw_url.trim().is_empty() || raw_url.trim().contains(char::is_whitespace) {
                pair_error_lbl.set_text("Enter a valid phone Web Clipboard URL.");
                pair_error_lbl.set_visible(true);
                return;
            }
            let url = normalize_url(&raw_url);
            url_entry.set_text(&url);
            let code = code_entry_c.text().trim().to_string();
            if code.len() != 4 || !code.chars().all(|c| c.is_ascii_digit()) {
                pair_error_lbl.set_text("Enter the 4-digit numeric pairing code.");
                pair_error_lbl.set_visible(true);
            } else {
                pair_error_lbl.set_visible(false);
                {
                    let mut c = lock(&cfg);
                    c.gboard_enabled = true;
                    c.gboard_url = url.clone();
                    c.pairing_code = code.clone();
                    save_config(&c);
                }
                phone_paired_p.set(false);
                phone_status_gen_p.set(phone_status_gen_p.get().wrapping_add(1));
                btn_pair_click.style_context().remove_class("paired-btn");
                btn_pair_click.set_label("Pairing…");
                let ctx = status_dot.style_context();
                ctx.remove_class("dot-paired");
                ctx.remove_class("dot-error");
                ctx.add_class("dot-idle");
                gboard_lbl.set_text("Phone: Pairing...");
                gboard_lbl.set_tooltip_text(Some("Phone: Pairing..."));
                btn_disc_pair.set_sensitive(true);
                let _ = cmd_tx.send(SyncCmd::Pair { url, code });
            }
        });
    }

    // Focus-out auto-close (only on History view, skipped while dialogs/dropdowns are open).
    // Uses both focus-out-event and is-active notify with a brief settle check so transient
    // same-window focus shifts and hide() races are ignored, and falls back to an X11-only
    // outside-click watcher if the window manager refuses to focus the popup on show.
    let blur_check_pending = Rc::new(Cell::new(false));
    let unfocused_watcher_active = Rc::new(Cell::new(false));
    let is_wayland_session = env::var("XDG_SESSION_TYPE")
        .map(|v| v.eq_ignore_ascii_case("wayland"))
        .unwrap_or(false)
        || env::var_os("WAYLAND_DISPLAY").is_some();

    let window_pinned = Rc::new(Cell::new(false));
    {
        let window_pinned = window_pinned.clone();
        btn_pin_win.connect_toggled(move |b| {
            let pinned = b.is_active();
            window_pinned.set(pinned);
            if pinned {
                b.style_context().add_class("action-pinned");
                b.set_tooltip_text(Some("Window pinned — click outside won't close"));
            } else {
                b.style_context().remove_class("action-pinned");
                b.set_tooltip_text(Some("Keep window open when clicking outside"));
            }
        });
    }

    let maybe_close_on_blur = {
        let cfg = cfg.clone();
        let close_fn = close_or_hide.clone();
        let modal_open = modal_open.clone();
        let menu_open = menu_open.clone();
        let window_pinned = window_pinned.clone();
        let theme_choice = theme_choice.clone();
        let pos_choice = pos_choice.clone();
        let stack = stack.clone();
        let last_focus_hide = last_focus_hide.clone();
        let blur_check_pending = blur_check_pending.clone();
        move |w: &gtk::Window| {
            if !w.is_visible() || blur_check_pending.get() {
                return;
            }
            let on_popup_tab = stack.visible_child_name().as_deref() != Some("settings");
            if !on_popup_tab
                || !lock(&cfg).close_on_focus_out
                || window_pinned.get()
                || modal_open.get()
                || menu_open.get()
                || theme_choice.is_popup_shown()
                || pos_choice.is_popup_shown()
            {
                return;
            }
            blur_check_pending.set(true);
            let w_c = w.clone();
            let cfg_c = cfg.clone();
            let close_fn_c = close_fn.clone();
            let modal_open_c = modal_open.clone();
            let menu_open_c = menu_open.clone();
            let window_pinned_c = window_pinned.clone();
            let theme_choice_c = theme_choice.clone();
            let pos_choice_c = pos_choice.clone();
            let stack_c = stack.clone();
            let last_focus_hide_c = last_focus_hide.clone();
            let pending_c = blur_check_pending.clone();
            glib::timeout_add_local(Duration::from_millis(40), move || {
                pending_c.set(false);
                let still_popup_tab = stack_c.visible_child_name().as_deref() != Some("settings");
                if w_c.is_visible()
                    && still_popup_tab
                    && lock(&cfg_c).close_on_focus_out
                    && !window_pinned_c.get()
                    && !modal_open_c.get()
                    && !menu_open_c.get()
                    && !theme_choice_c.is_popup_shown()
                    && !pos_choice_c.is_popup_shown()
                    && !w_c.is_active()
                    && !w_c.has_toplevel_focus()
                {
                    last_focus_hide_c.set(Some(Instant::now()));
                    close_fn_c(&w_c);
                }
                glib::ControlFlow::Break
            });
        }
    };

    {
        let maybe_blur = maybe_close_on_blur.clone();
        let alt_badges = alt_badges.clone();
        let alt_held = alt_held.clone();
        win.connect_focus_out_event(move |w, _| {
            alt_held.set(false);
            for b in alt_badges.borrow().iter() {
                b.set_visible(false);
            }
            maybe_blur(w);
            glib::Propagation::Proceed
        });
    }
    {
        let maybe_blur = maybe_close_on_blur.clone();
        win.connect_is_active_notify(move |w| {
            if !w.is_active() {
                maybe_blur(w);
            }
        });
    }

    let ensure_focus_and_watch_outside = {
        let cfg = cfg.clone();
        let close_fn = close_or_hide.clone();
        let modal_open = modal_open.clone();
        let menu_open = menu_open.clone();
        let window_pinned = window_pinned.clone();
        let theme_choice = theme_choice.clone();
        let pos_choice = pos_choice.clone();
        let stack = stack.clone();
        let search_entry = search_entry.clone();
        let last_focus_hide = last_focus_hide.clone();
        let unfocused_watcher_active = unfocused_watcher_active.clone();
        move |w: &gtk::Window| {
            // Re-present after X11 maps the window so focus-stealing checks don't drop focus.
            let w_retry = w.clone();
            let search_retry = search_entry.clone();
            let stack_retry = stack.clone();
            glib::timeout_add_local(Duration::from_millis(25), move || {
                if w_retry.is_visible() && !w_retry.is_active() {
                    w_retry.present();
                    if WidgetExt::is_visible(&search_retry)
                        && stack_retry.visible_child_name().as_deref() != Some("settings")
                    {
                        search_retry.grab_focus();
                    }
                }
                glib::ControlFlow::Break
            });

            if is_wayland_session {
                return;
            }
            let w_chk = w.clone();
            let cfg_c = cfg.clone();
            let close_fn_c = close_fn.clone();
            let modal_open_c = modal_open.clone();
            let menu_open_c = menu_open.clone();
            let window_pinned_c = window_pinned.clone();
            let theme_choice_c = theme_choice.clone();
            let pos_choice_c = pos_choice.clone();
            let stack_c = stack.clone();
            let last_focus_hide_c = last_focus_hide.clone();
            let watcher_flag = unfocused_watcher_active.clone();
            glib::timeout_add_local(Duration::from_millis(120), move || {
                let on_popup_tab = stack_c.visible_child_name().as_deref() != Some("settings");
                if !w_chk.is_visible()
                    || w_chk.is_active()
                    || w_chk.has_toplevel_focus()
                    || !on_popup_tab
                    || !lock(&cfg_c).close_on_focus_out
                    || window_pinned_c.get()
                    || watcher_flag.get()
                {
                    return glib::ControlFlow::Break;
                }
                watcher_flag.set(true);
                let saw_released = Rc::new(Cell::new(false));
                let w_p = w_chk.clone();
                let cfg_p = cfg_c.clone();
                let close_fn_p = close_fn_c.clone();
                let modal_open_p = modal_open_c.clone();
                let menu_open_p = menu_open_c.clone();
                let window_pinned_p = window_pinned_c.clone();
                let theme_choice_p = theme_choice_c.clone();
                let pos_choice_p = pos_choice_c.clone();
                let stack_p = stack_c.clone();
                let last_focus_hide_p = last_focus_hide_c.clone();
                let flag_p = watcher_flag.clone();
                glib::timeout_add_local(Duration::from_millis(80), move || {
                    let on_popup_tab_now =
                        stack_p.visible_child_name().as_deref() != Some("settings");
                    if !w_p.is_visible()
                        || w_p.is_active()
                        || w_p.has_toplevel_focus()
                        || !on_popup_tab_now
                        || !lock(&cfg_p).close_on_focus_out
                        || window_pinned_p.get()
                    {
                        flag_p.set(false);
                        return glib::ControlFlow::Break;
                    }
                    if modal_open_p.get()
                        || menu_open_p.get()
                        || theme_choice_p.is_popup_shown()
                        || pos_choice_p.is_popup_shown()
                    {
                        return glib::ControlFlow::Continue;
                    }
                    let sample = gdk::Display::default()
                        .and_then(|d| d.default_seat())
                        .and_then(|s| s.pointer())
                        .and_then(|ptr| {
                            gdk::Screen::default()
                                .and_then(|sc| sc.root_window())
                                .map(|root| root.device_position(&ptr))
                        });
                    if let Some((_, px, py, mask)) = sample {
                        let btn_mask = gdk::ModifierType::BUTTON1_MASK
                            | gdk::ModifierType::BUTTON2_MASK
                            | gdk::ModifierType::BUTTON3_MASK;
                        let pressed = mask.intersects(btn_mask);
                        if !pressed {
                            saw_released.set(true);
                        } else if saw_released.get() {
                            let (wx, wy) = w_p.position();
                            let (ww, wh) = w_p.size();
                            let inside = ww > 0
                                && wh > 0
                                && px >= wx
                                && px < wx + ww
                                && py >= wy
                                && py < wy + wh;
                            if !inside {
                                flag_p.set(false);
                                last_focus_hide_p.set(Some(Instant::now()));
                                close_fn_p(&w_p);
                                return glib::ControlFlow::Break;
                            }
                        }
                    }
                    glib::ControlFlow::Continue
                });
                glib::ControlFlow::Break
            });
        }
    };

    // Keyboard navigation, Delete (or Shift+Delete), & Alt+1..9 quick paste
    {
        let listbox = listbox.clone();
        let scroll = scroll.clone();
        let stack = stack.clone();
        let search_entry = search_entry.clone();
        let btn_search = btn_search.clone();
        let close_fn = close_or_hide.clone();
        let sw_view = switch_view.clone();
        let act = activate_row_idx.clone();
        let alt_held = alt_held.clone();
        let alt_badges = alt_badges.clone();
        let row_items = row_items.clone();
        let store = store.clone();
        let thumb_cache = thumb_cache.clone();
        let large_thumb_cache = large_thumb_cache.clone();
        let first_picker_glyph = first_picker_glyph.clone();
        let insert_glyph = insert_glyph.clone();
        let refresh = refresh_ui.clone();
        win.connect_key_press_event(move |w, ev| {
            let kv = ev.keyval();
            let view = stack.visible_child_name().map(|s| s.to_string());
            let on_history = view.as_deref() == Some("history");
            let on_picker = matches!(view.as_deref(), Some("emoji") | Some("symbols"));

            if (on_history || on_picker)
                && ev.state().contains(gdk::ModifierType::CONTROL_MASK)
                && (kv == keys::f || kv == keys::F)
            {
                if btn_search.is_active() {
                    search_entry.grab_focus();
                    search_entry.select_region(0, -1);
                } else {
                    btn_search.set_active(true);
                }
                return glib::Propagation::Stop;
            }

            if kv == keys::Alt_L || kv == keys::Alt_R {
                if on_history {
                    alt_held.set(true);
                    for b in alt_badges.borrow().iter() {
                        b.set_visible(true);
                    }
                }
                return glib::Propagation::Proceed;
            }

            if kv == keys::Escape {
                if (on_history || on_picker) && btn_search.is_active() {
                    btn_search.set_active(false);
                } else if !on_history {
                    sw_view("history");
                } else {
                    close_fn(w);
                }
                return glib::Propagation::Stop;
            }

            if on_picker && (kv == keys::Return || kv == keys::KP_Enter) {
                if let Some(glyph) = *first_picker_glyph.borrow() {
                    insert_glyph(glyph, true);
                }
                return glib::Propagation::Stop;
            }

            if on_history {
                let plain_delete = kv == keys::Delete && search_entry.text().is_empty();
                let shift_delete =
                    ev.state().contains(gdk::ModifierType::SHIFT_MASK) && kv == keys::Delete;
                if plain_delete || shift_delete {
                    if let Some(row) = listbox.selected_row() {
                        let idx = row.index() as usize;
                        let item = row_items.borrow().get(idx).cloned();
                        if let Some(item) = item {
                            if let Some(p) = store.delete(item.id) {
                                thumb_cache.borrow_mut().remove(&p);
                                large_thumb_cache.borrow_mut().remove(&p);
                            }
                            refresh();
                        }
                    }
                    return glib::Propagation::Stop;
                }

                if ev.state().contains(gdk::ModifierType::MOD1_MASK) {
                    let quick_idx = match kv {
                        k if k == keys::_1 || k == keys::KP_1 => Some(0),
                        k if k == keys::_2 || k == keys::KP_2 => Some(1),
                        k if k == keys::_3 || k == keys::KP_3 => Some(2),
                        k if k == keys::_4 || k == keys::KP_4 => Some(3),
                        k if k == keys::_5 || k == keys::KP_5 => Some(4),
                        k if k == keys::_6 || k == keys::KP_6 => Some(5),
                        k if k == keys::_7 || k == keys::KP_7 => Some(6),
                        k if k == keys::_8 || k == keys::KP_8 => Some(7),
                        k if k == keys::_9 || k == keys::KP_9 => Some(8),
                        _ => None,
                    };
                    if let Some(idx) = quick_idx {
                        act(w, idx);
                        return glib::Propagation::Stop;
                    }
                }

                if kv == keys::Down || kv == keys::Up {
                    let count = listbox.children().len() as i32;
                    if count > 0 {
                        let cur = listbox.selected_row().map(|r| r.index()).unwrap_or(0);
                        let next = if kv == keys::Down {
                            (cur + 1).min(count - 1)
                        } else {
                            (cur - 1).max(0)
                        };
                        if let Some(row) = listbox.row_at_index(next) {
                            listbox.select_row(Some(&row));
                            let alloc = row.allocation();
                            let vadj = ScrolledWindowExt::vadjustment(&scroll);
                            let y = alloc.y() as f64;
                            let h = alloc.height() as f64;
                            let val = vadj.value();
                            let page = vadj.page_size();
                            if y < val {
                                vadj.set_value(y);
                            } else if y + h > val + page {
                                vadj.set_value((y + h - page).max(0.0));
                            }
                        }
                    }
                    return glib::Propagation::Stop;
                }
                if kv == keys::Return || kv == keys::KP_Enter {
                    if let Some(row) = listbox.selected_row() {
                        act(w, row.index() as usize);
                    }
                    return glib::Propagation::Stop;
                }
            }
            glib::Propagation::Proceed
        });
    }

    {
        let alt_held = alt_held.clone();
        let alt_badges = alt_badges.clone();
        win.connect_key_release_event(move |_, ev| {
            let kv = ev.keyval();
            if kv == keys::Alt_L || kv == keys::Alt_R {
                alt_held.set(false);
                for b in alt_badges.borrow().iter() {
                    b.set_visible(false);
                }
            }
            glib::Propagation::Proceed
        });
    }

    // Event-driven UI event drainer (zero idle wakeups, coalesced refresh, reentrancy-safe)
    {
        let ui_bus_drain = ui_bus.clone();
        let win = win.clone();
        let search_entry = search_entry.clone();
        let btn_search = btn_search.clone();
        let store = store.clone();
        let cfg = cfg.clone();
        let clipboard = clipboard.clone();
        let last_digests = last_digests.clone();
        let gboard_lbl = gboard_lbl.clone();
        let status_dot = status_dot.clone();
        let status_lbl = status_lbl.clone();
        let btn_pause = btn_pause.clone();
        let btn_pair = btn_pair.clone();
        let btn_disconnect = btn_disconnect.clone();
        let code_entry = code_entry.clone();
        let paused = paused.clone();
        let cmd_tx = cmd_tx.clone();
        let refresh = refresh_ui.clone();
        let close_fn = close_or_hide.clone();
        let ensure_focus_and_watch_outside = ensure_focus_and_watch_outside.clone();
        let sw_view = switch_view.clone();
        let last_focus_hide = last_focus_hide.clone();
        let row_items = row_items.clone();
        let copied_flash_gen = copied_flash_gen.clone();
        let mode_syncing = mode_syncing.clone();
        let phone_paired = phone_paired.clone();
        let phone_status_gen = phone_status_gen.clone();

        set_ui_drainer(Box::new(move || {
                let mut needs_refresh = false;
                loop {
                    let evs = ui_bus_drain.pop_all();
                    if evs.is_empty() {
                        break;
                    }
                    for ev in evs {
                        match ev {
                            UiEvent::Refresh => {
                                needs_refresh = true;
                            }
                            ev @ (UiEvent::CopyClip(_) | UiEvent::CopyPlain(_)) => {
                                let (cid, plain_only) = match ev {
                                    UiEvent::CopyPlain(id) => (id, true),
                                    UiEvent::CopyClip(id) => (id, false),
                                    _ => unreachable!(),
                                };
                                let item = row_items
                                    .borrow()
                                    .iter()
                                    .find(|r| r.id == cid)
                                    .cloned()
                                    .or_else(|| store.get_by_id(cid));
                                if let Some(item) = item {
                                    let reorder = lock(&cfg).reorder_on_paste;
                                    if copy_item_to_clipboard(
                                        &item,
                                        &store,
                                        &last_digests,
                                        &clipboard,
                                        plain_only,
                                        reorder,
                                    ) {
                                        if reorder {
                                            refresh();
                                            needs_refresh = false;
                                        }
                                        let gen = copied_flash_gen.get().wrapping_add(1);
                                        copied_flash_gen.set(gen);
                                        status_lbl.set_text(if plain_only {
                                            "Copied plain text!"
                                        } else {
                                            "Copied!"
                                        });
                                        let status_lbl_c = status_lbl.clone();
                                        let flash_c = copied_flash_gen.clone();
                                        let items_c = row_items.clone();
                                        glib::timeout_add_local(
                                            Duration::from_millis(1400),
                                            move || {
                                                if flash_c.get() == gen {
                                                    let n = items_c.borrow().len();
                                                    let txt = if n == 1 {
                                                        "1 clip".to_string()
                                                    } else {
                                                        format!("{n} clips")
                                                    };
                                                    status_lbl_c.set_text(&txt);
                                                }
                                                glib::ControlFlow::Break
                                            },
                                        );
                                    }
                                }
                            }
                            UiEvent::PastePlain(cid) => {
                                let item = row_items
                                    .borrow()
                                    .iter()
                                    .find(|r| r.id == cid)
                                    .cloned()
                                    .or_else(|| store.get_by_id(cid));
                                if let Some(item) = item {
                                    if set_item_on_clipboard(
                                        &item,
                                        &last_digests,
                                        &clipboard,
                                        true,
                                    ) {
                                        let (do_paste, do_reorder) = {
                                            let c = lock(&cfg);
                                            (c.auto_paste, c.reorder_on_paste)
                                        };
                                        close_fn(&win);
                                        if do_paste {
                                            trigger_auto_paste(ui_bus_drain.clone());
                                        }
                                        if do_reorder {
                                            let store_c = store.clone();
                                            let id = item.id;
                                            glib::idle_add_local(move || {
                                                store_c.touch(id);
                                                glib::ControlFlow::Break
                                            });
                                        }
                                    }
                                }
                            }
                            UiEvent::ToggleWindow => {
                                if win.is_visible() {
                                    close_fn(&win);
                                    needs_refresh = false;
                                } else {
                                    let bounced = last_focus_hide
                                        .take()
                                        .map(|t| t.elapsed() < Duration::from_millis(260))
                                        .unwrap_or(false);
                                    if !bounced {
                                        mode_syncing.set(true);
                                        if btn_search.is_active() {
                                            btn_search.set_active(false);
                                        }
                                        if !search_entry.text().is_empty() {
                                            search_entry.set_text("");
                                        }
                                        mode_syncing.set(false);
                                        sw_view("history");
                                        needs_refresh = false;
                                        let pos_mode = lock(&cfg).window_position.clone();
                                        position_window(&win, &pos_mode);
                                        win.set_keep_above(true);
                                        win.show_all();
                                        win.present();
                                        ensure_focus_and_watch_outside(&win);
                                        if !paused.load(Ordering::Relaxed) {
                                            let clipboard_c = clipboard.clone();
                                            let store_c = store.clone();
                                            let cfg_c = cfg.clone();
                                            let digests_c = last_digests.clone();
                                            let cmd_tx_c = cmd_tx.clone();
                                            let ui_bus_c = ui_bus_drain.clone();
                                            let win_c = win.clone();
                                            let paused_c = paused.clone();
                                            glib::idle_add_local(move || {
                                                if !paused_c.load(Ordering::Relaxed) {
                                                    let c = lock(&cfg_c).clone();
                                                    let (pushed, changed) =
                                                        capture_current_clipboard(
                                                            &clipboard_c,
                                                            &store_c,
                                                            &c,
                                                            &digests_c,
                                                        );
                                                    for cmd in pushed {
                                                        let _ = cmd_tx_c.send(cmd);
                                                    }
                                                    if changed && win_c.is_visible() {
                                                        ui_bus_c.send(UiEvent::Refresh);
                                                    }
                                                }
                                                glib::ControlFlow::Break
                                            });
                                        }
                                    }
                                }
                            }
                            UiEvent::ShowWindow => {
                                last_focus_hide.set(None);
                                mode_syncing.set(true);
                                if btn_search.is_active() {
                                    btn_search.set_active(false);
                                }
                                if !search_entry.text().is_empty() {
                                    search_entry.set_text("");
                                }
                                mode_syncing.set(false);
                                sw_view("history");
                                needs_refresh = false;
                                let pos_mode = lock(&cfg).window_position.clone();
                                position_window(&win, &pos_mode);
                                win.set_keep_above(true);
                                win.show_all();
                                win.present();
                                ensure_focus_and_watch_outside(&win);
                                if !paused.load(Ordering::Relaxed) {
                                    let clipboard_c = clipboard.clone();
                                    let store_c = store.clone();
                                    let cfg_c = cfg.clone();
                                    let digests_c = last_digests.clone();
                                    let cmd_tx_c = cmd_tx.clone();
                                    let ui_bus_c = ui_bus_drain.clone();
                                    let win_c = win.clone();
                                    let paused_c = paused.clone();
                                    glib::idle_add_local(move || {
                                        if !paused_c.load(Ordering::Relaxed) {
                                            let c = lock(&cfg_c).clone();
                                            let (pushed, changed) = capture_current_clipboard(
                                                &clipboard_c,
                                                &store_c,
                                                &c,
                                                &digests_c,
                                            );
                                            for cmd in pushed {
                                                let _ = cmd_tx_c.send(cmd);
                                            }
                                            if changed && win_c.is_visible() {
                                                ui_bus_c.send(UiEvent::Refresh);
                                            }
                                        }
                                        glib::ControlFlow::Break
                                    });
                                }
                            }
                            UiEvent::ShowSettings => {
                                last_focus_hide.set(None);
                                needs_refresh = false;
                                sw_view("settings");
                                let pos_mode = lock(&cfg).window_position.clone();
                                position_window(&win, &pos_mode);
                                win.set_keep_above(true);
                                win.show_all();
                                win.present();
                            }
                            UiEvent::SetPaused(p) => {
                                btn_pause.set_active(p);
                            }
                            UiEvent::Quit => {
                                gtk::main_quit();
                            }
                            UiEvent::Status(s) => {
                                // Show auto-paste notices in the left clip status area so they never
                                // clobber Phone pairing state or reset the "Paired ✓" button.
                                if s.starts_with("Install ") || s.starts_with("Auto-paste") {
                                    let gen = copied_flash_gen.get().wrapping_add(1);
                                    copied_flash_gen.set(gen);
                                    status_lbl.set_text(&s);
                                    let status_lbl_c = status_lbl.clone();
                                    let flash_c = copied_flash_gen.clone();
                                    let items_c = row_items.clone();
                                    glib::timeout_add_local(Duration::from_millis(2400), move || {
                                        if flash_c.get() == gen {
                                            let n = items_c.borrow().len();
                                            let txt = if n == 1 {
                                                "1 clip".to_string()
                                            } else {
                                                format!("{n} clips")
                                            };
                                            status_lbl_c.set_text(&txt);
                                        }
                                        glib::ControlFlow::Break
                                    });
                                    continue;
                                }

                                let pgen = phone_status_gen.get().wrapping_add(1);
                                phone_status_gen.set(pgen);

                                let full = format!("Phone: {s}");
                                gboard_lbl.set_text(&full);
                                gboard_lbl.set_tooltip_text(Some(&full));
                                let ctx = status_dot.style_context();
                                ctx.remove_class("dot-idle");
                                ctx.remove_class("dot-paired");
                                ctx.remove_class("dot-error");
                                if s == "Paired" {
                                    phone_paired.set(true);
                                    ctx.add_class("dot-paired");
                                    btn_pair.style_context().add_class("paired-btn");
                                    btn_pair.set_label("Paired ✓");
                                    btn_disconnect.set_sensitive(true);
                                } else if s.starts_with("Sent") {
                                    phone_paired.set(true);
                                    ctx.add_class("dot-paired");
                                    btn_pair.style_context().add_class("paired-btn");
                                    btn_pair.set_label("Paired ✓");
                                    btn_disconnect.set_sensitive(true);
                                    let gl_c = gboard_lbl.clone();
                                    let pp_c = phone_paired.clone();
                                    let pg_c = phone_status_gen.clone();
                                    glib::timeout_add_local(Duration::from_millis(2200), move || {
                                        if pg_c.get() == pgen && pp_c.get() {
                                            gl_c.set_text("Phone: Paired");
                                            gl_c.set_tooltip_text(Some("Phone: Paired"));
                                        }
                                        glib::ControlFlow::Break
                                    });
                                } else if s.starts_with("Push Err") {
                                    ctx.add_class("dot-error");
                                    if !phone_paired.get() {
                                        btn_pair.style_context().remove_class("paired-btn");
                                        btn_pair.set_label("Pair bridge");
                                    }
                                } else if s.contains("Err")
                                    || s.contains("first")
                                    || s.contains("404")
                                    || s.contains("Wrong")
                                    || s.contains("Code changed")
                                {
                                    phone_paired.set(false);
                                    ctx.add_class("dot-error");
                                    btn_pair.style_context().remove_class("paired-btn");
                                    btn_pair.set_label("Pair bridge");
                                    if s.contains("Code changed") {
                                        code_entry.set_text("");
                                        btn_disconnect.set_sensitive(false);
                                    }
                                } else {
                                    if s == "Not connected" {
                                        phone_paired.set(false);
                                        btn_disconnect.set_sensitive(false);
                                    }
                                    ctx.add_class("dot-idle");
                                    btn_pair.style_context().remove_class("paired-btn");
                                    btn_pair.set_label("Pair bridge");
                                }
                            }
                            UiEvent::PhoneClip(txt) => {
                                let c = lock(&cfg).clone();
                                store.upsert_text(&txt, "phone", c.max_items);
                                if c.auto_pull {
                                    lock(&last_digests).text = sha256_hex(&format!("text:{txt}"));
                                    clipboard.set_text(&txt);
                                    clipboard.store();
                                }
                                if win.is_visible() {
                                    needs_refresh = true;
                                }
                            }
                            UiEvent::PhoneImage { mime, bytes } => {
                                let c = lock(&cfg).clone();
                                if c.capture_images {
                                    if let Ok(loader) = PixbufLoader::with_mime_type(mime) {
                                        let oversized = Rc::new(Cell::new(false));
                                        let oversized_c = oversized.clone();
                                        loader.connect_size_prepared(move |l, w, h| {
                                            if w <= 0
                                                || h <= 0
                                                || w > MAX_IMAGE_DIM
                                                || h > MAX_IMAGE_DIM
                                                || (w as i64 * h as i64) > MAX_IMAGE_PIXELS
                                            {
                                                oversized_c.set(true);
                                                l.set_size(1, 1);
                                            }
                                        });
                                        if loader.write(&bytes).is_ok()
                                            && !oversized.get()
                                            && loader.close().is_ok()
                                            && !oversized.get()
                                        {
                                            if let Some(pb) = loader.pixbuf() {
                                                if let Some((png, _)) = pixbuf_png_digest(&pb) {
                                                    if let Some((d, _, _)) =
                                                        store.upsert_image(&png, "phone", c.max_items)
                                                    {
                                                        if c.auto_pull {
                                                            lock(&last_digests).image = d;
                                                            clipboard.set_image(&pb);
                                                            clipboard.store();
                                                        }
                                                        if win.is_visible() {
                                                            needs_refresh = true;
                                                        }
                                                    }
                                                }
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
                if needs_refresh {
                    refresh();
                }
        }));
        ui_bus.kick();
    }

    if !start_hidden {
        let pos_mode = lock(&cfg).window_position.clone();
        position_window(&win, &pos_mode);
        win.show_all();
        win.present();
        ensure_focus_and_watch_outside(&win);
    }

    gtk::main();

    clear_ui_drainer();
    let _ = fs::remove_file(sock_path());
}
