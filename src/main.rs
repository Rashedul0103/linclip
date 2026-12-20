use std::cell::{Cell, RefCell};
use std::collections::{HashMap, VecDeque};
use std::env;
use std::f64::consts::PI;
use std::fs;
use std::io::{Read, Write};
use std::os::unix::fs::{FileTypeExt, PermissionsExt};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc, Mutex, MutexGuard};
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use gdk::keys::constants as keys;
use gdk::prelude::{DeviceExt, MonitorExt, SeatExt};
use gdk_pixbuf::prelude::PixbufLoaderExt;
use gdk_pixbuf::{InterpType, Pixbuf, PixbufLoader};
use gtk::prelude::*;
use ksni::blocking::TrayMethods as _;
use ksni::menu::{CheckmarkItem, MenuItem, StandardItem};
use rusqlite::{params, Connection};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

const APP_ICON_BYTES: &[u8] = include_bytes!("../icon.png");
const MAX_TEXT_BYTES: usize = 1_048_576; // 1 MB
const MAX_IMAGE_BYTES: usize = 10 * 1024 * 1024; // 10 MB
const MAX_IMAGE_DIM: i32 = 8192;
const MAX_IMAGE_PIXELS: i64 = 33_554_432;

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

fn load_app_icon_pixbuf() -> Option<Pixbuf> {
    let loader = PixbufLoader::new();
    loader.write(APP_ICON_BYTES).ok()?;
    loader.close().ok()?;
    loader.pixbuf()
}

fn load_tray_icon_pixmap() -> Vec<ksni::Icon> {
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

fn icon_button(icon: &str, tooltip: &str) -> gtk::Button {
    let button = gtk::Button::new();
    let image = gtk::Image::from_icon_name(Some(icon), gtk::IconSize::Button);
    button.set_image(Some(&image));
    button.set_always_show_image(true);
    button.set_tooltip_text(Some(tooltip));
    button.set_valign(gtk::Align::Center);
    button
}

fn icon_toggle_button(icon: &str, tooltip: &str) -> gtk::ToggleButton {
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

fn apply_theme(provider: &gtk::CssProvider, mode: &str) {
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

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
struct Config {
    theme_mode: String,
    window_position: String,
    close_on_focus_out: bool,
    max_items: usize,
    keep_in_background: bool,
    auto_paste: bool,
    capture_images: bool,
    gboard_enabled: bool,
    gboard_url: String,
    pairing_code: String,
    pair_path: String,
    poll_path: String,
    send_path: String,
    image_send_path: String,
    pair_field: String,
    text_field: String,
    poll_interval_ms: u64,
    auto_pull: bool,
    auto_push: bool,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            theme_mode: "system".into(),
            window_position: "center".into(),
            close_on_focus_out: true,
            max_items: 200,
            keep_in_background: true,
            auto_paste: false,
            capture_images: true,
            gboard_enabled: false,
            gboard_url: String::new(),
            pairing_code: String::new(),
            pair_path: "/status".into(),
            poll_path: "/state".into(),
            send_path: "/clipboard".into(),
            image_send_path: "/clipboard-image".into(),
            pair_field: "code".into(),
            text_field: "text".into(),
            poll_interval_ms: 1500,
            auto_pull: true,
            auto_push: false,
        }
    }
}

fn ensure_private_dir(path: &Path) {
    let _ = fs::create_dir_all(path);
    let _ = fs::set_permissions(path, fs::Permissions::from_mode(0o700));
}

fn data_dir() -> PathBuf {
    let base = env::var("XDG_DATA_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|_| {
            PathBuf::from(env::var("HOME").unwrap_or_default()).join(".local/share")
        });
    base.join("linclip")
}

fn img_dir() -> PathBuf {
    data_dir().join("images")
}

fn config_dir() -> PathBuf {
    let base = env::var("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|_| PathBuf::from(env::var("HOME").unwrap_or_default()).join(".config"));
    base.join("linclip")
}

fn autostart_file() -> PathBuf {
    let base = env::var("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|_| PathBuf::from(env::var("HOME").unwrap_or_default()).join(".config"));
    base.join("autostart").join("linclip.desktop")
}

fn is_autostart_enabled() -> bool {
    autostart_file().exists()
}

fn set_autostart_enabled(enabled: bool) {
    let path = autostart_file();
    if enabled {
        if let Some(parent) = path.parent() {
            let _ = fs::create_dir_all(parent);
        }
        let desktop = "[Desktop Entry]\n\
Type=Application\n\
Name=Linclip\n\
Comment=Linclip clipboard manager (background)\n\
Exec=linclip --background\n\
Icon=linclip\n\
Terminal=false\n\
Categories=Utility;\n\
X-GNOME-Autostart-enabled=true\n";
        let _ = fs::write(path, desktop);
    } else {
        let _ = fs::remove_file(path);
    }
}

fn migrate_autostart_if_needed() {
    let path = autostart_file();
    if let Ok(raw) = fs::read_to_string(&path) {
        if raw.lines().any(|l| {
            let t = l.trim();
            t == "Exec=linclip" || t == "Exec=/usr/bin/linclip"
        }) {
            set_autostart_enabled(true);
        }
    }
}

fn sock_path() -> PathBuf {
    let (runtime, private_runtime) = match env::var_os("XDG_RUNTIME_DIR") {
        Some(path) => (PathBuf::from(path), false),
        None => {
            let base = env::var_os("XDG_CACHE_HOME")
                .map(PathBuf::from)
                .unwrap_or_else(|| {
                    PathBuf::from(env::var_os("HOME").unwrap_or_default()).join(".cache")
                });
            (base.join("linclip").join("run"), true)
        }
    };
    let _ = fs::create_dir_all(&runtime);
    if private_runtime {
        let _ = fs::set_permissions(&runtime, fs::Permissions::from_mode(0o700));
    }
    runtime.join("linclip.sock")
}

fn normalize_url(raw: &str) -> String {
    let t = raw.trim().trim_end_matches('/');
    if t.starts_with("http://") || t.starts_with("https://") {
        t.to_string()
    } else {
        format!("http://{t}")
    }
}

fn load_config() -> Config {
    let dir = config_dir();
    ensure_private_dir(&dir);
    let path = dir.join("config.json");
    match fs::read_to_string(&path) {
        Ok(raw) => match serde_json::from_str::<Config>(&raw) {
            Ok(mut cfg) => {
                let mut migrated = false;
                if !matches!(cfg.theme_mode.as_str(), "system" | "light" | "dark") {
                    cfg.theme_mode = "system".into();
                }
                if !matches!(cfg.window_position.as_str(), "center" | "cursor") {
                    cfg.window_position = "center".into();
                }
                if !cfg.pairing_code.is_empty()
                    && (cfg.pairing_code.len() != 4
                        || !cfg.pairing_code.chars().all(|c| c.is_ascii_digit()))
                {
                    cfg.pairing_code.clear();
                    migrated = true;
                }
                if cfg.pair_path == "/api/pair" {
                    cfg.pair_path = "/status".into();
                    migrated = true;
                }
                if cfg.poll_path == "/api/messages" {
                    cfg.poll_path = "/state".into();
                    migrated = true;
                }
                if cfg.send_path == "/api/send" {
                    cfg.send_path = "/clipboard".into();
                    migrated = true;
                }
                if cfg.image_send_path.trim().is_empty() {
                    cfg.image_send_path = "/clipboard-image".into();
                    migrated = true;
                }
                cfg.max_items = cfg.max_items.clamp(1, 5_000);
                cfg.poll_interval_ms = cfg.poll_interval_ms.clamp(400, 60_000);
                if migrated {
                    save_config(&cfg);
                }
                return cfg;
            }
            Err(err) => {
                let bad_path = dir.join("config.json.bad");
                let _ = fs::rename(&path, &bad_path);
                eprintln!(
                    "Linclip could not parse {}: {err}; backed it up to {} and using defaults.",
                    path.display(),
                    bad_path.display()
                );
                let cfg = Config::default();
                save_config(&cfg);
                return cfg;
            }
        },
        Err(err) if err.kind() != std::io::ErrorKind::NotFound => {
            eprintln!(
                "Linclip could not read {}: {err}; using defaults.",
                path.display()
            );
            return Config::default();
        }
        Err(_) => {}
    }
    let cfg = Config::default();
    save_config(&cfg);
    cfg
}

fn save_config(cfg: &Config) {
    let dir = config_dir();
    ensure_private_dir(&dir);
    if let Ok(json) = serde_json::to_string_pretty(cfg) {
        let path = dir.join("config.json");
        let tmp = dir.join("config.json.tmp");
        if fs::write(&tmp, json).is_ok() {
            let _ = fs::set_permissions(&tmp, fs::Permissions::from_mode(0o600));
            let _ = fs::rename(tmp, path);
        }
    }
}

fn sha256_bytes(b: &[u8]) -> String {
    let mut h = Sha256::new();
    h.update(b);
    format!("{:x}", h.finalize())
}

fn sha256_hex(s: &str) -> String {
    sha256_bytes(s.as_bytes())
}

fn now_secs() -> f64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs_f64())
        .unwrap_or(0.0)
}

fn now_millis() -> u128 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0)
}

fn make_client_id() -> String {
    let user = env::var("USER").unwrap_or_default();
    let host = fs::read_to_string("/etc/hostname").unwrap_or_default();
    let h = sha256_hex(&format!("linclip:{}:{}", user.trim(), host.trim()));
    format!("linclip-{}", &h[..10])
}

fn append_query_params(base: &str, params: &[(&str, &str)]) -> String {
    let mut out = base.to_string();
    let mut has_q = out.contains('?');
    for (k, v) in params {
        if v.is_empty() {
            continue;
        }
        out.push(if has_q { '&' } else { '?' });
        has_q = true;
        out.push_str(k);
        out.push('=');
        out.push_str(v);
    }
    out
}

fn decode_base64(input: &str) -> Option<Vec<u8>> {
    let clean: Vec<u8> = input.bytes().filter(|b| !b.is_ascii_whitespace()).collect();
    if clean.len() % 4 != 0 {
        return None;
    }
    let estimated = clean.len() * 3 / 4;
    if estimated > MAX_IMAGE_BYTES {
        return None;
    }
    let mut out = Vec::with_capacity(estimated);
    let val = |c: u8| -> Option<u8> {
        match c {
            b'A'..=b'Z' => Some(c - b'A'),
            b'a'..=b'z' => Some(c - b'a' + 26),
            b'0'..=b'9' => Some(c - b'0' + 52),
            b'+' => Some(62),
            b'/' => Some(63),
            _ => None,
        }
    };
    for chunk in clean.chunks(4) {
        let a = val(chunk[0])?;
        let b = val(chunk[1])?;
        out.push((a << 2) | (b >> 4));
        if chunk[2] != b'=' {
            let c = val(chunk[2])?;
            out.push((b << 4) | (c >> 2));
            if chunk[3] != b'=' {
                let d = val(chunk[3])?;
                out.push((c << 6) | d);
            }
        }
    }
    Some(out)
}

fn parse_allowed_image_data_url(latest: &str) -> Option<(&'static str, Vec<u8>)> {
    let (header, b64) = latest.split_once(";base64,")?;
    let mime = match header.to_ascii_lowercase().as_str() {
        "data:image/png" => "image/png",
        "data:image/jpeg" | "data:image/jpg" => "image/jpeg",
        "data:image/gif" => "image/gif",
        "data:image/webp" => "image/webp",
        _ => return None,
    };
    let bytes = decode_base64(b64)?;
    Some((mime, bytes))
}

fn detect_allowed_image_mime(bytes: &[u8]) -> Option<&'static str> {
    if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        Some("image/png")
    } else if bytes.starts_with(&[0xff, 0xd8, 0xff]) {
        Some("image/jpeg")
    } else if bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a") {
        Some("image/gif")
    } else if bytes.len() >= 12 && &bytes[0..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
        Some("image/webp")
    } else {
        None
    }
}

fn parse_hex_color(raw: &str) -> Option<(f64, f64, f64, f64)> {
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

fn draw_rounded_rect(cr: &gtk::cairo::Context, x: f64, y: f64, w: f64, h: f64, r: f64) {
    cr.new_sub_path();
    cr.arc(x + w - r, y + r, r, -PI / 2.0, 0.0);
    cr.arc(x + w - r, y + h - r, r, 0.0, PI / 2.0);
    cr.arc(x + r, y + h - r, r, PI / 2.0, PI);
    cr.arc(x + r, y + r, r, PI, 3.0 * PI / 2.0);
    cr.close_path();
}

fn resize_edge_at(x: f64, y: f64, w: i32, h: i32) -> Option<(gdk::WindowEdge, &'static str)> {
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

fn position_window(win: &gtk::Window, mode: &str) {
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

fn escape_sql_like(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for ch in input.chars() {
        match ch {
            '\\' | '%' | '_' => {
                out.push('\\');
                out.push(ch);
            }
            _ => out.push(ch),
        }
    }
    out
}

#[derive(Default)]
struct LastDigests {
    text: String,
    image: String,
}

#[derive(Clone)]
struct ClipRow {
    id: i64,
    kind: String,
    content: String,
    image_path: Option<String>,
    sha256: String,
    pinned: bool,
    source: String,
}

struct Store {
    conn: Mutex<Connection>,
}

impl Store {
    fn open() -> rusqlite::Result<Self> {
        let dir = data_dir();
        ensure_private_dir(&dir);
        let idir = img_dir();
        ensure_private_dir(&idir);
        let db_path = dir.join("history.db");
        let conn = Connection::open(&db_path)?;
        let _ = fs::set_permissions(&db_path, fs::Permissions::from_mode(0o600));
        conn.busy_timeout(Duration::from_secs(5))?;
        conn.execute_batch(
            "CREATE TABLE IF NOT EXISTS clips (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                kind TEXT NOT NULL DEFAULT 'text',
                content TEXT NOT NULL,
                image_path TEXT,
                sha256 TEXT UNIQUE NOT NULL,
                pinned INTEGER NOT NULL DEFAULT 0,
                source TEXT NOT NULL DEFAULT 'local',
                last_used REAL NOT NULL
            );",
        )?;
        conn.execute_batch("PRAGMA journal_mode = WAL; PRAGMA synchronous = NORMAL;")?;
        let _ = conn.execute(
            "ALTER TABLE clips ADD COLUMN kind TEXT NOT NULL DEFAULT 'text'",
            [],
        );
        let _ = conn.execute("ALTER TABLE clips ADD COLUMN image_path TEXT", []);
        Ok(Self {
            conn: Mutex::new(conn),
        })
    }

    fn upsert_text(&self, text: &str, source: &str, max_items: usize) -> bool {
        if text.trim().is_empty() || text.len() > MAX_TEXT_BYTES {
            return false;
        }
        let digest = sha256_hex(&format!("text:{text}"));
        let ts = now_secs();
        let conn = lock(&self.conn);
        let updated = conn
            .execute(
                "UPDATE clips SET last_used = ?1, source = CASE WHEN ?2 = 'phone' THEN 'phone' ELSE source END WHERE sha256 = ?3",
                params![ts, source, digest],
            )
            .unwrap_or(0);
        if updated == 0 {
            let _ = conn.execute(
                "INSERT INTO clips (kind, content, image_path, sha256, pinned, source, last_used) VALUES ('text', ?1, NULL, ?2, 0, ?3, ?4)",
                params![text, digest, source, ts],
            );
            Self::prune_locked(&conn, max_items);
            return true;
        }
        false
    }

    fn upsert_image(
        &self,
        png_bytes: &[u8],
        source: &str,
        max_items: usize,
    ) -> Option<(String, String, bool)> {
        if png_bytes.is_empty() || png_bytes.len() > MAX_IMAGE_BYTES {
            return None;
        }
        let mut prefixed = Vec::with_capacity(4 + png_bytes.len());
        prefixed.extend_from_slice(b"img:");
        prefixed.extend_from_slice(png_bytes);
        let digest = sha256_bytes(&prefixed);
        let ts = now_secs();
        let path = img_dir().join(format!("{}.png", &digest[..16]));
        let path_str = path.to_string_lossy().to_string();

        let conn = lock(&self.conn);
        let updated = conn
            .execute(
                "UPDATE clips SET last_used = ?1, source = CASE WHEN ?2 = 'phone' THEN 'phone' ELSE source END WHERE sha256 = ?3",
                params![ts, source, digest],
            )
            .unwrap_or(0);
        if updated > 0 && path.exists() {
            return Some((digest, path_str, false));
        }
        if fs::write(&path, png_bytes).is_ok() {
            let _ = fs::set_permissions(&path, fs::Permissions::from_mode(0o600));
            let _ = conn.execute(
                "INSERT OR IGNORE INTO clips (kind, content, image_path, sha256, pinned, source, last_used) VALUES ('image', '[Image]', ?1, ?2, 0, ?3, ?4)",
                params![path_str, digest, source, ts],
            );
            Self::prune_locked(&conn, max_items);
            return Some((digest, path_str, true));
        }
        None
    }

    fn prune_locked(conn: &Connection, max_items: usize) {
        if let Ok(mut stmt) = conn.prepare(
            "SELECT id, image_path FROM clips WHERE pinned = 0 ORDER BY last_used DESC LIMIT -1 OFFSET ?1",
        ) {
            let old: Vec<(i64, Option<String>)> = stmt
                .query_map(params![max_items as i64], |r| Ok((r.get(0)?, r.get(1)?)))
                .map(|rows| rows.filter_map(Result::ok).collect())
                .unwrap_or_default();
            for (cid, img_p) in old {
                if let Some(p) = img_p {
                    let _ = fs::remove_file(p);
                }
                let _ = conn.execute("DELETE FROM clips WHERE id = ?1", params![cid]);
            }
        }
    }

    fn list(&self, query: &str, filter: &str) -> Vec<ClipRow> {
        let conn = lock(&self.conn);
        let mut sql = String::from(
            "SELECT id, kind, content, image_path, sha256, pinned, source FROM clips WHERE 1=1",
        );
        if filter == "pinned" {
            sql.push_str(" AND pinned = 1");
        } else if filter == "phone" {
            sql.push_str(" AND source = 'phone'");
        } else if filter == "images" {
            sql.push_str(" AND kind = 'image'");
        }
        let q = query.trim().to_lowercase();
        if !q.is_empty() {
            sql.push_str(r" AND LOWER(content) LIKE ?1 ESCAPE '\'");
        }
        sql.push_str(" ORDER BY pinned DESC, last_used DESC LIMIT 120");

        let Ok(mut stmt) = conn.prepare(&sql) else {
            return Vec::new();
        };
        let map_row = |r: &rusqlite::Row| {
            Ok(ClipRow {
                id: r.get(0)?,
                kind: r.get(1)?,
                content: r.get(2)?,
                image_path: r.get(3)?,
                sha256: r.get(4)?,
                pinned: r.get::<_, i64>(5)? != 0,
                source: r.get(6)?,
            })
        };

        if q.is_empty() {
            stmt.query_map([], map_row)
                .map(|rows| rows.filter_map(Result::ok).collect())
                .unwrap_or_default()
        } else {
            let pat = format!("%{}%", escape_sql_like(&q));
            stmt.query_map(params![pat], map_row)
                .map(|rows| rows.filter_map(Result::ok).collect())
                .unwrap_or_default()
        }
    }

    fn get_by_id(&self, id: i64) -> Option<ClipRow> {
        let conn = lock(&self.conn);
        conn.query_row(
            "SELECT id, kind, content, image_path, sha256, pinned, source FROM clips WHERE id = ?1",
            params![id],
            |r| {
                Ok(ClipRow {
                    id: r.get(0)?,
                    kind: r.get(1)?,
                    content: r.get(2)?,
                    image_path: r.get(3)?,
                    sha256: r.get(4)?,
                    pinned: r.get::<_, i64>(5)? != 0,
                    source: r.get(6)?,
                })
            },
        )
        .ok()
    }

    fn touch(&self, id: i64) {
        let conn = lock(&self.conn);
        let _ = conn.execute(
            "UPDATE clips SET last_used = ?1 WHERE id = ?2",
            params![now_secs(), id],
        );
    }

    fn toggle_pin(&self, id: i64) {
        let conn = lock(&self.conn);
        let _ = conn.execute(
            "UPDATE clips SET pinned = 1 - pinned WHERE id = ?1",
            params![id],
        );
    }

    fn delete(&self, id: i64) -> Option<String> {
        let conn = lock(&self.conn);
        let removed_path = conn
            .query_row(
                "SELECT image_path FROM clips WHERE id = ?1",
                params![id],
                |r| r.get::<_, Option<String>>(0),
            )
            .ok()
            .flatten();
        if let Some(ref p) = removed_path {
            let _ = fs::remove_file(p);
        }
        let _ = conn.execute("DELETE FROM clips WHERE id = ?1", params![id]);
        removed_path
    }

    fn clear_unpinned(&self) {
        let conn = lock(&self.conn);
        if let Ok(mut stmt) = conn.prepare("SELECT image_path FROM clips WHERE pinned = 0") {
            let paths: Vec<String> = stmt
                .query_map([], |r| r.get::<_, Option<String>>(0))
                .map(|rows| rows.filter_map(Result::ok).flatten().collect())
                .unwrap_or_default();
            for p in paths {
                let _ = fs::remove_file(p);
            }
        }
        let _ = conn.execute("DELETE FROM clips WHERE pinned = 0", []);
    }
}

fn build_http_agent() -> ureq::Agent {
    ureq::AgentBuilder::new()
        .timeout(Duration::from_secs(8))
        .build()
}

fn join_url(base: &str, path: &str) -> String {
    if path.starts_with("http://") || path.starts_with("https://") {
        return path.to_string();
    }
    let b = normalize_url(base);
    let p = if path.starts_with('/') {
        path.to_string()
    } else {
        format!("/{path}")
    };
    format!("{b}{p}")
}

fn collect_route_strings(text: &str, found: &mut Vec<String>) {
    for quote in ['"', '\'', '`'] {
        for part in text.split(quote) {
            if (part.starts_with("/api/")
                || part.starts_with("api/")
                || part.contains("/status")
                || part.contains("/state")
                || part.contains("/pair")
                || part.contains("/clipboard")
                || part.contains("/events")
                || part.contains("/clear"))
                && part.len() > 1
                && part.len() < 100
                && !part.contains(char::is_whitespace)
                && !found.contains(&part.to_string())
            {
                found.push(part.to_string());
            }
        }
    }
}

fn probe_gboard_routes(raw_url: &str) {
    let base_url = normalize_url(raw_url);
    let agent = build_http_agent();
    println!("Inspecting the phone Web Clipboard portal at {base_url} ...");
    match agent.get(&base_url).call() {
        Ok(resp) => {
            println!("Portal responded with HTTP {}.", resp.status());
            if let Ok(html) = resp.into_string() {
                let mut found: Vec<String> = Vec::new();
                collect_route_strings(&html, &mut found);

                let mut scripts: Vec<String> = Vec::new();
                for chunk in html.split("src=") {
                    if let Some(q) = chunk.chars().next() {
                        if q == '"' || q == '\'' {
                            if let Some(src) = chunk[1..].split(q).next() {
                                if src.ends_with(".js") || src.contains(".js?") {
                                    scripts.push(src.to_string());
                                }
                            }
                        }
                    }
                }
                for s in scripts.into_iter().take(4) {
                    let js_url = join_url(&base_url, &s);
                    if let Ok(r) = agent.get(&js_url).call() {
                        if let Ok(js) = r.into_string() {
                            collect_route_strings(&js, &mut found);
                        }
                    }
                }

                if found.is_empty() {
                    println!(
                        "No API paths found in portal HTML ({} bytes).",
                        html.len()
                    );
                } else {
                    println!("Discovered route strings in portal:");
                    for r in found {
                        println!("  {r}");
                    }
                }
            }
        }
        Err(e) => {
            eprintln!("Connection failed: {e}");
            std::process::exit(1);
        }
    }
}

enum SyncCmd {
    Pair { url: String, code: String },
    PushText(String),
    PushImage(String),
}

enum UiEvent {
    PhoneClip(String),
    PhoneImage { mime: &'static str, bytes: Vec<u8> },
    Status(String),
    CopyClip(i64),
    ToggleWindow,
    ShowWindow,
    ShowSettings,
    SetPaused(bool),
    Quit,
    Refresh,
}

thread_local! {
    static UI_DRAINER: RefCell<Option<Box<dyn FnMut()>>> = RefCell::new(None);
}

#[derive(Clone)]
struct UiBus {
    queue: Arc<Mutex<VecDeque<UiEvent>>>,
    scheduled: Arc<AtomicBool>,
}

impl UiBus {
    fn new() -> Self {
        Self {
            queue: Arc::new(Mutex::new(VecDeque::new())),
            scheduled: Arc::new(AtomicBool::new(false)),
        }
    }

    fn kick(&self) {
        if !lock(&self.queue).is_empty() && !self.scheduled.swap(true, Ordering::AcqRel) {
            let scheduled = self.scheduled.clone();
            glib::idle_add(move || {
                scheduled.store(false, Ordering::Release);
                UI_DRAINER.with(|cell| {
                    if let Ok(mut slot) = cell.try_borrow_mut() {
                        if let Some(cb) = slot.as_mut() {
                            cb();
                        }
                    }
                });
                glib::ControlFlow::Break
            });
        }
    }

    fn send(&self, ev: UiEvent) {
        lock(&self.queue).push_back(ev);
        self.kick();
    }

    fn pop_all(&self) -> Vec<UiEvent> {
        lock(&self.queue).drain(..).collect()
    }
}

struct LinclipTray {
    ui_bus: UiBus,
    paused: Arc<AtomicBool>,
    tray_icons: Vec<ksni::Icon>,
}

impl ksni::Tray for LinclipTray {
    fn id(&self) -> String {
        "linclip".into()
    }

    fn title(&self) -> String {
        "Linclip".into()
    }

    fn icon_name(&self) -> String {
        "linclip".into()
    }

    fn icon_pixmap(&self) -> Vec<ksni::Icon> {
        self.tray_icons.clone()
    }

    fn tool_tip(&self) -> ksni::ToolTip {
        ksni::ToolTip {
            title: "Linclip".into(),
            description: if self.paused.load(Ordering::Relaxed) {
                "Clipboard capture paused".into()
            } else {
                "Click to open clipboard history".into()
            },
            ..Default::default()
        }
    }

    fn activate(&mut self, _x: i32, _y: i32) {
        self.ui_bus.send(UiEvent::ToggleWindow);
    }

    fn menu(&self) -> Vec<MenuItem<Self>> {
        let is_paused = self.paused.load(Ordering::Relaxed);
        vec![
            StandardItem {
                label: "Open Linclip".into(),
                icon_name: "linclip".into(),
                activate: Box::new(|tray: &mut Self| {
                    tray.ui_bus.send(UiEvent::ShowWindow);
                }),
                ..Default::default()
            }
            .into(),
            StandardItem {
                label: "Settings".into(),
                icon_name: "preferences-system".into(),
                activate: Box::new(|tray: &mut Self| {
                    tray.ui_bus.send(UiEvent::ShowSettings);
                }),
                ..Default::default()
            }
            .into(),
            MenuItem::Separator,
            CheckmarkItem {
                label: "Pause capture".into(),
                checked: is_paused,
                activate: Box::new(|tray: &mut Self| {
                    let next = !tray.paused.load(Ordering::Relaxed);
                    tray.ui_bus.send(UiEvent::SetPaused(next));
                }),
                ..Default::default()
            }
            .into(),
            MenuItem::Separator,
            StandardItem {
                label: "Quit Linclip".into(),
                icon_name: "application-exit".into(),
                activate: Box::new(|tray: &mut Self| {
                    tray.ui_bus.send(UiEvent::Quit);
                }),
                ..Default::default()
            }
            .into(),
        ]
    }
}

fn spawn_sync_worker(
    cfg_state: Arc<Mutex<Config>>,
    cmd_rx: mpsc::Receiver<SyncCmd>,
    ui_bus: UiBus,
) {
    thread::spawn(move || {
        let agent = build_http_agent();
        let client_id = make_client_id();
        let mut recent_pushed: HashMap<String, f64> = HashMap::new();
        let mut recent_pushed_imgs: HashMap<String, f64> = HashMap::new();
        let mut last_seen_phone = String::new();
        let mut last_seen_img = String::new();

        let init_cfg = lock(&cfg_state).clone();
        let mut pairing_code = init_cfg.pairing_code.clone();
        let mut auto_pair_url = init_cfg.gboard_url.clone();
        let mut auto_pair_pending = init_cfg.gboard_enabled
            && !auto_pair_url.trim().is_empty()
            && pairing_code.len() == 4;
        let mut auto_pair_notified = false;
        let mut connected = false;
        let mut needs_baseline = false;
        let mut poll_failures: u32 = 0;
        let mut msg_seq: u64 = 0;
        let mut next_poll = Instant::now();
        let mut next_auto_pair = Instant::now();

        let try_pair = |url: &str,
                        code: &str,
                        is_auto: bool,
                        cfg_state: &Arc<Mutex<Config>>,
                        agent: &ureq::Agent,
                        client_id: &str,
                        pairing_code: &mut String,
                        auto_pair_url: &mut String,
                        auto_pair_pending: &mut bool,
                        auto_pair_notified: &mut bool,
                        connected: &mut bool,
                        needs_baseline: &mut bool,
                        poll_failures: &mut u32,
                        next_poll: &mut Instant,
                        next_auto_pair: &mut Instant,
                        ui_bus: &UiBus| {
            *connected = false;
            *poll_failures = 0;
            let cfg = lock(cfg_state).clone();
            let pair_url = append_query_params(
                &join_url(url, &cfg.pair_path),
                &[(cfg.pair_field.as_str(), code), ("clientId", client_id)],
            );
            match agent.get(&pair_url).call() {
                Ok(resp) => {
                    if let Ok(v) = resp.into_json::<serde_json::Value>() {
                        let ok = v.get("ok").and_then(|x| x.as_bool()).unwrap_or(true);
                        let req = v
                            .get("pairingRequired")
                            .and_then(|x| x.as_bool())
                            .unwrap_or(false);
                        let ver = v
                            .get("pairingVerified")
                            .and_then(|x| x.as_bool())
                            .unwrap_or(true);
                        if !ok || (req && !ver) {
                            *auto_pair_pending = false;
                            pairing_code.clear();
                            {
                                let mut c = lock(cfg_state);
                                c.pairing_code.clear();
                                save_config(&c);
                            }
                            ui_bus.send(UiEvent::Status(
                                if is_auto {
                                    "Code changed — re-pair"
                                } else {
                                    "Wrong pairing code"
                                }
                                .into(),
                            ));
                            return;
                        }
                    }
                    *connected = true;
                    *auto_pair_pending = false;
                    *auto_pair_notified = false;
                    *pairing_code = code.to_string();
                    *auto_pair_url = url.to_string();
                    *needs_baseline = true;
                    *next_poll = Instant::now();
                    {
                        let mut c = lock(cfg_state);
                        c.gboard_enabled = true;
                        c.gboard_url = url.to_string();
                        c.pairing_code = code.to_string();
                        save_config(&c);
                    }
                    ui_bus.send(UiEvent::Status("Paired".into()));
                }
                Err(ureq::Error::Status(401 | 403, _)) => {
                    *auto_pair_pending = false;
                    pairing_code.clear();
                    {
                        let mut c = lock(cfg_state);
                        c.pairing_code.clear();
                        save_config(&c);
                    }
                    ui_bus.send(UiEvent::Status(
                        if is_auto {
                            "Code changed — re-pair"
                        } else {
                            "Wrong pairing code"
                        }
                        .into(),
                    ));
                }
                Err(ureq::Error::Status(404, _)) => {
                    *auto_pair_pending = false;
                    eprintln!("Linclip pair 404 at {pair_url}");
                    ui_bus.send(UiEvent::Status("404 route error (run --probe)".into()));
                }
                Err(e) => {
                    if is_auto {
                        *auto_pair_pending = true;
                        *next_auto_pair = Instant::now() + Duration::from_secs(6);
                        if !*auto_pair_notified {
                            *auto_pair_notified = true;
                            ui_bus.send(UiEvent::Status("Waiting for phone...".into()));
                        }
                    } else {
                        *auto_pair_pending = false;
                        ui_bus.send(UiEvent::Status(format!("Pair Err: {e}")));
                    }
                }
            }
        };

        let handle_cmd = |cmd: SyncCmd,
                          cfg_state: &Arc<Mutex<Config>>,
                          agent: &ureq::Agent,
                          client_id: &str,
                          recent_pushed: &mut HashMap<String, f64>,
                          recent_pushed_imgs: &mut HashMap<String, f64>,
                          pairing_code: &mut String,
                          auto_pair_url: &mut String,
                          auto_pair_pending: &mut bool,
                          auto_pair_notified: &mut bool,
                          connected: &mut bool,
                          needs_baseline: &mut bool,
                          poll_failures: &mut u32,
                          msg_seq: &mut u64,
                          next_poll: &mut Instant,
                          next_auto_pair: &mut Instant,
                          ui_bus: &UiBus| {
            match cmd {
                SyncCmd::Pair { url, code } => {
                    *auto_pair_notified = false;
                    try_pair(
                        &url,
                        &code,
                        false,
                        cfg_state,
                        agent,
                        client_id,
                        pairing_code,
                        auto_pair_url,
                        auto_pair_pending,
                        auto_pair_notified,
                        connected,
                        needs_baseline,
                        poll_failures,
                        next_poll,
                        next_auto_pair,
                        ui_bus,
                    );
                }
                SyncCmd::PushText(text) => {
                    if text.trim().is_empty() || text.len() > MAX_TEXT_BYTES {
                        return;
                    }
                    if !*connected {
                        ui_bus.send(UiEvent::Status("Pair phone clipboard first".into()));
                        return;
                    }
                    let cfg = lock(cfg_state).clone();
                    recent_pushed.insert(sha256_hex(text.trim()), now_secs());
                    *msg_seq = msg_seq.wrapping_add(1);
                    let msg_id = format!("linclip-{}-{}", now_millis(), *msg_seq);
                    let send_url = append_query_params(
                        &join_url(&cfg.gboard_url, &cfg.send_path),
                        &[(cfg.pair_field.as_str(), pairing_code), ("clientId", client_id)],
                    );
                    let body = serde_json::json!({
                        cfg.text_field.clone(): text,
                        "clientId": client_id,
                        "messageId": msg_id,
                    });
                    match agent.post(&send_url).send_json(body) {
                        Ok(_) => {
                            ui_bus.send(UiEvent::Status("Sent to phone".into()));
                        }
                        Err(ureq::Error::Status(401 | 403, _)) => {
                            *connected = false;
                            *auto_pair_pending = false;
                            pairing_code.clear();
                            {
                                let mut c = lock(cfg_state);
                                c.pairing_code.clear();
                                save_config(&c);
                            }
                            ui_bus.send(UiEvent::Status("Code changed — re-pair".into()));
                        }
                        Err(e) => {
                            ui_bus.send(UiEvent::Status(format!("Push Err: {e}")));
                        }
                    }
                }
                SyncCmd::PushImage(path) => {
                    if !*connected {
                        ui_bus.send(UiEvent::Status("Pair phone clipboard first".into()));
                        return;
                    }
                    let Ok(bytes) = fs::read(&path) else {
                        ui_bus.send(UiEvent::Status("Push Err: image missing".into()));
                        return;
                    };
                    if bytes.is_empty() || bytes.len() > MAX_IMAGE_BYTES {
                        ui_bus.send(UiEvent::Status("Push Err: image too large".into()));
                        return;
                    }
                    let cfg = lock(cfg_state).clone();
                    recent_pushed_imgs.insert(sha256_bytes(&bytes), now_secs());
                    *msg_seq = msg_seq.wrapping_add(1);
                    let msg_id = format!("linclip-{}-{}", now_millis(), *msg_seq);
                    let send_url = append_query_params(
                        &join_url(&cfg.gboard_url, &cfg.image_send_path),
                        &[
                            (cfg.pair_field.as_str(), pairing_code),
                            ("clientId", client_id),
                            ("messageId", &msg_id),
                            ("fileName", "clipboard.png"),
                        ],
                    );
                    match agent
                        .post(&send_url)
                        .set("Content-Type", "image/png")
                        .send_bytes(&bytes)
                    {
                        Ok(_) => {
                            ui_bus.send(UiEvent::Status("Sent image to phone".into()));
                        }
                        Err(ureq::Error::Status(401 | 403, _)) => {
                            *connected = false;
                            *auto_pair_pending = false;
                            pairing_code.clear();
                            {
                                let mut c = lock(cfg_state);
                                c.pairing_code.clear();
                                save_config(&c);
                            }
                            ui_bus.send(UiEvent::Status("Code changed — re-pair".into()));
                        }
                        Err(e) => {
                            ui_bus.send(UiEvent::Status(format!("Push Err: {e}")));
                        }
                    }
                }
            }
        };

        loop {
            if auto_pair_pending && !connected && Instant::now() >= next_auto_pair {
                let u = auto_pair_url.clone();
                let c = pairing_code.clone();
                if !u.trim().is_empty() && c.len() == 4 {
                    try_pair(
                        &u,
                        &c,
                        true,
                        &cfg_state,
                        &agent,
                        &client_id,
                        &mut pairing_code,
                        &mut auto_pair_url,
                        &mut auto_pair_pending,
                        &mut auto_pair_notified,
                        &mut connected,
                        &mut needs_baseline,
                        &mut poll_failures,
                        &mut next_poll,
                        &mut next_auto_pair,
                        &ui_bus,
                    );
                } else {
                    auto_pair_pending = false;
                }
            }

            let cfg = lock(&cfg_state).clone();
            let timeout = if cfg.gboard_enabled && connected {
                next_poll.saturating_duration_since(Instant::now())
            } else if auto_pair_pending {
                next_auto_pair.saturating_duration_since(Instant::now())
            } else {
                Duration::from_secs(2)
            };

            match cmd_rx.recv_timeout(timeout) {
                Ok(cmd) => {
                    handle_cmd(
                        cmd,
                        &cfg_state,
                        &agent,
                        &client_id,
                        &mut recent_pushed,
                        &mut recent_pushed_imgs,
                        &mut pairing_code,
                        &mut auto_pair_url,
                        &mut auto_pair_pending,
                        &mut auto_pair_notified,
                        &mut connected,
                        &mut needs_baseline,
                        &mut poll_failures,
                        &mut msg_seq,
                        &mut next_poll,
                        &mut next_auto_pair,
                        &ui_bus,
                    );
                    while let Ok(more) = cmd_rx.try_recv() {
                        handle_cmd(
                            more,
                            &cfg_state,
                            &agent,
                            &client_id,
                            &mut recent_pushed,
                            &mut recent_pushed_imgs,
                            &mut pairing_code,
                            &mut auto_pair_url,
                            &mut auto_pair_pending,
                            &mut auto_pair_notified,
                            &mut connected,
                            &mut needs_baseline,
                            &mut poll_failures,
                            &mut msg_seq,
                            &mut next_poll,
                            &mut next_auto_pair,
                            &ui_bus,
                        );
                    }
                }
                Err(mpsc::RecvTimeoutError::Timeout) => {}
                Err(mpsc::RecvTimeoutError::Disconnected) => break,
            }

            let now = now_secs();
            recent_pushed.retain(|_, ts| now - *ts < 120.0);
            recent_pushed_imgs.retain(|_, ts| now - *ts < 120.0);

            let cfg = lock(&cfg_state).clone();
            if cfg.gboard_enabled && connected && Instant::now() >= next_poll {
                let base_ms = cfg.poll_interval_ms.max(400);
                let delay_ms = if poll_failures >= 2 {
                    base_ms.max(5_000)
                } else {
                    base_ms
                };
                next_poll = Instant::now() + Duration::from_millis(delay_ms);
                let poll_url = append_query_params(
                    &join_url(&cfg.gboard_url, &cfg.poll_path),
                    &[(cfg.pair_field.as_str(), &pairing_code), ("clientId", &client_id)],
                );
                match agent.get(&poll_url).call() {
                    Ok(resp) => {
                        if poll_failures >= 2 {
                            ui_bus.send(UiEvent::Status("Paired".into()));
                        }
                        poll_failures = 0;
                        if let Ok(val) = resp.into_json::<serde_json::Value>() {
                            let sender_id = val
                                .get("clientId")
                                .and_then(|v| v.as_str())
                                .unwrap_or("");
                            let kind = val.get("kind").and_then(|v| v.as_str()).unwrap_or("");
                            let image_url = val
                                .get("imageUrl")
                                .and_then(|v| v.as_str())
                                .unwrap_or("");
                            let image_id = val
                                .get("imageId")
                                .and_then(|v| v.as_str())
                                .unwrap_or("");
                            let is_image = !image_url.is_empty()
                                && (kind == "image" || !image_id.is_empty());

                            if is_image {
                                let img_key = if !image_id.is_empty() {
                                    image_id.to_string()
                                } else {
                                    image_url.to_string()
                                };
                                if needs_baseline {
                                    last_seen_img = img_key;
                                    needs_baseline = false;
                                } else if img_key != last_seen_img {
                                    last_seen_img = img_key;
                                    if sender_id != client_id {
                                        if image_url.starts_with("data:image/") {
                                            if let Some((mime, bytes)) =
                                                parse_allowed_image_data_url(image_url)
                                            {
                                                let img_h = sha256_bytes(&bytes);
                                                let is_echo = recent_pushed_imgs
                                                    .get(&img_h)
                                                    .map(|ts| now_secs() - ts < 120.0)
                                                    .unwrap_or(false);
                                                if !is_echo {
                                                    ui_bus.send(UiEvent::PhoneImage {
                                                        mime,
                                                        bytes,
                                                    });
                                                }
                                            }
                                        } else {
                                            let full_img_url = append_query_params(
                                                &join_url(&cfg.gboard_url, image_url),
                                                &[
                                                    (cfg.pair_field.as_str(), &pairing_code),
                                                    ("clientId", &client_id),
                                                ],
                                            );
                                            if let Ok(img_resp) = agent.get(&full_img_url).call() {
                                                let mut bytes = Vec::new();
                                                let limit = (MAX_IMAGE_BYTES + 1) as u64;
                                                if img_resp
                                                    .into_reader()
                                                    .take(limit)
                                                    .read_to_end(&mut bytes)
                                                    .is_ok()
                                                    && !bytes.is_empty()
                                                    && bytes.len() <= MAX_IMAGE_BYTES
                                                {
                                                    if let Some(mime) =
                                                        detect_allowed_image_mime(&bytes)
                                                    {
                                                        let img_h = sha256_bytes(&bytes);
                                                        let is_echo = recent_pushed_imgs
                                                            .get(&img_h)
                                                            .map(|ts| now_secs() - ts < 120.0)
                                                            .unwrap_or(false);
                                                        if !is_echo {
                                                            ui_bus.send(UiEvent::PhoneImage {
                                                                mime,
                                                                bytes,
                                                            });
                                                        }
                                                    }
                                                }
                                            }
                                        }
                                    }
                                }
                            } else if let Some(text) =
                                val.get(cfg.text_field.as_str()).and_then(|v| v.as_str())
                            {
                                if !text.trim().is_empty() && text.len() <= MAX_TEXT_BYTES {
                                    if needs_baseline {
                                        last_seen_phone = text.to_string();
                                        needs_baseline = false;
                                    } else if text != last_seen_phone {
                                        last_seen_phone = text.to_string();
                                        let digest = sha256_hex(text.trim());
                                        let is_echo = sender_id == client_id
                                            || recent_pushed
                                                .get(&digest)
                                                .map(|ts| now_secs() - ts < 120.0)
                                                .unwrap_or(false);
                                        if !is_echo {
                                            ui_bus.send(UiEvent::PhoneClip(text.to_string()));
                                        }
                                    }
                                } else {
                                    needs_baseline = false;
                                }
                            } else {
                                needs_baseline = false;
                            }
                        }
                    }
                    Err(ureq::Error::Status(401 | 403, _)) => {
                        connected = false;
                        auto_pair_pending = false;
                        pairing_code.clear();
                        {
                            let mut c = lock(&cfg_state);
                            c.pairing_code.clear();
                            save_config(&c);
                        }
                        ui_bus.send(UiEvent::Status("Code changed — re-pair".into()));
                    }
                    Err(_) => {
                        poll_failures = poll_failures.saturating_add(1);
                        if poll_failures == 2 {
                            ui_bus.send(UiEvent::Status("Offline (Err)".into()));
                        }
                    }
                }
            }
        }
    });
}

fn send_ipc(cmd: &str) -> bool {
    let sp = sock_path();
    if let Ok(mut stream) = UnixStream::connect(sp) {
        let _ = stream.write_all(cmd.as_bytes());
        return true;
    }
    false
}

fn start_ipc_server(ui_bus: UiBus) -> bool {
    let sp = sock_path();
    if let Ok(meta) = fs::symlink_metadata(&sp) {
        if meta.file_type().is_socket() {
            if send_ipc("PING") {
                return false;
            }
            let _ = fs::remove_file(&sp);
        }
    }
    match UnixListener::bind(&sp) {
        Ok(listener) => {
            let _ = fs::set_permissions(&sp, fs::Permissions::from_mode(0o600));
            thread::spawn(move || {
                for stream in listener.incoming().flatten() {
                    let mut s = stream;
                    let _ = s.set_read_timeout(Some(Duration::from_millis(200)));
                    let mut buf = [0u8; 32];
                    if let Ok(n) = s.read(&mut buf) {
                        let msg = String::from_utf8_lossy(&buf[..n]);
                        if msg.trim() == "TOGGLE" {
                            ui_bus.send(UiEvent::ToggleWindow);
                        }
                    }
                }
            });
            true
        }
        Err(_) => {
            thread::sleep(Duration::from_millis(40));
            false
        }
    }
}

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

fn copy_item_to_clipboard(
    item: &ClipRow,
    store: &Store,
    last_digests: &Mutex<LastDigests>,
    clipboard: &gtk::Clipboard,
) -> bool {
    store.touch(item.id);
    if item.kind == "image" {
        if let Some(ref p) = item.image_path {
            if let Ok(pb) = Pixbuf::from_file(p) {
                lock(last_digests).image = item.sha256.clone();
                clipboard.set_image(&pb);
                clipboard.store();
                return true;
            }
        }
        false
    } else {
        lock(last_digests).text = item.sha256.clone();
        clipboard.set_text(&item.content);
        clipboard.store();
        true
    }
}

fn capture_current_clipboard(
    clipboard: &gtk::Clipboard,
    store: &Store,
    cfg: &Config,
    last_digests: &Mutex<LastDigests>,
) -> (Option<String>, bool) {
    let secret_hint = gdk::Atom::intern("x-kde-passwordManagerHint");
    if clipboard.wait_is_target_available(&secret_hint) {
        return (None, false);
    }

    let mut pushed_text = None;
    let mut changed = false;

    if clipboard.wait_is_text_available() {
        if let Some(txt) = clipboard.wait_for_text() {
            let s = txt.to_string();
            if !s.trim().is_empty() && s.len() <= MAX_TEXT_BYTES {
                let d = sha256_hex(&format!("text:{s}"));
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
                    let is_new = store.upsert_text(&s, "local", cfg.max_items);
                    if is_new && cfg.auto_push && cfg.gboard_enabled {
                        pushed_text = Some(s);
                    }
                }
            }
        }
    }

    if cfg.capture_images && clipboard.wait_is_image_available() {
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
                if is_diff && store.upsert_image(&png, "local", cfg.max_items).is_some() {
                    changed = true;
                }
            }
        }
    }

    (pushed_text, changed)
}

fn trigger_auto_paste(ui_bus: UiBus) {
    thread::spawn(move || {
        thread::sleep(Duration::from_millis(120));
        let is_wayland = env::var("XDG_SESSION_TYPE")
            .map(|v| v.eq_ignore_ascii_case("wayland"))
            .unwrap_or(false);
        let res = if is_wayland {
            std::process::Command::new("wtype")
                .args(["-M", "ctrl", "v", "-m", "ctrl"])
                .status()
        } else {
            std::process::Command::new("xdotool")
                .args(["key", "ctrl+v"])
                .status()
        };
        if let Err(err) = res {
            if err.kind() == std::io::ErrorKind::NotFound {
                let tool = if is_wayland { "wtype" } else { "xdotool" };
                ui_bus.send(UiEvent::Status(format!("Install {tool} for auto-paste")));
            }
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
        act_box.set_opacity(if show { 1.0 } else { 0.0 });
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

fn main() {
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

    let start_hidden = args
        .iter()
        .any(|a| matches!(a.as_str(), "--background" | "--hidden" | "--tray"));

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
    let thumb_cache: Rc<RefCell<HashMap<String, Pixbuf>>> = Rc::new(RefCell::new(HashMap::new()));
    let large_thumb_cache: Rc<RefCell<HashMap<String, Pixbuf>>> =
        Rc::new(RefCell::new(HashMap::new()));
    let filter_mode = Rc::new(RefCell::new(String::from("all")));
    let paused = Arc::new(AtomicBool::new(false));
    let modal_open = Rc::new(Cell::new(false));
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
    win.set_size_request(360, 400);
    win.set_default_size(410, 540);
    win.set_skip_taskbar_hint(true);
    win.add_events(
        gdk::EventMask::KEY_PRESS_MASK
            | gdk::EventMask::KEY_RELEASE_MASK
            | gdk::EventMask::BUTTON_PRESS_MASK
            | gdk::EventMask::POINTER_MOTION_MASK
            | gdk::EventMask::LEAVE_NOTIFY_MASK,
    );
    if let Some(screen) = gdk::Screen::default() {
        if screen.is_composited() {
            if let Some(visual) = screen.rgba_visual() {
                win.set_visual(Some(&visual));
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
            if y <= 50.0 {
                w.begin_move_drag(1, rx as i32, ry as i32, ev.time());
                return glib::Propagation::Stop;
            }
        }
        glib::Propagation::Proceed
    });

    let root = gtk::Box::new(gtk::Orientation::Vertical, 0);
    win.add(&root);

    // Header Stack (non-homogeneous so Settings header stays compact)
    let header_stack = gtk::Stack::new();
    header_stack.set_homogeneous(false);
    root.pack_start(&header_stack, false, false, 0);

    let main_header = gtk::Box::new(gtk::Orientation::Vertical, 9);
    main_header.style_context().add_class("mintclip-header");

    let top_bar = gtk::Box::new(gtk::Orientation::Horizontal, 4);
    let title = gtk::Label::new(Some("Clipboard"));
    title.set_halign(gtk::Align::Start);
    title.style_context().add_class("mintclip-title");
    top_bar.pack_start(&title, true, true, 0);

    let btn_settings = icon_button("preferences-system-symbolic", "Settings");
    let btn_pause = icon_toggle_button("media-playback-pause-symbolic", "Pause capture");
    let btn_clear = icon_button("edit-clear-symbolic", "Clear all unpinned clips");
    top_bar.pack_end(&btn_clear, false, false, 0);
    top_bar.pack_end(&btn_pause, false, false, 0);
    top_bar.pack_end(&btn_settings, false, false, 0);
    main_header.pack_start(&top_bar, false, false, 0);

    let search_entry = gtk::SearchEntry::new();
    search_entry.set_placeholder_text(Some("Search clips…  Enter to paste"));
    search_entry.style_context().add_class("mintclip-search");
    main_header.pack_start(&search_entry, false, false, 0);

    let filter_track = gtk::Box::new(gtk::Orientation::Horizontal, 2);
    filter_track.set_homogeneous(true);
    filter_track.style_context().add_class("filter-track");
    let btn_all = gtk::ToggleButton::with_label("All");
    btn_all.set_active(true);
    let btn_pin = gtk::ToggleButton::with_label("Pinned");
    let btn_gboard = gtk::ToggleButton::with_label("Phone");
    let btn_imgs = gtk::ToggleButton::with_label("Images");
    for b in [&btn_all, &btn_pin, &btn_gboard, &btn_imgs] {
        b.style_context().add_class("filter-tab");
        filter_track.pack_start(b, true, true, 0);
    }
    main_header.pack_start(&filter_track, false, false, 0);
    header_stack.add_named(&main_header, "history");

    let settings_header = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    settings_header
        .style_context()
        .add_class("mintclip-settings-header");
    let btn_back = icon_button("go-previous-symbolic", "Back to Clipboard");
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
        "Paste straight into the previous app (requires xdotool)",
        lock(&cfg).auto_paste,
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
    behavior_card.pack_start(&row_imgs, false, false, 0);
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

    pair_row.pack_start(&code_entry, false, false, 0);
    pair_row.pack_start(&btn_pair, true, true, 0);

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
        "Auto-send new text to phone",
        "Push desktop text copies to phone automatically",
        lock(&cfg).auto_push,
    );
    phone_card.pack_start(&row_pull, false, false, 0);
    phone_card.pack_start(
        &gtk::Separator::new(gtk::Orientation::Horizontal),
        false,
        false,
        0,
    );
    phone_card.pack_start(&row_push, false, false, 0);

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

    // Section 4: About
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
    let status_bar = gtk::Box::new(gtk::Orientation::Horizontal, 6);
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
    let btn_quit = icon_button("system-shutdown-symbolic", "Quit Linclip completely");

    status_bar.pack_start(&status_lbl, false, false, 0);
    status_bar.pack_start(&alt_hint, false, false, 0);
    status_bar.pack_end(&btn_quit, false, false, 0);
    status_bar.pack_end(&gboard_lbl, true, true, 4);
    status_bar.pack_end(&status_dot, false, false, 2);

    let row_items: Rc<RefCell<Vec<ClipRow>>> = Rc::new(RefCell::new(Vec::new()));
    let row_states: RowStateList = Rc::new(RefCell::new(Vec::new()));
    let alt_badges: Rc<RefCell<Vec<gtk::Label>>> = Rc::new(RefCell::new(Vec::new()));

    let close_or_hide = {
        let cfg = cfg.clone();
        let listbox = listbox.clone();
        let row_items = row_items.clone();
        let row_states = row_states.clone();
        let alt_badges = alt_badges.clone();
        let alt_held = alt_held.clone();
        move |w: &gtk::Window| {
            alt_held.set(false);
            let keep_bg = lock(&cfg).keep_in_background;
            w.hide();
            if keep_bg {
                for child in listbox.children() {
                    listbox.remove(&child);
                }
                row_items.borrow_mut().clear();
                row_states.borrow_mut().clear();
                alt_badges.borrow_mut().clear();
            } else {
                gtk::main_quit();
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

                let row_hov = Rc::new(Cell::new(false));
                let btn_hov = Rc::new(Cell::new(false));

                let actions = gtk::Box::new(gtk::Orientation::Horizontal, 2);
                actions.set_valign(gtk::Align::Start);
                actions.set_opacity(0.0);

                let btn_p = icon_button(
                    if r.pinned {
                        "starred-symbolic"
                    } else {
                        "non-starred-symbolic"
                    },
                    if r.pinned { "Unpin clip" } else { "Pin clip" },
                );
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
                hook_action_hover(&btn_p, &btn_hov, &row_states, &listbox);
                actions.pack_start(&btn_p, false, false, 0);

                if r.kind == "text" {
                    let send = icon_button("phone-symbolic", "Send to phone");
                    let txt_c = r.content.clone();
                    let tx_c = cmd_tx.clone();
                    send.connect_clicked(move |_| {
                        let _ = tx_c.send(SyncCmd::PushText(txt_c.clone()));
                    });
                    hook_action_hover(&send, &btn_hov, &row_states, &listbox);
                    actions.pack_start(&send, false, false, 0);
                } else if let Some(ref img_p) = r.image_path {
                    let send = icon_button("phone-symbolic", "Send image to phone");
                    let path_c = img_p.clone();
                    let tx_c = cmd_tx.clone();
                    send.connect_clicked(move |_| {
                        let _ = tx_c.send(SyncCmd::PushImage(path_c.clone()));
                    });
                    hook_action_hover(&send, &btn_hov, &row_states, &listbox);
                    actions.pack_start(&send, false, false, 0);
                }

                let delete = icon_button("user-trash-symbolic", "Delete clip");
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

                let hbox = gtk::Box::new(gtk::Orientation::Horizontal, 10);
                if idx < 9 {
                    let q_lbl = gtk::Label::new(Some(&(idx + 1).to_string()));
                    q_lbl.set_valign(gtk::Align::Start);
                    q_lbl.set_no_show_all(true);
                    q_lbl.set_visible(alt_is_down);
                    q_lbl.style_context().add_class("quick-num");
                    hbox.pack_start(&q_lbl, false, false, 0);
                    new_badges.push(q_lbl);
                }

                let vbox = gtk::Box::new(gtk::Orientation::Vertical, 5);
                let hex_rgba = if r.kind == "text" {
                    parse_hex_color(&r.content)
                } else {
                    None
                };

                if r.kind == "image" {
                    actions.style_context().add_class("float-actions");
                    actions.set_halign(gtk::Align::End);
                    actions.set_valign(gtk::Align::Start);
                    actions.set_margin_top(4);
                    actions.set_margin_end(4);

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
                        let cached = thumb_cache.borrow().get(p).cloned();
                        let pb_opt = cached.or_else(|| {
                            Pixbuf::from_file_at_scale(p, 330, 118, true).ok().map(|pb| {
                                let mut tc = thumb_cache.borrow_mut();
                                if tc.len() > 200 {
                                    tc.clear();
                                }
                                tc.insert(p.clone(), pb.clone());
                                pb
                            })
                        });
                        if let Some(pb) = pb_opt {
                            let img = gtk::Image::from_pixbuf(Some(&pb));
                            img.set_halign(gtk::Align::Start);
                            overlay.add(&img);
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
                            cr.set_source_rgba(0.5, 0.5, 0.5, 0.42);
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
                        let preview: String = r
                            .content
                            .split_whitespace()
                            .collect::<Vec<_>>()
                            .join(" ")
                            .chars()
                            .take(220)
                            .collect();
                        let lbl = gtk::Label::new(Some(&preview));
                        lbl.set_halign(gtk::Align::Start);
                        lbl.set_xalign(0.0);
                        lbl.set_line_wrap(true);
                        lbl.set_line_wrap_mode(gtk::pango::WrapMode::WordChar);
                        lbl.set_lines(2);
                        lbl.set_ellipsize(gtk::pango::EllipsizeMode::End);
                        lbl.style_context().add_class("clip-text");
                        if r.content.chars().count() > 60 || r.content.contains('\n') {
                            let tip: String = r.content.trim().chars().take(800).collect();
                            lbl.set_tooltip_text(Some(&tip));
                        }
                        vbox.pack_start(&lbl, false, false, 0);
                    }

                    hbox.pack_start(&vbox, true, true, 0);
                    hbox.pack_end(&actions, false, false, 0);
                }

                if r.pinned || r.source == "phone" || hex_rgba.is_some() {
                    let meta = gtk::Box::new(gtk::Orientation::Horizontal, 6);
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
                    if hex_rgba.is_some() {
                        let b = gtk::Label::new(Some("Color"));
                        b.style_context().add_class("badge-muted");
                        meta.pack_start(&b, false, false, 0);
                    }
                    vbox.pack_start(&meta, false, false, 0);
                }

                row.add(&hbox);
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
                if copy_item_to_clipboard(&item, &store, &last_digests, &clipboard) {
                    if lock(&cfg).auto_paste {
                        trigger_auto_paste(ui_bus.clone());
                    }
                    close_fn(w);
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
                        if let Some(pushed) = pushed {
                            let _ = cmd_tx.send(SyncCmd::PushText(pushed));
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

    {
        let refresh = refresh_ui.clone();
        search_entry.connect_search_changed(move |_| refresh());
    }

    {
        let paused = paused.clone();
        let pause_banner = pause_banner.clone();
        let stack = stack.clone();
        let tray_handle = tray_handle.clone();
        btn_pause.connect_toggled(move |b| {
            let is_paused = b.is_active();
            paused.store(is_paused, Ordering::Relaxed);
            let (icon, tooltip) = if is_paused {
                ("media-playback-start-symbolic", "Resume capture")
            } else {
                ("media-playback-pause-symbolic", "Pause capture")
            };
            b.set_image(Some(&gtk::Image::from_icon_name(
                Some(icon),
                gtk::IconSize::Button,
            )));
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
        let settings_scroll = settings_scroll.clone();
        let pause_banner = pause_banner.clone();
        let paused = paused.clone();
        let alt_hint = alt_hint.clone();
        let search_entry = search_entry.clone();
        move |target: &str| {
            let is_history = target == "history";
            header_stack.set_visible_child_name(target);
            stack.set_visible_child_name(target);
            pause_banner.set_visible(is_history && paused.load(Ordering::Relaxed));
            alt_hint.set_visible(is_history);
            if is_history {
                ScrolledWindowExt::vadjustment(&scroll).set_value(0.0);
                search_entry.grab_focus();
            } else {
                ScrolledWindowExt::vadjustment(&settings_scroll).set_value(0.0);
            }
        }
    };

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
            if mode == "system" {
                apply_theme(&provider_theme, &mode);
            }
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

        let gboard_lbl = gboard_lbl.clone();
        let status_dot = status_dot.clone();
        let btn_pair_click = btn_pair.clone();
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
                btn_pair_click.style_context().remove_class("paired-btn");
                btn_pair_click.set_label("Pairing…");
                let ctx = status_dot.style_context();
                ctx.remove_class("dot-paired");
                ctx.remove_class("dot-error");
                ctx.add_class("dot-idle");
                gboard_lbl.set_text("Phone: Pairing...");
                gboard_lbl.set_tooltip_text(Some("Phone: Pairing..."));
                let _ = cmd_tx.send(SyncCmd::Pair { url, code });
            }
        });
    }

    // Focus-out auto-close (only on History view, and skipped while dialogs/dropdowns are open)
    {
        let cfg = cfg.clone();
        let close_fn = close_or_hide.clone();
        let modal_open = modal_open.clone();
        let theme_choice = theme_choice.clone();
        let pos_choice = pos_choice.clone();
        let stack = stack.clone();
        let alt_badges = alt_badges.clone();
        let alt_held = alt_held.clone();
        let last_focus_hide = last_focus_hide.clone();
        win.connect_focus_out_event(move |w, _| {
            alt_held.set(false);
            for b in alt_badges.borrow().iter() {
                b.set_visible(false);
            }
            let on_history = stack.visible_child_name().as_deref() == Some("history");
            if on_history
                && lock(&cfg).close_on_focus_out
                && !modal_open.get()
                && !theme_choice.is_popup_shown()
                && !pos_choice.is_popup_shown()
            {
                last_focus_hide.set(Some(Instant::now()));
                close_fn(w);
            }
            glib::Propagation::Proceed
        });
    }

    // Keyboard navigation, Shift+Delete, & Alt+1..9 quick paste
    {
        let listbox = listbox.clone();
        let scroll = scroll.clone();
        let stack = stack.clone();
        let close_fn = close_or_hide.clone();
        let sw_view = switch_view.clone();
        let act = activate_row_idx.clone();
        let alt_held = alt_held.clone();
        let alt_badges = alt_badges.clone();
        let row_items = row_items.clone();
        let store = store.clone();
        let thumb_cache = thumb_cache.clone();
        let large_thumb_cache = large_thumb_cache.clone();
        let refresh = refresh_ui.clone();
        win.connect_key_press_event(move |w, ev| {
            let kv = ev.keyval();
            let on_history = stack.visible_child_name().as_deref() == Some("history");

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
                if !on_history {
                    sw_view("history");
                } else {
                    close_fn(w);
                }
                return glib::Propagation::Stop;
            }

            if on_history {
                if ev.state().contains(gdk::ModifierType::SHIFT_MASK) && kv == keys::Delete {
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
        let store = store.clone();
        let cfg = cfg.clone();
        let clipboard = clipboard.clone();
        let last_digests = last_digests.clone();
        let gboard_lbl = gboard_lbl.clone();
        let status_dot = status_dot.clone();
        let status_lbl = status_lbl.clone();
        let btn_pause = btn_pause.clone();
        let btn_pair = btn_pair.clone();
        let code_entry = code_entry.clone();
        let paused = paused.clone();
        let cmd_tx = cmd_tx.clone();
        let refresh = refresh_ui.clone();
        let close_fn = close_or_hide.clone();
        let sw_view = switch_view.clone();
        let last_focus_hide = last_focus_hide.clone();
        let row_items = row_items.clone();
        let copied_flash_gen = copied_flash_gen.clone();

        UI_DRAINER.with(|cell| {
            *cell.borrow_mut() = Some(Box::new(move || {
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
                            UiEvent::CopyClip(cid) => {
                                let item = row_items
                                    .borrow()
                                    .iter()
                                    .find(|r| r.id == cid)
                                    .cloned()
                                    .or_else(|| store.get_by_id(cid));
                                if let Some(item) = item {
                                    if copy_item_to_clipboard(
                                        &item,
                                        &store,
                                        &last_digests,
                                        &clipboard,
                                    ) {
                                        refresh();
                                        needs_refresh = false;
                                        let gen = copied_flash_gen.get().wrapping_add(1);
                                        copied_flash_gen.set(gen);
                                        status_lbl.set_text("Copied!");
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
                                        if !paused.load(Ordering::Relaxed) {
                                            let c = lock(&cfg).clone();
                                            let (pushed, _) = capture_current_clipboard(
                                                &clipboard,
                                                &store,
                                                &c,
                                                &last_digests,
                                            );
                                            if let Some(p) = pushed {
                                                let _ = cmd_tx.send(SyncCmd::PushText(p));
                                            }
                                        }
                                        if !search_entry.text().is_empty() {
                                            search_entry.set_text("");
                                        }
                                        sw_view("history");
                                        refresh();
                                        needs_refresh = false;
                                        let pos_mode = lock(&cfg).window_position.clone();
                                        position_window(&win, &pos_mode);
                                        win.set_keep_above(true);
                                        win.show_all();
                                        win.present();
                                        search_entry.grab_focus();
                                    }
                                }
                            }
                            UiEvent::ShowWindow => {
                                last_focus_hide.set(None);
                                if !paused.load(Ordering::Relaxed) {
                                    let c = lock(&cfg).clone();
                                    let (pushed, _) = capture_current_clipboard(
                                        &clipboard,
                                        &store,
                                        &c,
                                        &last_digests,
                                    );
                                    if let Some(p) = pushed {
                                        let _ = cmd_tx.send(SyncCmd::PushText(p));
                                    }
                                }
                                if !search_entry.text().is_empty() {
                                    search_entry.set_text("");
                                }
                                sw_view("history");
                                refresh();
                                needs_refresh = false;
                                let pos_mode = lock(&cfg).window_position.clone();
                                position_window(&win, &pos_mode);
                                win.set_keep_above(true);
                                win.show_all();
                                win.present();
                                search_entry.grab_focus();
                            }
                            UiEvent::ShowSettings => {
                                last_focus_hide.set(None);
                                refresh();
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
                                let full = format!("Phone: {s}");
                                gboard_lbl.set_text(&full);
                                gboard_lbl.set_tooltip_text(Some(&full));
                                let ctx = status_dot.style_context();
                                ctx.remove_class("dot-idle");
                                ctx.remove_class("dot-paired");
                                ctx.remove_class("dot-error");
                                if s == "Paired" || s.starts_with("Sent") {
                                    ctx.add_class("dot-paired");
                                    btn_pair.style_context().add_class("paired-btn");
                                    btn_pair.set_label("Paired ✓");
                                } else if s.contains("Err")
                                    || s.contains("first")
                                    || s.contains("404")
                                    || s.contains("Wrong")
                                    || s.contains("Code changed")
                                    || s.starts_with("Install")
                                {
                                    ctx.add_class("dot-error");
                                    btn_pair.style_context().remove_class("paired-btn");
                                    btn_pair.set_label("Pair bridge");
                                    if s.contains("Code changed") {
                                        code_entry.set_text("");
                                    }
                                } else {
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
        });
        ui_bus.kick();
    }

    if !start_hidden {
        let pos_mode = lock(&cfg).window_position.clone();
        position_window(&win, &pos_mode);
        win.show_all();
        win.present();
        search_entry.grab_focus();
    }

    gtk::main();

    UI_DRAINER.with(|cell| {
        *cell.borrow_mut() = None;
    });
    let _ = fs::remove_file(sock_path());
}
