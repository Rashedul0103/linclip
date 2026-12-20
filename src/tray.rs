use std::cell::RefCell;
use std::collections::VecDeque;
use std::fs;
use std::io::{Read, Write};
use std::os::unix::fs::{FileTypeExt, PermissionsExt};
use std::os::unix::net::{UnixListener, UnixStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

use ksni::menu::{CheckmarkItem, MenuItem, StandardItem};

use crate::config::{lock, sock_path};

pub(crate) enum UiEvent {
    PhoneClip(String),
    PhoneImage { mime: &'static str, bytes: Vec<u8> },
    Status(String),
    CopyClip(i64),
    CopyPlain(i64),
    PastePlain(i64),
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
pub(crate) struct UiBus {
    queue: Arc<Mutex<VecDeque<UiEvent>>>,
    scheduled: Arc<AtomicBool>,
}

impl UiBus {
    pub(crate) fn new() -> Self {
        Self {
            queue: Arc::new(Mutex::new(VecDeque::new())),
            scheduled: Arc::new(AtomicBool::new(false)),
        }
    }

    pub(crate) fn kick(&self) {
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

    pub(crate) fn send(&self, ev: UiEvent) {
        lock(&self.queue).push_back(ev);
        self.kick();
    }

    pub(crate) fn pop_all(&self) -> Vec<UiEvent> {
        lock(&self.queue).drain(..).collect()
    }
}

pub(crate) struct LinclipTray {
    pub(crate) ui_bus: UiBus,
    pub(crate) paused: Arc<AtomicBool>,
    pub(crate) tray_icons: Vec<ksni::Icon>,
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


pub(crate) fn send_ipc(cmd: &str) -> bool {
    let sp = sock_path();
    if let Ok(mut stream) = UnixStream::connect(sp) {
        let _ = stream.write_all(cmd.as_bytes());
        return true;
    }
    false
}

pub(crate) fn start_ipc_server(ui_bus: UiBus) -> bool {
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

pub(crate) fn set_ui_drainer(cb: Box<dyn FnMut()>) {
    UI_DRAINER.with(|cell| {
        *cell.borrow_mut() = Some(cb);
    });
}

pub(crate) fn clear_ui_drainer() {
    UI_DRAINER.with(|cell| {
        *cell.borrow_mut() = None;
    });
}
