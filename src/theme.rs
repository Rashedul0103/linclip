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

const LIGHT_CSS: &str = r#"
window.mintclip-popup, window.mintclip-popup:backdrop { background-color: #F5F6F8; background-image: none; color: #181A1F; border: 1px solid #C8CDD6; border-radius: 12px; }
window.mintclip-popup.composited, window.mintclip-popup.composited:backdrop { background-color: transparent; background-image: none; border: none; border-radius: 0; box-shadow: none; }
.mintclip-root { background-color: #F5F6F8; background-image: none; border: 1px solid #C8CDD6; border-radius: 12px; box-shadow: inset 0 1px 0 rgba(255, 255, 255, 0.85); }
.mintclip-header { padding: 0; background-color: #EFEFF2; background-image: linear-gradient(to bottom, #F4F5F8, #E9EBF0); border-bottom: 1px solid #D9DCE3; border-top-left-radius: 11px; border-top-right-radius: 11px; }
.top-bar { padding: 7px 10px 5px; background-color: transparent; }
.mintclip-settings-header { padding: 8px 11px; background-color: #EFEFF2; background-image: linear-gradient(to bottom, #F4F5F8, #E9EBF0); border-bottom: 1px solid #D9DCE3; border-top-left-radius: 11px; border-top-right-radius: 11px; }
.mintclip-title { color: #181A1F; font-size: 15px; font-weight: 700; }
.mintclip-subtitle { color: #646A78; font-size: 12px; }
entry.mintclip-search { background-color: #FFFFFF; background-image: none; color: #181A1F; border: 1px solid #CFD4DE; border-radius: 8px; padding: 3px 9px; min-height: 24px; font-size: 12.5px; box-shadow: inset 0 1px 2px rgba(15, 23, 42, 0.06); }
entry.mintclip-search:focus { border-color: {{ACCENT}}; }
entry.mintclip-input { background-color: #FFFFFF; background-image: none; color: #181A1F; border: 1px solid #CFD4DE; border-radius: 8px; padding: 4px 9px; min-height: 24px; font-size: 12px; box-shadow: inset 0 1px 2px rgba(15, 23, 42, 0.06); }
entry.mintclip-input:focus { border-color: {{ACCENT}}; }
.filter-track { background-color: #E2E5EB; background-image: linear-gradient(to bottom, #DCE0E8, #E7EAF0); border: 1px solid #D4D7DF; border-radius: 9px; padding: 2px; box-shadow: inset 0 1px 2px rgba(15, 23, 42, 0.08); }
button.filter-tab { background-color: transparent; background-image: none; border: 1px solid transparent; border-radius: 7px; padding: 3px 10px; min-width: 0; min-height: 20px; font-size: 11.5px; font-weight: 500; color: #525866; box-shadow: none; }
button.filter-tab:hover { background-color: #D7DBE3; color: #181A1F; }
button.filter-tab:checked { background-color: #FFFFFF; background-image: linear-gradient(to bottom, #FFFFFF, #F5F7FA); color: #181A1F; font-weight: 600; border-color: #D4D7DF; box-shadow: 0 1px 2px rgba(15, 23, 42, 0.12), inset 0 1px 0 rgba(255, 255, 255, 0.9); }
button.filter-tab:focus { outline-style: none; }
.filter-strip { padding: 0 4px; background-color: transparent; }
button.filter-chip { background-color: transparent; background-image: none; border: none; border-bottom: 2px solid transparent; border-radius: 0; margin: 0 10px; padding: 4px 0 5px; min-width: 0; min-height: 19px; font-size: 11.5px; font-weight: 500; color: #646A78; box-shadow: none; }
button.filter-chip label { color: #646A78; }
button.filter-chip:hover { background-color: transparent; background-image: none; box-shadow: none; }
button.filter-chip:hover label { color: #181A1F; }
button.filter-chip:checked, button.filter-chip:active { background-color: transparent; background-image: none; border-bottom: 2px solid {{ACCENT}}; font-weight: 600; box-shadow: none; }
button.filter-chip:checked label, button.filter-chip:active label { color: {{ACCENT_TEXT}}; }
button.filter-chip:focus { outline-style: none; }
.pause-banner { background-color: #FEF7E0; color: #9A6700; border-bottom: 1px solid #FDE293; padding: 5px 12px; font-size: 11px; font-weight: 600; }
.pause-banner label { color: #9A6700; font-size: 11px; font-weight: 600; }
.pause-banner button, .pause-banner button label { color: #9A6700; font-size: 11px; font-weight: 700; text-decoration: underline; }
scrolledwindow, viewport { background-color: transparent; border: 0; }
list.mintclip-list { background-color: transparent; padding: 7px 6px 6px; }
.group-header { padding: 4px 4px 3px; background-color: transparent; }
.group-header-label { color: #646A78; font-size: 10px; font-weight: 700; letter-spacing: 0.7px; }
row.mintclip-row { background-color: #FFFFFF; background-image: linear-gradient(to bottom, #FFFFFF, #FAFBFD); border: 1px solid #DDE0E7; border-radius: 10px; margin: 0 0 6px 0; padding: 7px 9px; min-height: 40px; box-shadow: 0 1px 2px rgba(15, 23, 42, 0.05), inset 0 1px 0 rgba(255, 255, 255, 0.9); }
row.mintclip-row:hover { background-color: #FAFBFD; border-color: #C2C8D2; box-shadow: 0 3px 8px -4px rgba(15, 23, 42, 0.14); }
row.mintclip-row-pinned { background-color: {{ACCENT_SOFT_PIN}}; background-image: none; border-color: {{ACCENT_BORDER}}; border-left-width: 3px; border-left-color: {{ACCENT}}; }
row.mintclip-row:selected { background-color: {{ACCENT_SOFT}}; background-image: none; border-color: {{ACCENT_BORDER}}; border-left-width: 3px; border-left-color: {{ACCENT}}; color: #181A1F; box-shadow: 0 4px 10px -6px rgba(26, 115, 232, 0.30); }
.clip-thumb { border-radius: 9px; }
.clip-text { font-size: 12.5px; color: #181A1F; }
.hex-code { font-family: monospace; font-size: 12.5px; font-weight: 600; color: #181A1F; }
.quick-num { background-color: #EFEFF2; color: #181A1F; border: 1px solid #CFD4DE; border-radius: 6px; min-width: 20px; min-height: 20px; padding: 0 4px; font-size: 10.5px; font-weight: 700; }
.badge-pin, .badge-phone { background-color: {{ACCENT_SOFT}}; color: {{ACCENT_TEXT}}; border-radius: 99px; padding: 1px 6px; font-size: 9.5px; font-weight: 700; }
.badge-muted { background-color: #ECEEF2; color: #5B6270; border-radius: 99px; padding: 1px 6px; font-size: 9.5px; font-weight: 700; }
.badge-tag { background-color: #E6F4EA; color: #137333; border: 1px solid #C6E6CE; border-radius: 99px; padding: 1px 6px; font-size: 9.5px; font-weight: 700; }
.float-actions { background-color: #FFFFFF; background-image: linear-gradient(to bottom, #FFFFFF, #F4F6FA); border: 1px solid #C8CDD6; border-radius: 9px; padding: 2px; box-shadow: 0 6px 14px -6px rgba(15, 23, 42, 0.25), inset 0 1px 0 rgba(255, 255, 255, 0.9); }
.section-label { color: #646A78; font-size: 10.5px; font-weight: 700; letter-spacing: 0.6px; }
.settings-card { background-color: #FFFFFF; border: 1px solid #DDE0E7; border-radius: 10px; padding: 2px 0; box-shadow: 0 1px 2px rgba(15, 23, 42, 0.04); }
.setting-title { color: #181A1F; font-size: 12.5px; font-weight: 600; }
.setting-desc { color: #646A78; font-size: 11px; }
.field-label { color: #646A78; font-size: 11px; font-weight: 600; }
.error-text { color: #D93025; font-size: 11px; font-weight: 500; }
.status-bar { min-height: 36px; padding: 0 8px 0 12px; background-color: #EFEFF2; background-image: linear-gradient(to bottom, #F2F4F7, #E8EBF0); border-top: 1px solid #D9DCE3; font-size: 11px; color: #646A78; border-bottom-left-radius: 11px; border-bottom-right-radius: 11px; }
.status-bar label { color: #646A78; font-size: 11px; }
.status-dot { min-width: 7px; min-height: 7px; border-radius: 99px; }
.dot-idle { background-color: #8C92A0; }
.dot-paired { background-color: #1E8E3E; box-shadow: 0 0 0 2px rgba(30, 142, 62, 0.16); }
.dot-error { background-color: #D93025; }
button, button label { color: #4A505C; }
button { background-color: transparent; background-image: none; border: 1px solid transparent; border-radius: 7px; padding: 2px 4px; min-width: 24px; min-height: 24px; font-size: 12px; }
button:hover { background-color: #E3E6EC; color: #181A1F; }
button:hover label { color: #181A1F; }
button:checked, button:active { background-color: {{ACCENT_SOFT}}; color: {{ACCENT_TEXT}}; }
button:checked label, button:active label { color: {{ACCENT_TEXT}}; }
button.header-icon-btn, button.footer-icon-btn { background-color: transparent; background-image: none; border: 1px solid transparent; border-radius: 7px; padding: 0; min-width: 28px; min-height: 28px; color: #4A505C; }
button.header-icon-btn image, button.footer-icon-btn image { color: #4A505C; }
button.header-icon-btn:hover, button.footer-icon-btn:hover { background-color: #DFE3EA; color: #181A1F; }
button.header-icon-btn:hover image, button.footer-icon-btn:hover image { color: #181A1F; }
button.header-icon-btn:checked, button.header-icon-btn:active { background-color: {{ACCENT_SOFT}}; border-color: {{ACCENT_BORDER}}; color: {{ACCENT_TEXT}}; }
button.header-icon-btn:checked image, button.header-icon-btn:active image { color: {{ACCENT_TEXT}}; }
button.action-pinned, button.action-pinned image, button.star-btn.action-pinned, button.star-btn.action-pinned image { color: {{ACCENT}}; }
button.action-delete:hover { background-color: #FCE8E6; color: #D93025; }
button.secondary-btn { border: 1px solid #C8CDD6; background-color: #FFFFFF; border-radius: 8px; padding: 4px 10px; min-height: 24px; color: #181A1F; }
button.secondary-btn label { color: #181A1F; font-weight: 500; }
button.secondary-btn:hover { background-color: #E3E6EC; }
button.suggested-action, button.suggested-action label { background-color: {{ACCENT}}; background-image: none; color: {{ACCENT_FG}}; border-color: {{ACCENT}}; font-weight: 600; padding: 4px 12px; }
button.suggested-action:hover { background-color: {{ACCENT_HOVER}}; }
button.paired-btn, button.paired-btn label { background-color: #1E8E3E; border-color: #1E8E3E; color: #FFFFFF; }
switch { background-color: #CBD0DA; background-image: none; color: transparent; font-size: 0; border-radius: 99px; min-width: 38px; min-height: 20px; border: none; }
switch:checked { background-color: {{ACCENT}}; }
switch slider { background-color: #FFFFFF; background-image: none; border-radius: 99px; min-width: 16px; min-height: 16px; margin: 2px; box-shadow: 0 1px 2px rgba(15, 23, 42, 0.22); border: 1px solid #CBD0DA; }
combobox button, combobox button label { color: #181A1F; background-color: #FFFFFF; background-image: none; border-color: #CFD4DE; border-radius: 7px; padding: 3px 8px; }
spinbutton { background-color: #FFFFFF; color: #181A1F; border: 1px solid #CFD4DE; border-radius: 7px; }
spinbutton entry { background-color: #FFFFFF; color: #181A1F; border: none; min-height: 22px; padding: 2px 6px; }
spinbutton button { border: none; border-left: 1px solid #E5E7EC; border-radius: 0; padding: 2px 6px; min-width: 20px; }
menu { background-color: #FFFFFF; border: 1px solid #C8CDD6; border-radius: 8px; }
menuitem { color: #181A1F; padding: 6px 10px; }
menuitem:hover { background-color: {{ACCENT_SOFT}}; }
scrollbar, scrollbar trough { background-color: transparent; }
scrollbar slider { min-width: 5px; min-height: 24px; border-radius: 99px; background-color: #BCC2CE; }
scrollbar slider:hover { background-color: #939AA8; }
separator { background-color: #E2E5EB; min-height: 1px; }
.shortcut-cmd { font-family: monospace; font-size: 12px; font-weight: 600; color: #181A1F; background-color: #EFEFF2; border: 1px solid #CFD4DE; border-radius: 7px; padding: 4px 10px; }
.picker-grid { background-color: transparent; padding: 8px 6px 10px; }
button.picker-tile { background-color: #FFFFFF; border: 1px solid #DDE0E7; border-radius: 8px; min-width: 38px; min-height: 38px; padding: 2px; box-shadow: 0 1px 2px rgba(15, 23, 42, 0.04); }
button.picker-tile:hover { background-color: {{ACCENT_SOFT}}; border-color: {{ACCENT_BORDER}}; }
button.picker-emoji label { font-size: 19px; color: #181A1F; }
button.picker-symbol label { font-size: 17px; color: #181A1F; }
scrolledwindow { border: 0; }
"#;

const DARK_CSS: &str = r#"
@keyframes dot-pulse {
    0% { box-shadow: 0 0 0 2px rgba(52, 211, 153, 0.18), 0 0 6px rgba(52, 211, 153, 0.70); }
    50% { box-shadow: 0 0 0 4px rgba(52, 211, 153, 0.06), 0 0 9px rgba(52, 211, 153, 0.90); }
    100% { box-shadow: 0 0 0 2px rgba(52, 211, 153, 0.18), 0 0 6px rgba(52, 211, 153, 0.70); }
}
window.mintclip-popup, window.mintclip-popup:backdrop {
    font-family: "Inter", "SF Pro Text", "Segoe UI", "Cantarell", sans-serif;
    background-color: #1C1D21;
    background-image: linear-gradient(to bottom, #1E1F24, #141518);
    color: #ECECF0;
    border: 1px solid #2F323A;
    border-radius: 16px;
}
window.mintclip-popup.composited, window.mintclip-popup.composited:backdrop {
    background-color: transparent;
    background-image: none;
    border: none;
    border-radius: 0;
    box-shadow: none;
}
.mintclip-root {
    background-color: #1C1D21;
    background-image: linear-gradient(to bottom, #1E1F24, #141518);
    border: 1px solid #2F323A;
    border-radius: 16px;
    box-shadow: inset 0 1px 0 rgba(255, 255, 255, 0.06);
}
*:focus { outline-style: solid; outline-width: 1px; outline-color: #4C8DFF; outline-offset: 1px; }
.mintclip-header { padding: 0; background-color: transparent; background-image: none; border: none; border-top-left-radius: 15px; border-top-right-radius: 15px; }
.top-bar { padding: 9px 11px 7px; background-color: transparent; }
.mintclip-settings-header { padding: 9px 11px; background-color: transparent; background-image: none; border-bottom: 1px solid #282B31; border-top-left-radius: 15px; border-top-right-radius: 15px; }
.mintclip-title { color: #ECECF0; font-size: 14.5px; font-weight: 600; }
.mintclip-subtitle { color: #8A8C95; font-size: 12px; }
entry.mintclip-search {
    background-color: #121315;
    background-image: linear-gradient(to bottom, #0F1012, #141517);
    color: #ECECF0;
    border: 1px solid #2C2E34;
    border-radius: 9px;
    padding: 5px 10px;
    min-height: 22px;
    font-size: 12.5px;
    box-shadow: inset 0 1px 2px rgba(0, 0, 0, 0.55), 0 1px 0 rgba(255, 255, 255, 0.03);
    transition: border-color 160ms cubic-bezier(0.22, 0.8, 0.24, 1);
}
entry.mintclip-search:focus { border-color: #4C8DFF; outline-style: none; }
entry.mintclip-input {
    background-color: #121315;
    background-image: linear-gradient(to bottom, #0F1012, #141517);
    color: #ECECF0;
    border: 1px solid #2C2E34;
    border-radius: 8px;
    padding: 4px 9px;
    min-height: 22px;
    font-size: 12px;
    box-shadow: inset 0 1px 2px rgba(0, 0, 0, 0.55), 0 1px 0 rgba(255, 255, 255, 0.03);
    transition: border-color 160ms cubic-bezier(0.22, 0.8, 0.24, 1);
}
entry.mintclip-input:focus { border-color: #4C8DFF; outline-style: none; }
.filter-track {
    background-color: #121315;
    background-image: linear-gradient(to bottom, #0F1012, #141517);
    border: 1px solid #2A2C32;
    border-radius: 10px;
    padding: 2px;
    box-shadow: inset 0 1px 2px rgba(0, 0, 0, 0.55), 0 1px 0 rgba(255, 255, 255, 0.03);
}
button.filter-tab {
    background-color: transparent;
    background-image: none;
    border: 1px solid transparent;
    border-radius: 8px;
    padding: 5px 11px;
    min-width: 0;
    min-height: 0;
    font-size: 12.5px;
    font-weight: 500;
    letter-spacing: 0.05px;
    color: #8A8C95;
    box-shadow: none;
    transition: color 160ms cubic-bezier(0.22, 0.8, 0.24, 1), background-color 160ms cubic-bezier(0.22, 0.8, 0.24, 1), border-color 160ms cubic-bezier(0.22, 0.8, 0.24, 1);
}
button.filter-tab label { color: #8A8C95; font-size: 12.5px; font-weight: 500; }
button.filter-tab:hover { background-color: #202227; color: #ECECF0; }
button.filter-tab:hover label { color: #ECECF0; }
button.filter-tab:checked {
    background-color: #34363C;
    background-image: linear-gradient(to bottom, #3D3F45, #2C2E33);
    border-color: #444750;
    color: #FFFFFF;
    font-weight: 500;
    box-shadow: inset 0 1px 0 rgba(255, 255, 255, 0.12), 0 2px 6px -2px rgba(0, 0, 0, 0.65);
}
button.filter-tab:checked label { color: #FFFFFF; font-weight: 500; }
button.filter-tab:focus { outline-style: none; }
button.header-icon-btn {
    background-color: transparent;
    background-image: none;
    border: 1px solid transparent;
    border-radius: 8px;
    padding: 0;
    min-width: 30px;
    min-height: 30px;
    color: #8A8C95;
    box-shadow: none;
    transition: background-color 160ms cubic-bezier(0.22, 0.8, 0.24, 1), border-color 160ms cubic-bezier(0.22, 0.8, 0.24, 1);
}
button.header-icon-btn image { color: #8A8C95; }
button.header-icon-btn:hover { background-color: #292B31; color: #ECECF0; }
button.header-icon-btn:hover image { color: #ECECF0; }
button.header-icon-btn:checked {
    background-color: #1E2F4A;
    background-image: linear-gradient(to bottom, #243A5C, #19283F);
    border-color: #3B6AB0;
    color: #74AAFF;
    box-shadow: inset 0 1px 0 rgba(255, 255, 255, 0.08);
}
button.header-icon-btn:checked image { color: #74AAFF; }
button.header-icon-btn:focus { outline-style: none; }
.filter-strip { padding: 0 6px; border-bottom: 1px solid #282B31; background-color: transparent; }
button.filter-chip {
    background-color: transparent;
    background-image: none;
    border: none;
    border-bottom: 2px solid transparent;
    border-radius: 0;
    margin: 0 12px;
    padding: 7px 0 8px;
    min-width: 0;
    min-height: 0;
    font-size: 12px;
    font-weight: 500;
    letter-spacing: 0.1px;
    color: #8A8C95;
    box-shadow: none;
    transition: color 160ms cubic-bezier(0.22, 0.8, 0.24, 1), border-color 160ms cubic-bezier(0.22, 0.8, 0.24, 1);
}
button.filter-chip label { color: #8A8C95; font-size: 12px; font-weight: 500; }
button.filter-chip:hover { background-color: transparent; background-image: none; color: #ECECF0; box-shadow: none; }
button.filter-chip:hover label { color: #ECECF0; }
button.filter-chip:checked, button.filter-chip:active {
    background-color: transparent;
    background-image: none;
    border-bottom: 2px solid #4C8DFF;
    color: #ECECF0;
    box-shadow: none;
}
button.filter-chip:checked label, button.filter-chip:active label { color: #ECECF0; font-weight: 600; }
button.filter-chip:focus { outline-style: none; }
.pause-banner { background-color: #2A2417; color: #FCD34D; border-bottom: 1px solid #4A3E20; padding: 5px 12px; font-size: 11px; font-weight: 500; }
.pause-banner label { color: #FCD34D; font-size: 11px; font-weight: 500; }
.pause-banner button, .pause-banner button label { color: #FCD34D; font-size: 11px; font-weight: 600; text-decoration: underline; }
scrolledwindow, viewport { background-color: transparent; border: 0; }
list.mintclip-list { background-color: transparent; padding: 8px 6px 6px; }
.group-header { padding: 3px 4px 5px; background-color: transparent; }
.group-header-label { color: #8A8C95; font-size: 10px; font-weight: 600; letter-spacing: 0.7px; }
row.mintclip-row {
    background-color: #222328;
    background-image: linear-gradient(to bottom, #26272C, #1F2025);
    border: 1px solid #2F3239;
    border-radius: 12px;
    margin: 0 0 6px 0;
    padding: 8px 10px;
    min-height: 44px;
    box-shadow: inset 0 1px 0 rgba(255, 255, 255, 0.05), 0 1px 2px rgba(0, 0, 0, 0.25);
    transition: background-color 160ms cubic-bezier(0.22, 0.8, 0.24, 1), border-color 160ms cubic-bezier(0.22, 0.8, 0.24, 1), box-shadow 160ms cubic-bezier(0.22, 0.8, 0.24, 1);
}
row.mintclip-row:hover {
    background-color: #292B31;
    background-image: linear-gradient(to bottom, #2C2E35, #25272C);
    border-color: #3F434D;
    box-shadow: inset 0 1px 0 rgba(255, 255, 255, 0.06), 0 4px 10px -6px rgba(0, 0, 0, 0.65);
}
row.mintclip-row-pinned {
    background-color: #20242D;
    background-image: linear-gradient(to bottom, #232833, #1D212A);
    border: 1px solid #324A6F;
}
row.mintclip-row:selected, row.mintclip-row:selected:hover {
    background-color: #1C2940;
    background-image: linear-gradient(to bottom, #1F2E47, #182336);
    border: 1px solid #4C8DFF;
    border-left-width: 3px;
    border-left-color: #4C8DFF;
    color: #ECECF0;
    box-shadow: inset 0 1px 0 rgba(255, 255, 255, 0.08), 0 4px 12px -6px rgba(76, 141, 255, 0.35);
}
.clip-thumb {
    border-radius: 9px;
}
.clip-text { font-size: 12.5px; color: #ECECF0; }
.hex-code { font-family: monospace; font-size: 12.5px; font-weight: 600; color: #ECECF0; }
.quick-num { background-color: #121315; color: #ECECF0; border: 1px solid #3A3E4A; border-radius: 6px; min-width: 20px; min-height: 20px; padding: 0 4px; font-size: 10.5px; font-weight: 600; }
.badge-pin, .badge-phone { background-color: #1D2E49; color: #8AB4FF; border-radius: 99px; padding: 1px 6px; font-size: 9.5px; font-weight: 600; }
.badge-muted { background-color: #2C2E36; color: #9AA0AD; border-radius: 99px; padding: 1px 6px; font-size: 9.5px; font-weight: 600; }
.badge-tag { background-color: #162F26; color: #34D399; border: 1px solid #235946; border-radius: 99px; padding: 1px 6px; font-size: 9.5px; font-weight: 600; }
.float-actions {
    background-color: #24252A;
    background-image: linear-gradient(to bottom, #2B2C32, #1E1F23);
    border: 1px solid #3D4049;
    border-radius: 10px;
    padding: 3px;
    box-shadow: 0 8px 18px -8px rgba(0, 0, 0, 0.78), inset 0 1px 0 rgba(255, 255, 255, 0.07);
}
.float-actions button {
    background-color: transparent;
    background-image: none;
    border: none;
    border-radius: 7px;
    padding: 0;
    min-width: 28px;
    min-height: 28px;
    color: #9094A0;
    box-shadow: none;
    transition: background-color 140ms cubic-bezier(0.22, 0.8, 0.24, 1);
}
.float-actions button image { color: #9094A0; }
.float-actions button:hover { background-color: #343741; color: #ECECF0; }
.float-actions button:hover image { color: #ECECF0; }
.float-actions button.star-btn.action-pinned, .float-actions button.star-btn.action-pinned image { color: #F5C451; }
.float-actions button.action-delete:hover { background-color: #3D2124; color: #FF7070; }
.float-actions button.action-delete:hover image { color: #FF7070; }
.float-actions button:focus { outline-style: none; }
.section-label { color: #8A8C95; font-size: 10.5px; font-weight: 600; letter-spacing: 0.6px; }
.settings-card { background-color: #222328; background-image: linear-gradient(to bottom, #26272C, #1F2025); border: 1px solid #2F3239; border-radius: 11px; padding: 2px 0; box-shadow: inset 0 1px 0 rgba(255, 255, 255, 0.04); }
.setting-title { color: #ECECF0; font-size: 12.5px; font-weight: 500; }
.setting-desc { color: #8A8C95; font-size: 11px; }
.field-label { color: #8A8C95; font-size: 11px; font-weight: 600; }
.error-text { color: #FF7070; font-size: 11px; font-weight: 500; }
.status-bar {
    min-height: 36px;
    padding: 0 8px 0 12px;
    background-color: #151619;
    background-image: linear-gradient(to bottom, #18191D, #121316);
    border-top: 1px solid #282B31;
    border-bottom-left-radius: 15px;
    border-bottom-right-radius: 15px;
    font-size: 11px;
    letter-spacing: 0.1px;
    color: #8A8C95;
}
.status-bar label { color: #8A8C95; font-size: 11px; letter-spacing: 0.1px; }
.status-dot { min-width: 7px; min-height: 7px; border-radius: 99px; }
.dot-idle { background-color: #8A8C95; }
.dot-paired { background-color: #34D399; box-shadow: 0 0 0 2px rgba(52, 211, 153, 0.18), 0 0 6px rgba(52, 211, 153, 0.70); animation: dot-pulse 2.2s ease-in-out infinite; }
.dot-error { background-color: #FF7070; }
button.footer-icon-btn {
    background-color: transparent;
    background-image: none;
    border: 1px solid transparent;
    border-radius: 7px;
    padding: 0;
    min-width: 28px;
    min-height: 28px;
    color: #8A8C95;
    box-shadow: none;
    transition: background-color 160ms cubic-bezier(0.22, 0.8, 0.24, 1), border-color 160ms cubic-bezier(0.22, 0.8, 0.24, 1);
}
button.footer-icon-btn image { color: #8A8C95; }
button.footer-icon-btn:hover { background-color: #252830; color: #ECECF0; }
button.footer-icon-btn:hover image { color: #ECECF0; }
button.footer-icon-btn:focus { outline-style: none; }
button, button label { color: #8A8C95; }
button { background-color: transparent; background-image: none; border: 1px solid transparent; border-radius: 8px; padding: 2px 4px; min-width: 24px; min-height: 24px; font-size: 12px; transition: background-color 160ms cubic-bezier(0.22, 0.8, 0.24, 1), border-color 160ms cubic-bezier(0.22, 0.8, 0.24, 1); }
button:hover { background-color: #292B31; color: #ECECF0; }
button:hover label { color: #ECECF0; }
button:checked, button:active { background-color: #1D2E49; color: #8AB4FF; }
button:checked label, button:active label { color: #8AB4FF; }
button.action-pinned, button.action-pinned image { color: #4C8DFF; }
button.action-delete:hover { background-color: #3D2124; color: #FF7070; }
button.secondary-btn { border: 1px solid #3A3E4A; background-color: #222328; border-radius: 8px; padding: 4px 10px; min-height: 24px; color: #ECECF0; }
button.secondary-btn label { color: #ECECF0; font-weight: 500; }
button.secondary-btn:hover { background-color: #2E3139; }
button.suggested-action, button.suggested-action label { background-color: #4C8DFF; background-image: none; color: #FFFFFF; border-color: #4C8DFF; font-weight: 600; padding: 4px 12px; }
button.suggested-action:hover { background-color: #3B7BE8; }
button.paired-btn, button.paired-btn label { background-color: #16A34A; border-color: #16A34A; color: #FFFFFF; }
switch { background-color: #363A45; background-image: none; color: transparent; font-size: 0; border-radius: 99px; min-width: 38px; min-height: 20px; border: none; }
switch:checked { background-color: #4C8DFF; }
switch slider { background-color: #ECECF0; background-image: none; border-radius: 99px; min-width: 16px; min-height: 16px; margin: 2px; box-shadow: 0 1px 2px rgba(0, 0, 0, 0.45); }
combobox button, combobox button label { color: #ECECF0; background-color: #121315; background-image: none; border-color: #2C2E34; border-radius: 8px; padding: 3px 8px; }
spinbutton { background-color: #121315; color: #ECECF0; border: 1px solid #2C2E34; border-radius: 8px; }
spinbutton entry { background-color: #121315; color: #ECECF0; border: none; min-height: 22px; padding: 2px 6px; }
spinbutton button { border: none; border-left: 1px solid #2C2E34; border-radius: 0; padding: 2px 6px; min-width: 20px; color: #8A8C95; }
menu { background-color: #222328; border: 1px solid #3D4049; border-radius: 9px; }
menuitem { color: #ECECF0; padding: 5px 10px; }
menuitem:hover { background-color: #1E2A3F; }
scrollbar, scrollbar trough { background-color: transparent; }
scrollbar slider { min-width: 5px; min-height: 24px; border-radius: 99px; background-color: #383C47; }
scrollbar slider:hover { background-color: #4B505E; }
dialog, messagedialog { background-color: #1C1D21; color: #ECECF0; }
dialog label, messagedialog label { color: #ECECF0; }
separator { background-color: #282B31; min-height: 1px; }
.shortcut-cmd { font-family: monospace; font-size: 12px; font-weight: 600; color: #ECECF0; background-color: #121315; border: 1px solid #2C2E34; border-radius: 8px; padding: 4px 10px; }
.picker-grid { background-color: transparent; padding: 8px 6px 10px; }
button.picker-tile { background-color: #222328; background-image: linear-gradient(to bottom, #26272C, #1F2025); border: 1px solid #2F3239; border-radius: 9px; min-width: 38px; min-height: 38px; padding: 2px; box-shadow: inset 0 1px 0 rgba(255, 255, 255, 0.04); }
button.picker-tile:hover { background-color: #1C2940; border-color: #4C8DFF; }
button.picker-emoji label { font-size: 19px; color: #ECECF0; }
button.picker-symbol label { font-size: 17px; color: #ECECF0; }
"#;

fn clamp_u8(v: f64) -> u8 {
    v.round().clamp(0.0, 255.0) as u8
}

fn hex_rgb((r, g, b): (u8, u8, u8)) -> String {
    format!("#{r:02X}{g:02X}{b:02X}")
}

fn mix_rgb((r1, g1, b1): (u8, u8, u8), (r2, g2, b2): (u8, u8, u8), t: f64) -> (u8, u8, u8) {
    let inv = 1.0 - t;
    (
        clamp_u8(r1 as f64 * inv + r2 as f64 * t),
        clamp_u8(g1 as f64 * inv + g2 as f64 * t),
        clamp_u8(b1 as f64 * inv + b2 as f64 * t),
    )
}

fn relative_luminance((r, g, b): (u8, u8, u8)) -> f64 {
    0.2126 * (r as f64 / 255.0) + 0.7152 * (g as f64 / 255.0) + 0.0722 * (b as f64 / 255.0)
}

fn detect_system_accent() -> Option<(u8, u8, u8)> {
    // Probe GTK's active theme colors (never overridden by our CSS) so Ubuntu/Mint/Adwaita/KDE accents apply.
    let probe = gtk::Button::new();
    let ctx = probe.style_context();
    for name in ["accent_bg_color", "accent_color", "theme_selected_bg_color"] {
        if let Some(rgba) = ctx.lookup_color(name) {
            if rgba.alpha() < 0.5 {
                continue;
            }
            let r = rgba.red();
            let g = rgba.green();
            let b = rgba.blue();
            let max = r.max(g).max(b);
            let min = r.min(g).min(b);
            // Skip near-monochrome grays so accent elements stay crisp and distinguishable.
            if max - min >= 0.08 {
                return Some((clamp_u8(r * 255.0), clamp_u8(g * 255.0), clamp_u8(b * 255.0)));
            }
        }
    }
    None
}

fn render_theme_css(dark: bool) -> String {
    let default_accent = if dark {
        (0x3B, 0x82, 0xF6)
    } else {
        (0x1A, 0x73, 0xE8)
    };
    let accent = detect_system_accent().unwrap_or(default_accent);
    let accent_hover = mix_rgb(accent, (0, 0, 0), 0.14);
    let accent_fg = if relative_luminance(accent) > 0.65 {
        "#181A1F"
    } else {
        "#FFFFFF"
    };
    let accent_text = if dark {
        mix_rgb(accent, (255, 255, 255), 0.42)
    } else {
        mix_rgb(accent, (0, 0, 0), 0.22)
    };
    let accent_soft = if dark {
        hex_rgb(mix_rgb((0x18, 0x19, 0x1D), accent, 0.20))
    } else {
        hex_rgb(mix_rgb((0xFF, 0xFF, 0xFF), accent, 0.12))
    };
    let accent_soft_pin = if dark {
        hex_rgb(mix_rgb((0x18, 0x19, 0x1D), accent, 0.10))
    } else {
        hex_rgb(mix_rgb((0xFF, 0xFF, 0xFF), accent, 0.06))
    };
    let accent_border = if dark {
        hex_rgb(mix_rgb((0x2D, 0x30, 0x38), accent, 0.52))
    } else {
        hex_rgb(mix_rgb((0xD4, 0xD7, 0xDF), accent, 0.48))
    };
    let template = if dark { DARK_CSS } else { LIGHT_CSS };
    template
        .replace("{{ACCENT_HOVER}}", &hex_rgb(accent_hover))
        .replace("{{ACCENT_SOFT_PIN}}", &accent_soft_pin)
        .replace("{{ACCENT_BORDER}}", &accent_border)
        .replace("{{ACCENT_SOFT}}", &accent_soft)
        .replace("{{ACCENT_TEXT}}", &hex_rgb(accent_text))
        .replace("{{ACCENT_FG}}", accent_fg)
        .replace("{{ACCENT}}", &hex_rgb(accent))
}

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
    let css = render_theme_css(dark);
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
