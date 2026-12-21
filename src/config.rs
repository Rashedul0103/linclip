use std::env;
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

pub(crate) const MAX_TEXT_BYTES: usize = 1_048_576; // 1 MB
pub(crate) const MAX_IMAGE_BYTES: usize = 10 * 1024 * 1024; // 10 MB
pub(crate) const MAX_IMAGE_DIM: i32 = 8192;
pub(crate) const MAX_IMAGE_PIXELS: i64 = 33_554_432;

pub(crate) fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}


#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct Config {
    pub(crate) theme_mode: String,
    pub(crate) window_position: String,
    pub(crate) close_on_focus_out: bool,
    pub(crate) max_items: usize,
    pub(crate) keep_in_background: bool,
    pub(crate) auto_paste: bool,
    pub(crate) reorder_on_paste: bool,
    pub(crate) capture_images: bool,
    pub(crate) gboard_enabled: bool,
    pub(crate) gboard_url: String,
    pub(crate) pairing_code: String,
    pub(crate) pair_path: String,
    pub(crate) poll_path: String,
    pub(crate) send_path: String,
    pub(crate) image_send_path: String,
    pub(crate) pair_field: String,
    pub(crate) text_field: String,
    pub(crate) poll_interval_ms: u64,
    pub(crate) auto_pull: bool,
    pub(crate) auto_push: bool,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            theme_mode: "system".into(),
            window_position: "center".into(),
            close_on_focus_out: true,
            max_items: 200,
            keep_in_background: true,
            auto_paste: true,
            reorder_on_paste: false,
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

pub(crate) fn ensure_private_dir(path: &Path) {
    let _ = fs::create_dir_all(path);
    let _ = fs::set_permissions(path, fs::Permissions::from_mode(0o700));
}

pub(crate) fn data_dir() -> PathBuf {
    let base = env::var("XDG_DATA_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|_| {
            PathBuf::from(env::var("HOME").unwrap_or_default()).join(".local/share")
        });
    base.join("linclip")
}

pub(crate) fn img_dir() -> PathBuf {
    data_dir().join("images")
}

pub(crate) fn config_dir() -> PathBuf {
    let base = env::var("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|_| PathBuf::from(env::var("HOME").unwrap_or_default()).join(".config"));
    base.join("linclip")
}

pub(crate) fn autostart_file() -> PathBuf {
    let base = env::var("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|_| PathBuf::from(env::var("HOME").unwrap_or_default()).join(".config"));
    base.join("autostart").join("linclip.desktop")
}

pub(crate) fn is_autostart_enabled() -> bool {
    autostart_file().exists()
}

pub(crate) fn set_autostart_enabled(enabled: bool) {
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

pub(crate) fn migrate_autostart_if_needed() {
    let path = autostart_file();
    let Ok(raw) = fs::read_to_string(&path) else {
        return;
    };
    let mut changed = false;
    let mut out = Vec::new();
    for line in raw.lines() {
        let trimmed = line.trim();
        if let Some(rest) = trimmed.strip_prefix("Exec=") {
            let cmd = rest.trim();
            let has_bg = cmd
                .split_whitespace()
                .any(|tok| matches!(tok, "--background" | "--hidden" | "--tray"));
            if !has_bg && !cmd.is_empty() && !cmd.contains("--show") {
                let cleaned = cmd.replace(" %u", "").replace(" %U", "");
                out.push(format!("Exec={} --background", cleaned.trim()));
                changed = true;
                continue;
            }
        }
        out.push(line.to_string());
    }
    if changed {
        let mut content = out.join("\n");
        content.push('\n');
        let _ = fs::write(path, content);
    }
}

pub(crate) fn sock_path() -> PathBuf {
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

pub(crate) fn normalize_url(raw: &str) -> String {
    let t = raw.trim().trim_end_matches('/');
    if t.starts_with("http://") || t.starts_with("https://") {
        t.to_string()
    } else {
        format!("http://{t}")
    }
}

pub(crate) fn load_config() -> Config {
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
                cfg.max_items = cfg.max_items.clamp(10, 5_000);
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

pub(crate) fn save_config(cfg: &Config) {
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

pub(crate) fn sha256_bytes(b: &[u8]) -> String {
    let mut h = Sha256::new();
    h.update(b);
    format!("{:x}", h.finalize())
}

pub(crate) fn sha256_hex(s: &str) -> String {
    sha256_bytes(s.as_bytes())
}

pub(crate) fn now_secs() -> f64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs_f64())
        .unwrap_or(0.0)
}

pub(crate) fn now_millis() -> u128 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0)
}

pub(crate) fn make_client_id() -> String {
    let user = env::var("USER").unwrap_or_default();
    let host = fs::read_to_string("/etc/hostname").unwrap_or_default();
    let h = sha256_hex(&format!("linclip:{}:{}", user.trim(), host.trim()));
    format!("linclip-{}", &h[..10])
}
