//! Custom 24x24 thin-line SVG icons copied from `clipboard-neutral-v5.html`.
//!
//! Icon paths are Lucide-style icons licensed under the ISC License:
//! Copyright (c) for portions of Lucide are held by Cole Bemis 2013-2022 as part of Feather (MIT).
//! All other copyright (c) for Lucide are held by Lucide Contributors 2022.
//! Permission to use, copy, modify, and/or distribute this software for any purpose with or
//! without fee is hereby granted, provided that the above copyright notice and this permission
//! notice appear in all copies.

use std::cell::Cell;
use std::rc::Rc;

use gdk::prelude::GdkPixbufExt;
use gdk_pixbuf::prelude::PixbufLoaderExt;
use gdk_pixbuf::PixbufLoader;
use gtk::prelude::*;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Icon {
    Search,
    Pin,
    Pause,
    Play,
    Clear,
    Settings,
    Star,
    StarFilled,
    Phone,
    Trash,
    Power,
    ArrowLeft,
    Ellipsis,
}

impl Icon {
    fn body(self) -> &'static str {
        match self {
            Icon::Search => {
                r#"<circle cx="11" cy="11" r="7"/><path d="m20 20-3.5-3.5"/>"#
            }
            Icon::Pin => {
                r#"<path d="M12 17v5"/><path d="M9 10.76a2 2 0 0 1-1.11 1.79l-1.78.9A2 2 0 0 0 5 15.24V16a1 1 0 0 0 1 1h12a1 1 0 0 0 1-1v-.76a2 2 0 0 0-1.11-1.79l-1.78-.9A2 2 0 0 1 15 10.76V7a1 1 0 0 1 1-1 2 2 0 0 0 0-4H8a2 2 0 0 0 0 4 1 1 0 0 1 1 1z"/>"#
            }
            Icon::Pause => {
                r#"<rect x="6.5" y="4.5" width="3.5" height="15" rx="1"/><rect x="14" y="4.5" width="3.5" height="15" rx="1"/>"#
            }
            Icon::Play => {
                r#"<polygon points="6 3 20 12 6 21 6 3"/>"#
            }
            Icon::Clear => {
                r#"<path d="M20 5H9l-7 7 7 7h11a2 2 0 0 0 2-2V7a2 2 0 0 0-2-2Z"/><path d="m18 9-6 6"/><path d="m12 9 6 6"/>"#
            }
            Icon::Settings => {
                r#"<path d="M12.22 2h-.44a2 2 0 0 0-2 2v.18a2 2 0 0 1-1 1.73l-.43.25a2 2 0 0 1-2 0l-.15-.08a2 2 0 0 0-2.73.73l-.22.38a2 2 0 0 0 .73 2.73l.15.1a2 2 0 0 1 1 1.72v.51a2 2 0 0 1-1 1.74l-.15.09a2 2 0 0 0-.73 2.73l.22.38a2 2 0 0 0 2.73.73l.15-.08a2 2 0 0 1 2 0l.43.25a2 2 0 0 1 1 1.73V20a2 2 0 0 0 2 2h.44a2 2 0 0 0 2-2v-.18a2 2 0 0 1 1-1.73l.43-.25a2 2 0 0 1 2 0l.15.08a2 2 0 0 0 2.73-.73l.22-.39a2 2 0 0 0-.73-2.73l-.15-.08a2 2 0 0 1-1-1.74v-.5a2 2 0 0 1 1-1.74l.15-.09a2 2 0 0 0 .73-2.73l-.22-.38a2 2 0 0 0-2.73-.73l-.15.08a2 2 0 0 1-2 0l-.43-.25a2 2 0 0 1-1-1.73V4a2 2 0 0 0-2-2z"/><circle cx="12" cy="12" r="3"/>"#
            }
            Icon::Star | Icon::StarFilled => {
                r#"<polygon points="12 2 15.09 8.26 22 9.27 17 14.14 18.18 21.02 12 17.77 5.82 21.02 7 14.14 2 9.27 8.91 8.26 12 2"/>"#
            }
            Icon::Phone => {
                r#"<rect width="14" height="20" x="5" y="2" rx="2"/><path d="M12 18h.01"/>"#
            }
            Icon::Trash => {
                r#"<path d="M3 6h18"/><path d="M19 6v14c0 1-1 2-2 2H7c-1 0-2-1-2-2V6"/><path d="M8 6V4c0-1 1-2 2-2h4c1 0 2 1 2 2v2"/>"#
            }
            Icon::Power => {
                r#"<path d="M12 2v10"/><path d="M18.4 6.6a9 9 0 1 1-12.77.04"/>"#
            }
            Icon::ArrowLeft => {
                r#"<path d="m12 19-7-7 7-7"/><path d="M19 12H5"/>"#
            }
            Icon::Ellipsis => {
                r#"<circle cx="12" cy="12" r="1"/><circle cx="19" cy="12" r="1"/><circle cx="5" cy="12" r="1"/>"#
            }
        }
    }

    fn is_filled(self) -> bool {
        matches!(self, Icon::StarFilled)
    }

    pub(crate) fn fallback_name(self) -> &'static str {
        match self {
            Icon::Search => "edit-find-symbolic",
            Icon::Pin => "view-pin-symbolic",
            Icon::Pause => "media-playback-pause-symbolic",
            Icon::Play => "media-playback-start-symbolic",
            Icon::Clear => "edit-clear-symbolic",
            Icon::Settings => "preferences-system-symbolic",
            Icon::Star => "non-starred-symbolic",
            Icon::StarFilled => "starred-symbolic",
            Icon::Phone => "phone-symbolic",
            Icon::Trash => "user-trash-symbolic",
            Icon::Power => "system-shutdown-symbolic",
            Icon::ArrowLeft => "go-previous-symbolic",
            Icon::Ellipsis => "view-more-symbolic",
        }
    }
}

fn render_svg_surface(
    icon: Icon,
    rgba: gdk::RGBA,
    logical_size: i32,
    scale: i32,
    for_window: Option<&gdk::Window>,
) -> Option<gtk::cairo::Surface> {
    let r = (rgba.red() * 255.0).round().clamp(0.0, 255.0) as u8;
    let g = (rgba.green() * 255.0).round().clamp(0.0, 255.0) as u8;
    let b = (rgba.blue() * 255.0).round().clamp(0.0, 255.0) as u8;
    let a = rgba.alpha().clamp(0.0, 1.0);
    let hex = format!("#{r:02x}{g:02x}{b:02x}");
    let fill = if icon.is_filled() {
        hex.as_str()
    } else {
        "none"
    };
    let fill_opacity = if icon.is_filled() { a } else { 0.0 };
    let svg = format!(
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" fill="{fill}" fill-opacity="{fill_opacity:.3}" stroke="{hex}" stroke-opacity="{a:.3}" stroke-width="1.6" stroke-linecap="round" stroke-linejoin="round">{}</svg>"#,
        icon.body()
    );
    let px = (logical_size * scale).max(1);
    let loader = PixbufLoader::with_type("svg").ok()?;
    loader.set_size(px, px);
    loader.connect_size_prepared(move |l, _, _| l.set_size(px, px));
    loader.write(svg.as_bytes()).ok()?;
    loader.close().ok()?;
    let pb = loader.pixbuf()?;
    pb.create_surface(scale, for_window)
}

fn rgba_key(rgba: gdk::RGBA) -> u32 {
    let r = (rgba.red() * 255.0).round().clamp(0.0, 255.0) as u8;
    let g = (rgba.green() * 255.0).round().clamp(0.0, 255.0) as u8;
    let b = (rgba.blue() * 255.0).round().clamp(0.0, 255.0) as u8;
    let a = (rgba.alpha() * 255.0).round().clamp(0.0, 255.0) as u8;
    u32::from_be_bytes([r, g, b, a])
}

/// Callback wrapper that re-syncs a button's dynamic SVG icon (used e.g. for pause/resume toggling).
pub(crate) type IconSync = Rc<dyn Fn()>;

fn attach_svg_icon<W>(button: &W, active_icon: &Rc<Cell<Icon>>, logical_size: i32) -> IconSync
where
    W: IsA<gtk::Button> + IsA<gtk::Widget> + Clone + 'static,
{
    let initial = active_icon.get();
    let img = gtk::Image::from_icon_name(Some(initial.fallback_name()), gtk::IconSize::Button);
    img.set_pixel_size(logical_size);
    button.set_image(Some(&img));
    button.set_always_show_image(true);

    let last_state: Rc<Cell<Option<(Icon, u32, i32)>>> = Rc::new(Cell::new(None));
    let sync: IconSync = {
        let btn = button.clone();
        let img = img.clone();
        let active_icon = active_icon.clone();
        let last_state = last_state.clone();
        Rc::new(move || {
            let icon = active_icon.get();
            let rgba = btn.style_context().color(btn.state_flags());
            if rgba.alpha() <= 0.001 {
                return;
            }
            let scale = btn.scale_factor().max(1);
            let key = (icon, rgba_key(rgba), scale);
            if last_state.get() == Some(key) {
                return;
            }
            let gdk_win = WidgetExt::window(&btn);
            if let Some(surface) =
                render_svg_surface(icon, rgba, logical_size, scale, gdk_win.as_ref())
            {
                img.set_from_surface(Some(&surface));
                last_state.set(Some(key));
            } else {
                img.set_from_icon_name(Some(icon.fallback_name()), gtk::IconSize::Button);
                img.set_pixel_size(logical_size);
                last_state.set(Some(key));
            }
        })
    };

    let s1 = sync.clone();
    button.connect_realize(move |_| s1());
    let s2 = sync.clone();
    button.connect_state_flags_changed(move |_, _| s2());
    let s3 = sync.clone();
    button.connect_style_updated(move |_| s3());
    let s4 = sync.clone();
    button.connect_notify_local(Some("scale-factor"), move |_, _| s4());

    sync
}

pub(crate) fn svg_icon_button(icon: Icon, size: i32, tooltip: &str) -> gtk::Button {
    let button = gtk::Button::new();
    button.set_tooltip_text(Some(tooltip));
    button.set_valign(gtk::Align::Center);
    let active_icon = Rc::new(Cell::new(icon));
    let _ = attach_svg_icon(&button, &active_icon, size);
    button
}

pub(crate) fn svg_icon_toggle_button(icon: Icon, size: i32, tooltip: &str) -> gtk::ToggleButton {
    let button = gtk::ToggleButton::new();
    button.set_tooltip_text(Some(tooltip));
    button.set_valign(gtk::Align::Center);
    let active_icon = Rc::new(Cell::new(icon));
    let _ = attach_svg_icon(&button, &active_icon, size);
    button
}

/// Toggle button whose icon switches dynamically between custom SVG icons (e.g. Pause <-> Play).
pub(crate) fn svg_icon_toggle_button_switchable(
    initial_icon: Icon,
    size: i32,
    tooltip: &str,
) -> (gtk::ToggleButton, Rc<Cell<Icon>>, IconSync) {
    let button = gtk::ToggleButton::new();
    button.set_tooltip_text(Some(tooltip));
    button.set_valign(gtk::Align::Center);
    let active_icon = Rc::new(Cell::new(initial_icon));
    let sync = attach_svg_icon(&button, &active_icon, size);
    (button, active_icon, sync)
}
