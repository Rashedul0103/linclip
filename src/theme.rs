use std::f64::consts::PI;

use gdk::prelude::{DeviceExt, MonitorExt, SeatExt};
use gdk_pixbuf::prelude::PixbufLoaderExt;
use gdk_pixbuf::{InterpType, Pixbuf, PixbufLoader};
use gtk::prelude::*;

const APP_ICON_BYTES: &[u8] = include_bytes!("../icon.png");

pub(crate) fn load_app_icon_pixbuf() -> Option<Pixbuf> {
    let loader = PixbufLoader::new();
    loader.write(APP_ICON_BYTES).ok()?;
    loader.close().ok()?;
    loader.pixbuf()
}

pub(crate) fn load_tray_icon_pixmap() -> Vec<ksni::Icon> {
    const CANVAS: usize = 32;
    const INNER: i32 = 20;

    let Some(src) = load_app_icon_pixbuf() else {
        return Vec::new();
    };
    let sw = src.width().max(1) as f64;
    let sh = src.height().max(1) as f64;
    let scale = (INNER as f64 / sw).min(INNER as f64 / sh);
    let tw = (sw * scale).round().clamp(1.0, INNER as f64) as i32;
    let th = (sh * scale).round().clamp(1.0, INNER as f64) as i32;

    let Some(scaled) = src.scale_simple(tw, th, InterpType::Bilinear) else {
        return Vec::new();
    };
    let pb = if scaled.has_alpha() {
        scaled
    } else if let Ok(alpha_pb) = scaled.add_alpha(false, 0, 0, 0) {
        alpha_pb
    } else {
        return Vec::new();
    };
    if pb.n_channels() != 4 || pb.bits_per_sample() != 8 {
        return Vec::new();
    }
    let w = pb.width() as usize;
    let h = pb.height() as usize;
    let ox = (CANVAS.saturating_sub(w)) / 2;
    let oy = (CANVAS.saturating_sub(h)) / 2;
    let stride = pb.rowstride() as usize;
    let pixels = pb.read_pixel_bytes();
    let raw = pixels.as_ref();

    let mut argb = vec![0u8; CANVAS * CANVAS * 4];
    for y in 0..h {
        let src_row = &raw[y * stride..y * stride + w * 4];
        for (x, px) in src_row.chunks_exact(4).enumerate() {
            let dst = ((oy + y) * CANVAS + (ox + x)) * 4;
            argb[dst] = px[3];
            argb[dst + 1] = px[0];
            argb[dst + 2] = px[1];
            argb[dst + 3] = px[2];
        }
    }
    vec![ksni::Icon {
        width: CANVAS as i32,
        height: CANVAS as i32,
        data: argb,
    }]
}

pub(crate) fn icon_button(icon: &str, tooltip: &str) -> gtk::Button {
    let button = gtk::Button::new();
    let image = gtk::Image::from_icon_name(Some(icon), gtk::IconSize::Button);
    button.set_image(Some(&image));
    button.set_always_show_image(true);
    button.set_tooltip_text(Some(tooltip));
    button.set_valign(gtk::Align::Center);
    button
}

pub(crate) fn icon_toggle_button(icon: &str, tooltip: &str) -> gtk::ToggleButton {
    let button = gtk::ToggleButton::new();
    let image = gtk::Image::from_icon_name(Some(icon), gtk::IconSize::Button);
    button.set_image(Some(&image));
    button.set_always_show_image(true);
    button.set_tooltip_text(Some(tooltip));
    button.set_valign(gtk::Align::Center);
    button
}

const LIGHT_CSS: &str = r#"
window.mintclip-popup { background: #F5F6F8; color: #181A1F; border: 1px solid #D4D7DF; border-radius: 12px; }
.mintclip-header { padding: 12px 14px 10px; background: #EFEFF2; border-bottom: 1px solid #E5E7EC; border-top-left-radius: 11px; border-top-right-radius: 11px; }
.mintclip-settings-header { padding: 9px 14px; background: #EFEFF2; border-bottom: 1px solid #E5E7EC; border-top-left-radius: 11px; border-top-right-radius: 11px; }
.mintclip-title { color: #181A1F; font-size: 16px; font-weight: 700; }
.mintclip-subtitle { color: #646A78; font-size: 12px; }
entry.mintclip-search { background: #FFFFFF; color: #181A1F; border: 1px solid #D4D7DF; border-radius: 9px; padding: 5px 10px; min-height: 26px; font-size: 13px; }
entry.mintclip-search:focus { border-color: #1A73E8; }
entry.mintclip-input { background: #FFFFFF; color: #181A1F; border: 1px solid #D4D7DF; border-radius: 8px; padding: 5px 10px; min-height: 24px; font-size: 12px; }
entry.mintclip-input:focus { border-color: #1A73E8; }
.filter-track { background: #E4E6EB; border-radius: 9px; padding: 3px; }
button.filter-tab { background-image: none; background-color: transparent; border: none; border-radius: 7px; padding: 4px 6px; min-height: 20px; font-size: 12px; font-weight: 500; color: #646A78; }
button.filter-tab:hover { background-color: rgba(0, 0, 0, 0.04); color: #181A1F; }
button.filter-tab:checked { background-color: #FFFFFF; color: #181A1F; font-weight: 600; box-shadow: 0 1px 2px rgba(0, 0, 0, 0.08); }
.pause-banner { background: #FEF7E0; color: #9A6700; border-bottom: 1px solid #FDE293; padding: 6px 14px; font-size: 11px; font-weight: 600; }
.pause-banner label { color: #9A6700; font-size: 11px; font-weight: 600; }
.pause-banner button, .pause-banner button label { color: #9A6700; font-size: 11px; font-weight: 700; text-decoration: underline; }
list.mintclip-list { background: #F5F6F8; padding: 8px 6px 10px; }
row.mintclip-row { background: #FFFFFF; border: 1px solid #E2E4E9; border-radius: 10px; margin: 3px 0; padding: 9px 11px; box-shadow: 0 1px 2px rgba(15, 23, 42, 0.04); }
row.mintclip-row:hover { background: #FAFBFD; border-color: #C8CDD6; }
row.mintclip-row:selected { background: #EBF3FE; border-color: #8AB9F5; border-left-width: 3px; border-left-color: #1A73E8; color: #181A1F; }
.clip-text { font-size: 13px; color: #181A1F; }
.hex-code { font-family: monospace; font-size: 13px; font-weight: 600; color: #181A1F; }
.quick-num { background: #EFEFF2; color: #181A1F; border: 1px solid #CFD4DE; border-radius: 6px; min-width: 22px; min-height: 22px; padding: 0 5px; font-size: 11px; font-weight: 700; }
.badge-pin, .badge-phone { background: #E8F0FE; color: #1759B8; border-radius: 99px; padding: 2px 7px; font-size: 10px; font-weight: 700; }
.badge-muted { background: #EFEFF2; color: #646A78; border-radius: 99px; padding: 2px 7px; font-size: 10px; font-weight: 700; }
.float-actions { background: #FFFFFF; border: 1px solid #E2E4E9; border-radius: 8px; padding: 2px; box-shadow: 0 2px 8px rgba(15, 23, 42, 0.12); }
.section-label { color: #646A78; font-size: 11px; font-weight: 700; letter-spacing: 0.6px; }
.settings-card { background: #FFFFFF; border: 1px solid #E2E4E9; border-radius: 10px; padding: 2px 0; }
.setting-title { color: #181A1F; font-size: 13px; font-weight: 600; }
.setting-desc { color: #646A78; font-size: 11px; }
.field-label { color: #646A78; font-size: 11px; font-weight: 600; }
.error-text { color: #D93025; font-size: 11px; font-weight: 500; }
.status-bar { padding: 5px 12px; background: #EFEFF2; border-top: 1px solid #E5E7EC; font-size: 11px; color: #646A78; border-bottom-left-radius: 11px; border-bottom-right-radius: 11px; }
.status-bar label { color: #646A78; font-size: 11px; }
.status-dot { min-width: 7px; min-height: 7px; border-radius: 99px; }
.dot-idle { background-color: #8C92A0; }
.dot-paired { background-color: #1E8E3E; }
.dot-error { background-color: #D93025; }
button, button label { color: #4A505C; }
button { background-image: none; background-color: transparent; border: 1px solid transparent; border-radius: 8px; padding: 3px 5px; min-width: 24px; min-height: 24px; font-size: 12px; }
button:hover { background-color: #E3E6EC; color: #181A1F; }
button:hover label { color: #181A1F; }
button:checked, button:active { background-color: #E8F0FE; color: #1759B8; }
button:checked label, button:active label { color: #1759B8; }
button.action-pinned, button.action-pinned image { color: #1A73E8; }
button.action-delete:hover { background-color: #FCE8E6; color: #D93025; }
button.secondary-btn { border: 1px solid #D4D7DF; background-color: transparent; border-radius: 8px; padding: 4px 10px; min-height: 24px; color: #181A1F; }
button.secondary-btn label { color: #181A1F; font-weight: 500; }
button.secondary-btn:hover { background-color: #E3E6EC; }
button.suggested-action, button.suggested-action label { background-image: none; background-color: #1A73E8; color: #FFFFFF; border-color: #1A73E8; font-weight: 600; padding: 4px 12px; }
button.suggested-action:hover { background-color: #155EBE; }
button.paired-btn, button.paired-btn label { background-color: #1E8E3E; border-color: #1E8E3E; color: #FFFFFF; }
switch { background-image: none; background-color: #CBD0DA; color: transparent; font-size: 0; border-radius: 99px; min-width: 38px; min-height: 20px; border: none; }
switch:checked { background-color: #1A73E8; }
switch slider { background-image: none; background-color: #FFFFFF; border-radius: 99px; min-width: 16px; min-height: 16px; margin: 2px; box-shadow: 0 1px 2px rgba(0, 0, 0, 0.25); }
combobox button, combobox button label { color: #181A1F; background-image: none; background-color: #FFFFFF; border-color: #D4D7DF; border-radius: 7px; padding: 3px 8px; }
spinbutton { background-color: #FFFFFF; color: #181A1F; border: 1px solid #D4D7DF; border-radius: 7px; }
spinbutton entry { background: transparent; color: #181A1F; border: none; min-height: 22px; padding: 2px 6px; }
spinbutton button { border: none; border-left: 1px solid #E5E7EC; border-radius: 0; padding: 2px 6px; min-width: 20px; }
menu { background-color: #FFFFFF; border: 1px solid #D4D7DF; }
menuitem { color: #181A1F; padding: 6px 10px; }
menuitem:hover { background-color: #EBF3FE; }
separator { background-color: #E5E7EC; min-height: 1px; }
scrolledwindow { border: 0; }
"#;

const DARK_CSS: &str = r#"
window.mintclip-popup { background: #16181D; color: #F1F3F7; border: 1px solid #2E3340; border-radius: 12px; }
.mintclip-header { padding: 12px 14px 10px; background: #1C1F26; border-bottom: 1px solid #2B303C; border-top-left-radius: 11px; border-top-right-radius: 11px; }
.mintclip-settings-header { padding: 9px 14px; background: #1C1F26; border-bottom: 1px solid #2B303C; border-top-left-radius: 11px; border-top-right-radius: 11px; }
.mintclip-title { color: #F1F3F7; font-size: 16px; font-weight: 700; }
.mintclip-subtitle { color: #949BA8; font-size: 12px; }
entry.mintclip-search { background: #16181D; color: #F1F3F7; border: 1px solid #333947; border-radius: 9px; padding: 5px 10px; min-height: 26px; font-size: 13px; }
entry.mintclip-search:focus { border-color: #5B9DF9; }
entry.mintclip-input { background: #16181D; color: #F1F3F7; border: 1px solid #333947; border-radius: 8px; padding: 5px 10px; min-height: 24px; font-size: 12px; }
entry.mintclip-input:focus { border-color: #5B9DF9; }
.filter-track { background: #14171D; border-radius: 9px; padding: 3px; }
button.filter-tab { background-image: none; background-color: transparent; border: none; border-radius: 7px; padding: 4px 6px; min-height: 20px; font-size: 12px; font-weight: 500; color: #949BA8; }
button.filter-tab:hover { background-color: rgba(255, 255, 255, 0.05); color: #F1F3F7; }
button.filter-tab:checked { background-color: #2B313D; color: #F1F3F7; font-weight: 600; box-shadow: 0 1px 2px rgba(0, 0, 0, 0.25); }
.pause-banner { background: #2A2417; color: #FCD34D; border-bottom: 1px solid #4A3E20; padding: 6px 14px; font-size: 11px; font-weight: 600; }
.pause-banner label { color: #FCD34D; font-size: 11px; font-weight: 600; }
.pause-banner button, .pause-banner button label { color: #FCD34D; font-size: 11px; font-weight: 700; text-decoration: underline; }
list.mintclip-list { background: #16181D; padding: 8px 6px 10px; }
row.mintclip-row { background: #21252E; border: 1px solid #2E3340; border-radius: 10px; margin: 3px 0; padding: 9px 11px; box-shadow: 0 1px 3px rgba(0, 0, 0, 0.22); }
row.mintclip-row:hover { background: #272C37; border-color: #404759; }
row.mintclip-row:selected { background: #23334B; border-color: #4E7DC2; border-left-width: 3px; border-left-color: #5B9DF9; color: #F1F3F7; }
.clip-text { font-size: 13px; color: #F1F3F7; }
.hex-code { font-family: monospace; font-size: 13px; font-weight: 600; color: #F1F3F7; }
.quick-num { background: #2A303C; color: #F1F3F7; border: 1px solid #3E4656; border-radius: 6px; min-width: 22px; min-height: 22px; padding: 0 5px; font-size: 11px; font-weight: 700; }
.badge-pin, .badge-phone { background: #233554; color: #93C5FD; border-radius: 99px; padding: 2px 7px; font-size: 10px; font-weight: 700; }
.badge-muted { background: #1C1F26; color: #949BA8; border-radius: 99px; padding: 2px 7px; font-size: 10px; font-weight: 700; }
.float-actions { background: #21252E; border: 1px solid #2E3340; border-radius: 8px; padding: 2px; box-shadow: 0 2px 10px rgba(0, 0, 0, 0.4); }
.section-label { color: #949BA8; font-size: 11px; font-weight: 700; letter-spacing: 0.6px; }
.settings-card { background: #21252E; border: 1px solid #2E3340; border-radius: 10px; padding: 2px 0; }
.setting-title { color: #F1F3F7; font-size: 13px; font-weight: 600; }
.setting-desc { color: #949BA8; font-size: 11px; }
.field-label { color: #949BA8; font-size: 11px; font-weight: 600; }
.error-text { color: #F87171; font-size: 11px; font-weight: 500; }
.status-bar { padding: 5px 12px; background: #1C1F26; border-top: 1px solid #2B303C; font-size: 11px; color: #949BA8; border-bottom-left-radius: 11px; border-bottom-right-radius: 11px; }
.status-bar label { color: #949BA8; font-size: 11px; }
.status-dot { min-width: 7px; min-height: 7px; border-radius: 99px; }
.dot-idle { background-color: #6B7280; }
.dot-paired { background-color: #34D399; }
.dot-error { background-color: #F87171; }
button, button label { color: #949BA8; }
button { background-image: none; background-color: transparent; border: 1px solid transparent; border-radius: 8px; padding: 3px 5px; min-width: 24px; min-height: 24px; font-size: 12px; }
button:hover { background-color: #2C3240; color: #F1F3F7; }
button:hover label { color: #F1F3F7; }
button:checked, button:active { background-color: #233554; color: #93C5FD; }
button:checked label, button:active label { color: #93C5FD; }
button.action-pinned, button.action-pinned image { color: #5B9DF9; }
button.action-delete:hover { background-color: rgba(248, 113, 113, 0.16); color: #F87171; }
button.secondary-btn { border: 1px solid #333947; background-color: transparent; border-radius: 8px; padding: 4px 10px; min-height: 24px; color: #F1F3F7; }
button.secondary-btn label { color: #F1F3F7; font-weight: 500; }
button.secondary-btn:hover { background-color: #2C3240; }
button.suggested-action, button.suggested-action label { background-image: none; background-color: #3B82F6; color: #FFFFFF; border-color: #3B82F6; font-weight: 600; padding: 4px 12px; }
button.suggested-action:hover { background-color: #2563EB; }
button.paired-btn, button.paired-btn label { background-color: #16A34A; border-color: #16A34A; color: #FFFFFF; }
switch { background-image: none; background-color: #3E4554; color: transparent; font-size: 0; border-radius: 99px; min-width: 38px; min-height: 20px; border: none; }
switch:checked { background-color: #3B82F6; }
switch slider { background-image: none; background-color: #FFFFFF; border-radius: 99px; min-width: 16px; min-height: 16px; margin: 2px; box-shadow: 0 1px 2px rgba(0, 0, 0, 0.35); }
combobox button, combobox button label { color: #F1F3F7; background-image: none; background-color: #16181D; border-color: #333947; border-radius: 7px; padding: 3px 8px; }
spinbutton { background-color: #16181D; color: #F1F3F7; border: 1px solid #333947; border-radius: 7px; }
spinbutton entry { background: transparent; color: #F1F3F7; border: none; min-height: 22px; padding: 2px 6px; }
spinbutton button { border: none; border-left: 1px solid #2B303C; border-radius: 0; padding: 2px 6px; min-width: 20px; color: #949BA8; }
menu { background-color: #21252E; border: 1px solid #333947; }
menuitem { color: #F1F3F7; padding: 6px 10px; }
menuitem:hover { background-color: #23334B; }
dialog, messagedialog { background-color: #1C1F26; color: #F1F3F7; }
dialog label, messagedialog label { color: #F1F3F7; }
separator { background-color: #2B303C; min-height: 1px; }
scrolledwindow { border: 0; }
"#;

fn system_theme_is_dark() -> bool {
    gtk::Settings::default().map_or(false, |settings| {
        let prefer_dark = settings.property::<bool>("gtk-application-prefer-dark-theme");
        let theme_name = settings.property::<String>("gtk-theme-name").to_lowercase();
        prefer_dark || theme_name.contains("dark")
    })
}

pub(crate) fn apply_theme(provider: &gtk::CssProvider, mode: &str) {
    let dark = match mode {
        "light" => false,
        "dark" => true,
        _ => system_theme_is_dark(),
    };
    let css = if dark { DARK_CSS } else { LIGHT_CSS };
    if let Err(err) = provider.load_from_data(css.as_bytes()) {
        eprintln!("Linclip could not load its selected theme: {err}");
    }
}

pub(crate) fn parse_hex_color(raw: &str) -> Option<(f64, f64, f64, f64)> {
    let s = raw.trim();
    let hex = s.strip_prefix('#')?;
    if !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let byte = |i: usize| u8::from_str_radix(&hex[i..i + 2], 16).ok();
    let nib = |i: usize| u8::from_str_radix(&hex[i..i + 1], 16).ok().map(|v| v * 17);
    match hex.len() {
        3 => Some((
            nib(0)? as f64 / 255.0,
            nib(1)? as f64 / 255.0,
            nib(2)? as f64 / 255.0,
            1.0,
        )),
        4 => Some((
            nib(0)? as f64 / 255.0,
            nib(1)? as f64 / 255.0,
            nib(2)? as f64 / 255.0,
            nib(3)? as f64 / 255.0,
        )),
        6 => Some((
            byte(0)? as f64 / 255.0,
            byte(2)? as f64 / 255.0,
            byte(4)? as f64 / 255.0,
            1.0,
        )),
        8 => Some((
            byte(0)? as f64 / 255.0,
            byte(2)? as f64 / 255.0,
            byte(4)? as f64 / 255.0,
            byte(6)? as f64 / 255.0,
        )),
        _ => None,
    }
}

pub(crate) fn draw_rounded_rect(cr: &gtk::cairo::Context, x: f64, y: f64, w: f64, h: f64, r: f64) {
    cr.new_sub_path();
    cr.arc(x + w - r, y + r, r, -PI / 2.0, 0.0);
    cr.arc(x + w - r, y + h - r, r, 0.0, PI / 2.0);
    cr.arc(x + r, y + h - r, r, PI / 2.0, PI);
    cr.arc(x + r, y + r, r, PI, 3.0 * PI / 2.0);
    cr.close_path();
}

pub(crate) fn resize_edge_at(x: f64, y: f64, w: i32, h: i32) -> Option<(gdk::WindowEdge, &'static str)> {
    const B: f64 = 7.0;
    let wf = w as f64;
    let hf = h as f64;
    let left = x <= B;
    let right = x >= wf - B;
    let top = y <= B;
    let bottom = y >= hf - B;
    match (left, right, top, bottom) {
        (true, _, true, _) => Some((gdk::WindowEdge::NorthWest, "nwse-resize")),
        (_, true, true, _) => Some((gdk::WindowEdge::NorthEast, "nesw-resize")),
        (true, _, _, true) => Some((gdk::WindowEdge::SouthWest, "nesw-resize")),
        (_, true, _, true) => Some((gdk::WindowEdge::SouthEast, "nwse-resize")),
        (true, _, _, _) => Some((gdk::WindowEdge::West, "ew-resize")),
        (_, true, _, _) => Some((gdk::WindowEdge::East, "ew-resize")),
        (_, _, true, _) => Some((gdk::WindowEdge::North, "ns-resize")),
        (_, _, _, true) => Some((gdk::WindowEdge::South, "ns-resize")),
        _ => None,
    }
}

pub(crate) fn position_window(win: &gtk::Window, mode: &str) {
    let (cw, ch) = win.size();
    let win_w = cw.max(360);
    let win_h = ch.max(400);
    if let Some(display) = gdk::Display::default() {
        let pointer_pos = display
            .default_seat()
            .and_then(|s| s.pointer())
            .map(|p| {
                let (_, px, py) = p.position();
                (px, py)
            });

        if mode == "cursor" {
            if let Some((px, py)) = pointer_pos {
                let (wa_x, wa_y, wa_w, wa_h) = display
                    .monitor_at_point(px, py)
                    .map(|m| {
                        let r = m.workarea();
                        (r.x(), r.y(), r.width(), r.height())
                    })
                    .unwrap_or((0, 0, 1920, 1080));

                let mut x = px + 12;
                let mut y = py + 12;
                if x + win_w > wa_x + wa_w - 8 {
                    x = px - win_w - 12;
                }
                if y + win_h > wa_y + wa_h - 8 {
                    y = py - win_h - 12;
                }
                x = x.clamp(wa_x + 8, (wa_x + wa_w - win_w - 8).max(wa_x + 8));
                y = y.clamp(wa_y + 8, (wa_y + wa_h - win_h - 8).max(wa_y + 8));
                win.move_(x, y);
                return;
            }
        }

        let mon = pointer_pos
            .and_then(|(px, py)| display.monitor_at_point(px, py))
            .or_else(|| display.primary_monitor())
            .or_else(|| display.monitor(0));
        if let Some(m) = mon {
            let r = m.workarea();
            let x = r.x() + (r.width() - win_w) / 2;
            let y = r.y() + (r.height() - win_h) / 2;
            win.move_(x, y);
            return;
        }
    }
    win.set_position(gtk::WindowPosition::Center);
}
