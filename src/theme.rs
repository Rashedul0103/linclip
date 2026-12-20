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
.mintclip-header { padding: 0; background: #EFEFF2; border-bottom: 1px solid #E5E7EC; border-top-left-radius: 11px; border-top-right-radius: 11px; }
.top-bar { padding: 8px 10px 4px; background: transparent; }
.mintclip-settings-header { padding: 9px 13px; background: #EFEFF2; border-bottom: 1px solid #E5E7EC; border-top-left-radius: 11px; border-top-right-radius: 11px; }
.mintclip-title { color: #181A1F; font-size: 16px; font-weight: 700; }
.mintclip-subtitle { color: #646A78; font-size: 12px; }
entry.mintclip-search { background: #FFFFFF; color: #181A1F; border: 1px solid #D4D7DF; border-radius: 8px; padding: 3px 9px; min-height: 24px; font-size: 12.5px; }
entry.mintclip-search:focus { border-color: {{ACCENT}}; }
entry.mintclip-input { background: #FFFFFF; color: #181A1F; border: 1px solid #D4D7DF; border-radius: 8px; padding: 5px 10px; min-height: 24px; font-size: 12px; }
entry.mintclip-input:focus { border-color: {{ACCENT}}; }
.filter-track { background: #E4E6EB; border-radius: 8px; padding: 2px; }
button.filter-tab { background-image: none; background-color: transparent; border: none; border-radius: 6px; padding: 3px 10px; min-width: 0; min-height: 20px; font-size: 11.5px; font-weight: 500; color: #646A78; }
button.filter-tab:hover { background-color: rgba(0, 0, 0, 0.04); color: #181A1F; }
button.filter-tab:checked { background-color: #FFFFFF; color: #181A1F; font-weight: 600; box-shadow: 0 1px 2px rgba(0, 0, 0, 0.08); }
.filter-strip { padding: 0; }
button.filter-chip { background-image: none; background-color: transparent; border: none; border-bottom: 2px solid transparent; border-radius: 0; padding: 2px 6px 3px; min-width: 0; min-height: 19px; font-size: 11.5px; font-weight: 500; color: #646A78; }
button.filter-chip label { color: #646A78; }
button.filter-chip:hover { background-color: transparent; }
button.filter-chip:hover label { color: #181A1F; }
button.filter-chip:checked, button.filter-chip:active { background-color: transparent; border-bottom-color: {{ACCENT}}; font-weight: 600; }
button.filter-chip:checked label, button.filter-chip:active label { color: {{ACCENT_TEXT}}; }
.pause-banner { background: #FEF7E0; color: #9A6700; border-bottom: 1px solid #FDE293; padding: 6px 14px; font-size: 11px; font-weight: 600; }
.pause-banner label { color: #9A6700; font-size: 11px; font-weight: 600; }
.pause-banner button, .pause-banner button label { color: #9A6700; font-size: 11px; font-weight: 700; text-decoration: underline; }
list.mintclip-list { background: #F5F6F8; padding: 6px 6px 10px; }
.group-header { padding: 6px 6px 3px; }
.group-header-label { color: #646A78; font-size: 10px; font-weight: 700; letter-spacing: 0.7px; }
row.mintclip-row { background: #FFFFFF; border: 1px solid #E2E4E9; border-radius: 9px; margin: 2px 0; padding: 7px 10px; box-shadow: 0 1px 2px rgba(15, 23, 42, 0.04); }
row.mintclip-row:hover { background: #FAFBFD; border-color: #C8CDD6; }
row.mintclip-row-pinned { background: {{ACCENT_SOFT_PIN}}; border-color: {{ACCENT_BORDER}}; border-left-width: 3px; border-left-color: {{ACCENT}}; }
row.mintclip-row:selected { background: {{ACCENT_SOFT}}; border-color: {{ACCENT_BORDER}}; border-left-width: 3px; border-left-color: {{ACCENT}}; color: #181A1F; }
.clip-text { font-size: 12.5px; color: #181A1F; }
.hex-code { font-family: monospace; font-size: 13px; font-weight: 600; color: #181A1F; }
.quick-num { background: #EFEFF2; color: #181A1F; border: 1px solid #CFD4DE; border-radius: 6px; min-width: 22px; min-height: 22px; padding: 0 5px; font-size: 11px; font-weight: 700; }
.badge-pin, .badge-phone { background: {{ACCENT_SOFT}}; color: {{ACCENT_TEXT}}; border-radius: 99px; padding: 1px 7px; font-size: 10px; font-weight: 700; }
.badge-muted { background: #EFEFF2; color: #646A78; border-radius: 99px; padding: 1px 7px; font-size: 10px; font-weight: 700; }
.badge-tag { background: #E6F4EA; color: #137333; border: 1px solid #CEEAD6; border-radius: 99px; padding: 1px 7px; font-size: 10px; font-weight: 700; }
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
button:checked, button:active { background-color: {{ACCENT_SOFT}}; color: {{ACCENT_TEXT}}; }
button:checked label, button:active label { color: {{ACCENT_TEXT}}; }
button.header-icon-btn, button.footer-icon-btn { background-image: none; background-color: transparent; border: 1px solid transparent; border-radius: 8px; padding: 3px 5px; min-width: 24px; min-height: 24px; color: #4A505C; }
button.header-icon-btn image, button.footer-icon-btn image { color: #4A505C; }
button.header-icon-btn:hover, button.footer-icon-btn:hover { background-color: #E3E6EC; color: #181A1F; }
button.header-icon-btn:hover image, button.footer-icon-btn:hover image { color: #181A1F; }
button.header-icon-btn:checked, button.header-icon-btn:active { background-color: {{ACCENT_SOFT}}; color: {{ACCENT_TEXT}}; }
button.header-icon-btn:checked image, button.header-icon-btn:active image { color: {{ACCENT_TEXT}}; }
button.action-pinned, button.action-pinned image, button.star-btn.action-pinned, button.star-btn.action-pinned image { color: {{ACCENT}}; }
button.action-delete:hover { background-color: #FCE8E6; color: #D93025; }
button.secondary-btn { border: 1px solid #D4D7DF; background-color: transparent; border-radius: 8px; padding: 4px 10px; min-height: 24px; color: #181A1F; }
button.secondary-btn label { color: #181A1F; font-weight: 500; }
button.secondary-btn:hover { background-color: #E3E6EC; }
button.suggested-action, button.suggested-action label { background-image: none; background-color: {{ACCENT}}; color: {{ACCENT_FG}}; border-color: {{ACCENT}}; font-weight: 600; padding: 4px 12px; }
button.suggested-action:hover { background-color: {{ACCENT_HOVER}}; }
button.paired-btn, button.paired-btn label { background-color: #1E8E3E; border-color: #1E8E3E; color: #FFFFFF; }
switch { background-image: none; background-color: #CBD0DA; color: transparent; font-size: 0; border-radius: 99px; min-width: 38px; min-height: 20px; border: none; }
switch:checked { background-color: {{ACCENT}}; }
switch slider { background-image: none; background-color: #FFFFFF; border-radius: 99px; min-width: 16px; min-height: 16px; margin: 2px; box-shadow: 0 1px 2px rgba(0, 0, 0, 0.25); }
combobox button, combobox button label { color: #181A1F; background-image: none; background-color: #FFFFFF; border-color: #D4D7DF; border-radius: 7px; padding: 3px 8px; }
spinbutton { background-color: #FFFFFF; color: #181A1F; border: 1px solid #D4D7DF; border-radius: 7px; }
spinbutton entry { background: transparent; color: #181A1F; border: none; min-height: 22px; padding: 2px 6px; }
spinbutton button { border: none; border-left: 1px solid #E5E7EC; border-radius: 0; padding: 2px 6px; min-width: 20px; }
menu { background-color: #FFFFFF; border: 1px solid #D4D7DF; }
menuitem { color: #181A1F; padding: 6px 10px; }
menuitem:hover { background-color: {{ACCENT_SOFT}}; }
scrollbar slider { min-width: 5px; min-height: 24px; border-radius: 99px; background-color: rgba(100, 106, 120, 0.35); }
scrollbar slider:hover { background-color: rgba(100, 106, 120, 0.58); }
separator { background-color: #E5E7EC; min-height: 1px; }
.shortcut-cmd { font-family: monospace; font-size: 12px; font-weight: 600; color: #181A1F; background: #EFEFF2; border: 1px solid #D4D7DF; border-radius: 7px; padding: 4px 10px; }
.picker-grid { background: #F5F6F8; padding: 8px 6px 10px; }
button.picker-tile { background: #FFFFFF; border: 1px solid #E2E4E9; border-radius: 8px; min-width: 40px; min-height: 40px; padding: 2px; }
button.picker-tile:hover { background: {{ACCENT_SOFT}}; border-color: {{ACCENT_BORDER}}; }
button.picker-emoji label { font-size: 20px; color: #181A1F; }
button.picker-symbol label { font-size: 18px; color: #181A1F; }
scrolledwindow { border: 0; }
"#;

const DARK_CSS: &str = r#"
@keyframes dot-pulse {
    0%   { box-shadow: 0 0 0 3px rgba(52, 211, 153, 0.16), 0 0 10px #34d399; }
    50%  { box-shadow: 0 0 0 5px rgba(52, 211, 153, 0.05), 0 0 14px #34d399; }
    100% { box-shadow: 0 0 0 3px rgba(52, 211, 153, 0.16), 0 0 10px #34d399; }
}
window.mintclip-popup {
    font-family: "Inter", "SF Pro Text", "Segoe UI", "Cantarell", sans-serif;
    background-image: linear-gradient(180deg, #1d1e21, #151618);
    background-color: #151618;
    color: #ececf0;
    border: 1px solid rgba(255, 255, 255, 0.11);
    border-radius: 20px;
    box-shadow: inset 0 1px 0 rgba(255, 255, 255, 0.05);
}
*:focus { outline: 2px solid #4c8dff; outline-offset: 2px; }
.mintclip-header { padding: 0; background: transparent; border: none; }
.top-bar { padding: 12px 14px 10px; background: transparent; }
.mintclip-settings-header { padding: 12px 14px 10px; background: transparent; border-bottom: 1px solid rgba(255, 255, 255, 0.06); }
.mintclip-title { color: #ececf0; font-size: 15px; font-weight: 600; }
.mintclip-subtitle { color: #8a8c95; font-size: 12.5px; }
entry.mintclip-search {
    background-image: linear-gradient(180deg, #0f1012, #141517);
    background-color: #121315;
    color: #ececf0;
    border: 1px solid rgba(255, 255, 255, 0.07);
    border-radius: 10px;
    padding: 6px 11px;
    min-height: 24px;
    font-size: 13px;
    box-shadow: inset 0 1px 2px rgba(0, 0, 0, 0.6), 0 1px 0 rgba(255, 255, 255, 0.03);
    transition: border-color 200ms cubic-bezier(0.22, 0.8, 0.24, 1);
}
entry.mintclip-search:focus { border-color: rgba(76, 141, 255, 0.50); outline: 2px solid #4c8dff; outline-offset: 1px; }
entry.mintclip-input {
    background-color: #121315;
    color: #ececf0;
    border: 1px solid rgba(255, 255, 255, 0.07);
    border-radius: 9px;
    padding: 5px 10px;
    min-height: 24px;
    font-size: 12.5px;
    transition: border-color 200ms cubic-bezier(0.22, 0.8, 0.24, 1);
}
entry.mintclip-input:focus { border-color: rgba(76, 141, 255, 0.50); }
.filter-track {
    background-image: linear-gradient(180deg, #0f1012, #141517);
    background-color: #121315;
    border: 1px solid rgba(255, 255, 255, 0.07);
    border-radius: 12px;
    padding: 3px;
    box-shadow: inset 0 1px 2px rgba(0, 0, 0, 0.6), 0 1px 0 rgba(255, 255, 255, 0.03);
}
button.filter-tab {
    background-image: none;
    background-color: transparent;
    border: none;
    border-radius: 9px;
    padding: 7px 14px;
    min-width: 0;
    min-height: 0;
    font-size: 13px;
    font-weight: 500;
    letter-spacing: 0.07px;
    color: #8a8c95;
    transition: color 200ms cubic-bezier(0.22, 0.8, 0.24, 1), background-color 250ms cubic-bezier(0.22, 0.8, 0.24, 1), box-shadow 250ms cubic-bezier(0.22, 0.8, 0.24, 1);
}
button.filter-tab label { color: #8a8c95; font-size: 13px; font-weight: 500; }
button.filter-tab:hover { background-color: transparent; color: #ececf0; }
button.filter-tab:hover label { color: #ececf0; }
button.filter-tab:checked {
    background-image: linear-gradient(180deg, #3d3f45, #2c2e33);
    background-color: #34363c;
    color: #ffffff;
    font-weight: 500;
    box-shadow: inset 0 1px 0 rgba(255, 255, 255, 0.12), 0 6px 12px -6px rgba(0, 0, 0, 0.75), 0 0 0 1px rgba(255, 255, 255, 0.06);
}
button.filter-tab:checked label { color: #ffffff; font-weight: 500; }
button.header-icon-btn {
    background-image: none;
    background-color: transparent;
    border: none;
    border-radius: 10px;
    padding: 0;
    min-width: 36px;
    min-height: 36px;
    color: #8a8c95;
    transition: background-color 200ms cubic-bezier(0.22, 0.8, 0.24, 1), color 200ms cubic-bezier(0.22, 0.8, 0.24, 1), border-color 200ms cubic-bezier(0.22, 0.8, 0.24, 1), box-shadow 250ms cubic-bezier(0.22, 0.8, 0.24, 1);
}
button.header-icon-btn image { color: #8a8c95; }
button.header-icon-btn:hover { background-color: rgba(255, 255, 255, 0.06); color: #ececf0; }
button.header-icon-btn:hover image { color: #ececf0; }
button.header-icon-btn:checked {
    background-image: linear-gradient(180deg, rgba(76, 141, 255, 0.20), rgba(76, 141, 255, 0.09));
    background-color: rgba(76, 141, 255, 0.14);
    color: #4c8dff;
    box-shadow: inset 0 1px 0 rgba(255, 255, 255, 0.08), 0 0 0 1px rgba(76, 141, 255, 0.38), 0 6px 16px -6px rgba(76, 141, 255, 0.55);
}
button.header-icon-btn:checked image { color: #4c8dff; }
.filter-strip { padding: 0 8px; border-bottom: 1px solid rgba(255, 255, 255, 0.06); background: transparent; }
button.filter-chip {
    background-image: none;
    background-color: transparent;
    border: none;
    border-radius: 0;
    padding: 12px 0 13px;
    min-width: 0;
    min-height: 0;
    font-size: 13px;
    font-weight: 500;
    letter-spacing: 0.13px;
    color: #8a8c95;
    transition: color 250ms cubic-bezier(0.22, 0.8, 0.24, 1), box-shadow 250ms cubic-bezier(0.22, 0.8, 0.24, 1);
}
button.filter-chip label { color: #8a8c95; font-size: 13px; font-weight: 500; }
button.filter-chip:hover { background-color: transparent; color: #ececf0; }
button.filter-chip:hover label { color: #ececf0; }
button.filter-chip:checked, button.filter-chip:active {
    background-image: linear-gradient(90deg, transparent, #4c8dff 28%, #8ab4ff 50%, #4c8dff 72%, transparent);
    background-color: transparent;
    background-size: 48% 2px;
    background-position: 50% 100%;
    background-repeat: no-repeat;
    color: #ececf0;
    box-shadow: 0 2px 10px -4px rgba(76, 141, 255, 0.5);
}
button.filter-chip:checked label, button.filter-chip:active label { color: #ececf0; font-weight: 500; }
.pause-banner { background: #2a2417; color: #fcd34d; border-bottom: 1px solid #4a3e20; padding: 6px 14px; font-size: 11.5px; font-weight: 500; }
.pause-banner label { color: #fcd34d; font-size: 11.5px; font-weight: 500; }
.pause-banner button, .pause-banner button label { color: #fcd34d; font-size: 11.5px; font-weight: 600; text-decoration: underline; }
scrolledwindow, viewport { background: transparent; border: 0; }
list.mintclip-list { background: transparent; padding: 12px 12px 2px; }
.group-header { padding: 4px 4px 6px; background: transparent; }
.group-header-label { color: #8a8c95; font-size: 10.5px; font-weight: 600; letter-spacing: 0.7px; }
row.mintclip-row {
    background-image: linear-gradient(180deg, rgba(255, 255, 255, 0.04), rgba(255, 255, 255, 0.02));
    background-color: rgba(255, 255, 255, 0.03);
    border: 1px solid rgba(255, 255, 255, 0.07);
    border-radius: 15px;
    margin: 0 0 10px 0;
    padding: 9px;
    min-height: 56px;
    box-shadow: inset 0 1px 0 rgba(255, 255, 255, 0.04), 0 1px 2px rgba(0, 0, 0, 0.25);
    transition: background-color 250ms cubic-bezier(0.22, 0.8, 0.24, 1), border-color 250ms cubic-bezier(0.22, 0.8, 0.24, 1), box-shadow 300ms cubic-bezier(0.22, 0.8, 0.24, 1);
}
row.mintclip-row:hover {
    background-image: none;
    background-color: rgba(255, 255, 255, 0.055);
    border-color: rgba(255, 255, 255, 0.13);
    box-shadow: inset 0 1px 0 rgba(255, 255, 255, 0.06), 0 12px 24px -14px rgba(0, 0, 0, 0.75);
}
row.mintclip-row-pinned {
    background-image: linear-gradient(180deg, rgba(255, 255, 255, 0.05), rgba(76, 141, 255, 0.03));
    border: 1px solid rgba(76, 141, 255, 0.26);
}
row.mintclip-row:selected, row.mintclip-row:selected:hover {
    background-image: linear-gradient(180deg, #8ab4ff, #4c8dff), linear-gradient(180deg, rgba(76, 141, 255, 0.16), rgba(76, 141, 255, 0.07));
    background-position: 0 50%, 0 0;
    background-size: 3px 60%, auto;
    background-repeat: no-repeat, no-repeat;
    background-color: rgba(76, 141, 255, 0.14);
    border: 1px solid rgba(76, 141, 255, 0.50);
    color: #ececf0;
    box-shadow: inset 0 1px 0 rgba(255, 255, 255, 0.08), 0 0 0 1px rgba(76, 141, 255, 0.14), 0 0 10px rgba(76, 141, 255, 0.35), 0 18px 36px -18px rgba(76, 141, 255, 0.55);
}
.clip-thumb {
    border-radius: 11px;
    box-shadow: 0 0 0 1px rgba(255, 255, 255, 0.09), 0 8px 16px -6px rgba(0, 0, 0, 0.65);
}
.clip-text { font-size: 13px; color: #ececf0; }
.hex-code { font-family: monospace; font-size: 13px; font-weight: 600; color: #ececf0; }
.quick-num { background: #121315; color: #ececf0; border: 1px solid rgba(255, 255, 255, 0.13); border-radius: 6px; min-width: 22px; min-height: 22px; padding: 0 5px; font-size: 11px; font-weight: 600; }
.badge-pin, .badge-phone { background: rgba(76, 141, 255, 0.14); color: #8ab4ff; border-radius: 99px; padding: 1px 7px; font-size: 10px; font-weight: 600; }
.badge-muted { background: rgba(255, 255, 255, 0.055); color: #8a8c95; border-radius: 99px; padding: 1px 7px; font-size: 10px; font-weight: 600; }
.badge-tag { background: rgba(52, 211, 153, 0.16); color: #34d399; border: 1px solid rgba(52, 211, 153, 0.34); border-radius: 99px; padding: 1px 7px; font-size: 10px; font-weight: 600; }
.float-actions {
    background-image: linear-gradient(180deg, rgba(42, 43, 48, 0.96), rgba(30, 31, 35, 0.96));
    background-color: rgba(33, 34, 38, 0.94);
    border: 1px solid rgba(255, 255, 255, 0.13);
    border-radius: 13px;
    padding: 4px;
    box-shadow: 0 14px 28px -10px rgba(0, 0, 0, 0.8), 0 0 0 0.5px rgba(0, 0, 0, 0.5), inset 0 1px 0 rgba(255, 255, 255, 0.08);
}
.float-actions button {
    background-image: none;
    background-color: transparent;
    border: none;
    border-radius: 8px;
    padding: 0;
    min-width: 34px;
    min-height: 34px;
    color: #8a8c95;
    transition: background-color 150ms cubic-bezier(0.22, 0.8, 0.24, 1), color 150ms cubic-bezier(0.22, 0.8, 0.24, 1);
}
.float-actions button image { color: #8a8c95; }
.float-actions button:hover { background-color: rgba(255, 255, 255, 0.055); color: #ececf0; }
.float-actions button:hover image { color: #ececf0; }
.float-actions button.star-btn.action-pinned, .float-actions button.star-btn.action-pinned image { color: #f5c451; }
.float-actions button.action-delete:hover { background-color: rgba(255, 92, 92, 0.15); color: #ff7070; }
.float-actions button.action-delete:hover image { color: #ff7070; }
.section-label { color: #8a8c95; font-size: 11px; font-weight: 600; letter-spacing: 0.6px; }
.settings-card { background: rgba(255, 255, 255, 0.03); border: 1px solid rgba(255, 255, 255, 0.07); border-radius: 13px; padding: 2px 0; }
.setting-title { color: #ececf0; font-size: 13px; font-weight: 500; }
.setting-desc { color: #8a8c95; font-size: 11.5px; }
.field-label { color: #8a8c95; font-size: 11px; font-weight: 600; }
.error-text { color: #ff7070; font-size: 11px; font-weight: 500; }
.status-bar {
    min-height: 48px;
    padding: 0 10px 0 16px;
    background-image: linear-gradient(180deg, rgba(255, 255, 255, 0.015), rgba(0, 0, 0, 0.22));
    background-color: rgba(0, 0, 0, 0.18);
    border-top: 1px solid rgba(255, 255, 255, 0.06);
    border-bottom-left-radius: 19px;
    border-bottom-right-radius: 19px;
    font-size: 11.5px;
    letter-spacing: 0.115px;
    color: #8a8c95;
}
.status-bar label { color: #8a8c95; font-size: 11.5px; letter-spacing: 0.115px; }
.status-dot { min-width: 7px; min-height: 7px; border-radius: 99px; }
.dot-idle { background-color: #8a8c95; }
.dot-paired {
    background-color: #34d399;
    box-shadow: 0 0 0 3px rgba(52, 211, 153, 0.16), 0 0 10px #34d399;
    animation: dot-pulse 2.6s ease-in-out infinite;
}
.dot-error { background-color: #ff7070; }
button.footer-icon-btn {
    background-image: none;
    background-color: transparent;
    border: none;
    border-radius: 10px;
    padding: 0;
    min-width: 32px;
    min-height: 32px;
    color: #8a8c95;
    transition: background-color 200ms cubic-bezier(0.22, 0.8, 0.24, 1), color 200ms cubic-bezier(0.22, 0.8, 0.24, 1), border-color 200ms cubic-bezier(0.22, 0.8, 0.24, 1);
}
button.footer-icon-btn image { color: #8a8c95; }
button.footer-icon-btn:hover { background-color: rgba(255, 255, 255, 0.06); color: #ececf0; }
button.footer-icon-btn:hover image { color: #ececf0; }
button, button label { color: #8a8c95; }
button { background-image: none; background-color: transparent; border: 1px solid transparent; border-radius: 10px; padding: 3px 5px; min-width: 24px; min-height: 24px; font-size: 12px; transition: background-color 180ms cubic-bezier(0.22, 0.8, 0.24, 1), color 180ms cubic-bezier(0.22, 0.8, 0.24, 1), border-color 180ms cubic-bezier(0.22, 0.8, 0.24, 1), box-shadow 220ms cubic-bezier(0.22, 0.8, 0.24, 1); }
button:hover { background-color: rgba(255, 255, 255, 0.055); color: #ececf0; }
button:hover label { color: #ececf0; }
button:checked, button:active { background-color: rgba(76, 141, 255, 0.14); color: #8ab4ff; }
button:checked label, button:active label { color: #8ab4ff; }
button.action-pinned, button.action-pinned image { color: #4c8dff; }
button.action-delete:hover { background-color: rgba(255, 92, 92, 0.15); color: #ff7070; }
button.secondary-btn { border: 1px solid rgba(255, 255, 255, 0.13); background-color: transparent; border-radius: 9px; padding: 4px 10px; min-height: 24px; color: #ececf0; }
button.secondary-btn label { color: #ececf0; font-weight: 500; }
button.secondary-btn:hover { background-color: rgba(255, 255, 255, 0.055); }
button.suggested-action, button.suggested-action label { background-image: none; background-color: #4c8dff; color: #ffffff; border-color: #4c8dff; font-weight: 600; padding: 4px 12px; }
button.suggested-action:hover { background-color: #3b7be8; }
button.paired-btn, button.paired-btn label { background-color: #16a34a; border-color: #16a34a; color: #ffffff; }
switch { background-image: none; background-color: rgba(255, 255, 255, 0.14); color: transparent; font-size: 0; border-radius: 99px; min-width: 38px; min-height: 20px; border: none; }
switch:checked { background-color: #4c8dff; }
switch slider { background-image: none; background-color: #ececf0; border-radius: 99px; min-width: 16px; min-height: 16px; margin: 2px; box-shadow: 0 1px 2px rgba(0, 0, 0, 0.35); }
combobox button, combobox button label { color: #ececf0; background-image: none; background-color: #121315; border-color: rgba(255, 255, 255, 0.07); border-radius: 8px; padding: 3px 8px; }
spinbutton { background-color: #121315; color: #ececf0; border: 1px solid rgba(255, 255, 255, 0.07); border-radius: 8px; }
spinbutton entry { background: transparent; color: #ececf0; border: none; min-height: 22px; padding: 2px 6px; }
spinbutton button { border: none; border-left: 1px solid rgba(255, 255, 255, 0.07); border-radius: 0; padding: 2px 6px; min-width: 20px; color: #8a8c95; }
menu { background-color: #1e1f23; border: 1px solid rgba(255, 255, 255, 0.13); border-radius: 10px; }
menuitem { color: #ececf0; padding: 6px 10px; }
menuitem:hover { background-color: rgba(76, 141, 255, 0.14); }
scrollbar, scrollbar trough { background-color: transparent; }
scrollbar slider { min-width: 5px; min-height: 24px; border-radius: 99px; background-color: rgba(255, 255, 255, 0.13); }
scrollbar slider:hover { background-color: rgba(255, 255, 255, 0.22); }
dialog, messagedialog { background-color: #1d1e21; color: #ececf0; }
dialog label, messagedialog label { color: #ececf0; }
separator { background-color: rgba(255, 255, 255, 0.06); min-height: 1px; }
.shortcut-cmd { font-family: monospace; font-size: 12px; font-weight: 600; color: #ececf0; background: #121315; border: 1px solid rgba(255, 255, 255, 0.07); border-radius: 8px; padding: 4px 10px; }
.picker-grid { background: transparent; padding: 12px; }
button.picker-tile { background: rgba(255, 255, 255, 0.03); border: 1px solid rgba(255, 255, 255, 0.07); border-radius: 10px; min-width: 40px; min-height: 40px; padding: 2px; }
button.picker-tile:hover { background: rgba(76, 141, 255, 0.14); border-color: rgba(76, 141, 255, 0.50); }
button.picker-emoji label { font-size: 20px; color: #ececf0; }
button.picker-symbol label { font-size: 18px; color: #ececf0; }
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
    let (ar, ag, ab) = accent;
    let accent_soft = if dark {
        format!("rgba({ar}, {ag}, {ab}, 0.22)")
    } else {
        format!("rgba({ar}, {ag}, {ab}, 0.12)")
    };
    let accent_soft_pin = if dark {
        format!("rgba({ar}, {ag}, {ab}, 0.09)")
    } else {
        format!("rgba({ar}, {ag}, {ab}, 0.05)")
    };
    let accent_border = if dark {
        format!("rgba({ar}, {ag}, {ab}, 0.52)")
    } else {
        format!("rgba({ar}, {ag}, {ab}, 0.45)")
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
