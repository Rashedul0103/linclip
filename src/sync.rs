use std::collections::HashMap;
use std::fs;
use std::io::Read;
use std::sync::{mpsc, Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use crate::config::{
    lock, make_client_id, normalize_url, now_millis, now_secs, save_config, sha256_bytes,
    sha256_hex, Config, MAX_IMAGE_BYTES, MAX_TEXT_BYTES,
};
use crate::tray::{UiBus, UiEvent};

fn percent_encode(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for b in input.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            out.push(b as char);
        } else {
            use std::fmt::Write;
            let _ = write!(&mut out, "%{b:02X}");
        }
    }
    out
}

fn url_origin(url: &str) -> Option<String> {
    let (scheme, rest) = url.split_once("://")?;
    let authority = rest.split(['/', '?', '#']).next()?;
    if authority.is_empty() {
        return None;
    }
    Some(format!(
        "{}://{}",
        scheme.to_ascii_lowercase(),
        authority.to_ascii_lowercase()
    ))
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
        out.push_str(&percent_encode(k));
        out.push('=');
        out.push_str(&percent_encode(v));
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

fn build_http_agent() -> ureq::Agent {
    ureq::AgentBuilder::new()
        .timeout_connect(Duration::from_secs(4))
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

pub(crate) fn probe_gboard_routes(raw_url: &str) {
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

pub(crate) enum SyncCmd {
    Pair { url: String, code: String },
    PushText(String),
    PushImage(String),
    Disconnect,
}

enum PendingPush {
    Text(String),
    Image(String),
}

struct SyncWorker {
    cfg_state: Arc<Mutex<Config>>,
    agent: ureq::Agent,
    client_id: String,
    ui_bus: UiBus,
    recent_pushed: HashMap<String, f64>,
    recent_pushed_imgs: HashMap<String, f64>,
    last_seen_phone: String,
    last_seen_img: String,
    pairing_code: String,
    auto_pair_url: String,
    auto_pair_pending: bool,
    auto_pair_notified: bool,
    connected: bool,
    needs_baseline: bool,
    status_needs_restore: bool,
    poll_failures: u32,
    msg_seq: u64,
    next_poll: Instant,
    next_auto_pair: Instant,
    pending_push: Option<PendingPush>,
}

impl SyncWorker {
    fn should_retry_post(err: &ureq::Error) -> bool {
        matches!(
            err,
            ureq::Error::Transport(_) | ureq::Error::Status(500..=599, _)
        )
    }

    fn post_json_with_retry(
        &self,
        url: &str,
        body: &serde_json::Value,
    ) -> Result<ureq::Response, ureq::Error> {
        match self.agent.post(url).send_json(body) {
            Err(ref e) if Self::should_retry_post(e) => {
                // Retry once on a fresh TCP connection while preserving the agent cookie jar.
                self.agent
                    .post(url)
                    .set("Connection", "close")
                    .send_json(body)
            }
            res => res,
        }
    }

    fn post_bytes_with_retry(
        &self,
        url: &str,
        bytes: &[u8],
    ) -> Result<ureq::Response, ureq::Error> {
        match self
            .agent
            .post(url)
            .set("Content-Type", "image/png")
            .send_bytes(bytes)
        {
            Err(ref e) if Self::should_retry_post(e) => self
                .agent
                .post(url)
                .set("Content-Type", "image/png")
                .set("Connection", "close")
                .send_bytes(bytes),
            res => res,
        }
    }

    fn clear_saved_code(&mut self) {
        self.auto_pair_pending = false;
        self.pending_push = None;
        self.pairing_code.clear();
        let mut c = lock(&self.cfg_state);
        c.pairing_code.clear();
        save_config(&c);
    }

    fn try_pair(&mut self, url: &str, code: &str, is_auto: bool) -> bool {
        self.connected = false;
        self.poll_failures = 0;
        let cfg = lock(&self.cfg_state).clone();
        let pair_url = append_query_params(
            &join_url(url, &cfg.pair_path),
            &[(cfg.pair_field.as_str(), code), ("clientId", &self.client_id)],
        );
        match self.agent.get(&pair_url).call() {
            Ok(resp) => match resp.into_json::<serde_json::Value>() {
                Ok(v) => {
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
                        self.clear_saved_code();
                        self.status_needs_restore = false;
                        self.ui_bus.send(UiEvent::Status(
                            if is_auto {
                                "Code changed — re-pair"
                            } else {
                                "Wrong pairing code"
                            }
                            .into(),
                        ));
                        return false;
                    }
                    self.connected = true;
                    self.auto_pair_pending = false;
                    self.auto_pair_notified = false;
                    self.status_needs_restore = false;
                    self.pairing_code = code.to_string();
                    self.auto_pair_url = url.to_string();
                    self.needs_baseline = true;
                    self.next_poll = Instant::now();
                    {
                        let mut c = lock(&self.cfg_state);
                        c.gboard_enabled = true;
                        c.gboard_url = url.to_string();
                        c.pairing_code = code.to_string();
                        save_config(&c);
                    }
                    self.ui_bus.send(UiEvent::Status("Paired".into()));
                    true
                }
                Err(e) => {
                    eprintln!("Linclip pair invalid JSON at {pair_url}: {e}");
                    if is_auto {
                        self.auto_pair_pending = true;
                        self.next_auto_pair = Instant::now() + Duration::from_secs(6);
                        if !self.auto_pair_notified {
                            self.auto_pair_notified = true;
                            self.ui_bus
                                .send(UiEvent::Status("Waiting for phone...".into()));
                        }
                    } else {
                        self.auto_pair_pending = false;
                        self.ui_bus
                            .send(UiEvent::Status("Err: invalid response".into()));
                    }
                    false
                }
            },
            Err(ureq::Error::Status(401 | 403, _)) => {
                self.clear_saved_code();
                self.status_needs_restore = false;
                self.ui_bus.send(UiEvent::Status(
                    if is_auto {
                        "Code changed — re-pair"
                    } else {
                        "Wrong pairing code"
                    }
                    .into(),
                ));
                false
            }
            Err(ureq::Error::Status(404, _)) => {
                self.auto_pair_pending = false;
                self.status_needs_restore = false;
                eprintln!("Linclip pair 404 at {pair_url}");
                self.ui_bus
                    .send(UiEvent::Status("404 route error (run --probe)".into()));
                false
            }
            Err(e) => {
                eprintln!("Linclip pair failed at {pair_url}: {e}");
                if is_auto {
                    self.auto_pair_pending = true;
                    self.next_auto_pair = Instant::now() + Duration::from_secs(6);
                    if !self.auto_pair_notified {
                        self.auto_pair_notified = true;
                        self.ui_bus
                            .send(UiEvent::Status("Waiting for phone...".into()));
                    }
                } else {
                    self.auto_pair_pending = false;
                    self.ui_bus.send(UiEvent::Status(format!("Pair Err: {e}")));
                }
                false
            }
        }
    }

    fn try_recover_session(&mut self) -> bool {
        let url = if !self.auto_pair_url.trim().is_empty() {
            self.auto_pair_url.clone()
        } else {
            lock(&self.cfg_state).gboard_url.clone()
        };
        let code = self.pairing_code.clone();
        if !url.trim().is_empty() && code.len() == 4 {
            self.auto_pair_notified = false;
            self.try_pair(&url, &code, true)
        } else {
            self.connected = false;
            self.clear_saved_code();
            self.status_needs_restore = false;
            self.ui_bus
                .send(UiEvent::Status("Code changed — re-pair".into()));
            false
        }
    }

    fn push_text(&mut self, text: String, allow_reauth: bool) {
        if text.trim().is_empty() || text.len() > MAX_TEXT_BYTES {
            return;
        }
        if !self.connected {
            if self.auto_pair_pending {
                self.pending_push = Some(PendingPush::Text(text));
            } else {
                self.ui_bus
                    .send(UiEvent::Status("Pair phone clipboard first".into()));
            }
            return;
        }
        let cfg = lock(&self.cfg_state).clone();
        let text_digest = sha256_hex(text.trim());
        self.msg_seq = self.msg_seq.wrapping_add(1);
        let msg_id = format!("linclip-{}-{}", now_millis(), self.msg_seq);
        let send_url = append_query_params(
            &join_url(&cfg.gboard_url, &cfg.send_path),
            &[
                (cfg.pair_field.as_str(), &self.pairing_code),
                ("clientId", &self.client_id),
            ],
        );
        let body = serde_json::json!({
            cfg.text_field.clone(): text.as_str(),
            "clientId": self.client_id.as_str(),
            "messageId": msg_id,
        });
        match self.post_json_with_retry(&send_url, &body) {
            Ok(_) => {
                self.recent_pushed.insert(text_digest, now_secs());
                self.status_needs_restore = false;
                self.ui_bus.send(UiEvent::Status("Sent to phone".into()));
            }
            Err(ureq::Error::Status(401 | 403, _)) => {
                if allow_reauth {
                    if self.try_recover_session() {
                        self.push_text(text, false);
                    } else if self.auto_pair_pending {
                        self.pending_push = Some(PendingPush::Text(text));
                    }
                } else {
                    self.connected = false;
                    self.clear_saved_code();
                    self.status_needs_restore = false;
                    self.ui_bus
                        .send(UiEvent::Status("Code changed — re-pair".into()));
                }
            }
            Err(e) => {
                eprintln!("Linclip push text failed: {e}");
                self.status_needs_restore = true;
                self.ui_bus.send(UiEvent::Status(format!("Push Err: {e}")));
            }
        }
    }

    fn push_image(&mut self, path: String, allow_reauth: bool) {
        if !self.connected {
            if self.auto_pair_pending {
                self.pending_push = Some(PendingPush::Image(path));
            } else {
                self.ui_bus
                    .send(UiEvent::Status("Pair phone clipboard first".into()));
            }
            return;
        }
        let Ok(bytes) = fs::read(&path) else {
            self.status_needs_restore = true;
            self.ui_bus
                .send(UiEvent::Status("Push Err: image missing".into()));
            return;
        };
        if bytes.is_empty() || bytes.len() > MAX_IMAGE_BYTES {
            self.status_needs_restore = true;
            self.ui_bus
                .send(UiEvent::Status("Push Err: image too large".into()));
            return;
        }
        let cfg = lock(&self.cfg_state).clone();
        let img_digest = sha256_bytes(&bytes);
        self.msg_seq = self.msg_seq.wrapping_add(1);
        let msg_id = format!("linclip-{}-{}", now_millis(), self.msg_seq);
        let send_url = append_query_params(
            &join_url(&cfg.gboard_url, &cfg.image_send_path),
            &[
                (cfg.pair_field.as_str(), &self.pairing_code),
                ("clientId", &self.client_id),
                ("messageId", &msg_id),
                ("fileName", "clipboard.png"),
            ],
        );
        match self.post_bytes_with_retry(&send_url, &bytes) {
            Ok(_) => {
                self.recent_pushed_imgs.insert(img_digest, now_secs());
                self.status_needs_restore = false;
                self.ui_bus
                    .send(UiEvent::Status("Sent image to phone".into()));
            }
            Err(ureq::Error::Status(401 | 403, _)) => {
                if allow_reauth {
                    if self.try_recover_session() {
                        self.push_image(path, false);
                    } else if self.auto_pair_pending {
                        self.pending_push = Some(PendingPush::Image(path));
                    }
                } else {
                    self.connected = false;
                    self.clear_saved_code();
                    self.status_needs_restore = false;
                    self.ui_bus
                        .send(UiEvent::Status("Code changed — re-pair".into()));
                }
            }
            Err(e) => {
                eprintln!("Linclip push image failed: {e}");
                self.status_needs_restore = true;
                self.ui_bus.send(UiEvent::Status(format!("Push Err: {e}")));
            }
        }
    }

    fn flush_pending_push(&mut self) {
        if let Some(pending) = self.pending_push.take() {
            match pending {
                PendingPush::Text(t) => self.push_text(t, true),
                PendingPush::Image(p) => self.push_image(p, true),
            }
        }
    }

    fn handle_cmd(&mut self, cmd: SyncCmd) {
        match cmd {
            SyncCmd::Pair { url, code } => {
                self.auto_pair_notified = false;
                if self.try_pair(&url, &code, false) {
                    self.flush_pending_push();
                }
            }
            SyncCmd::PushText(text) => self.push_text(text, true),
            SyncCmd::PushImage(path) => self.push_image(path, true),
            SyncCmd::Disconnect => {
                self.connected = false;
                self.auto_pair_pending = false;
                self.auto_pair_notified = false;
                self.poll_failures = 0;
                self.needs_baseline = false;
                self.status_needs_restore = false;
                self.pending_push = None;
                self.pairing_code.clear();
                {
                    let mut c = lock(&self.cfg_state);
                    c.gboard_enabled = false;
                    c.pairing_code.clear();
                    save_config(&c);
                }
                self.ui_bus.send(UiEvent::Status("Not connected".into()));
            }
        }
    }

    fn poll_once(&mut self, cfg: &Config) {
        let base_ms = cfg.poll_interval_ms.max(400);
        let delay_ms = if self.poll_failures >= 2 {
            base_ms.max(5_000)
        } else {
            base_ms
        };
        self.next_poll = Instant::now() + Duration::from_millis(delay_ms);
        let poll_url = append_query_params(
            &join_url(&cfg.gboard_url, &cfg.poll_path),
            &[
                (cfg.pair_field.as_str(), &self.pairing_code),
                ("clientId", &self.client_id),
            ],
        );
        match self.agent.get(&poll_url).call() {
            Ok(resp) => {
                if self.poll_failures >= 2 || self.status_needs_restore {
                    self.status_needs_restore = false;
                    self.ui_bus.send(UiEvent::Status("Paired".into()));
                }
                self.poll_failures = 0;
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
                    let is_image = !image_url.is_empty() && (kind == "image" || !image_id.is_empty());

                    if is_image {
                        let img_key = if !image_id.is_empty() {
                            image_id.to_string()
                        } else {
                            image_url.to_string()
                        };
                        if self.needs_baseline {
                            self.last_seen_img = img_key;
                            self.needs_baseline = false;
                        } else if img_key != self.last_seen_img {
                            self.last_seen_img = img_key;
                            if sender_id != self.client_id {
                                if image_url.starts_with("data:image/") {
                                    if let Some((mime, bytes)) =
                                        parse_allowed_image_data_url(image_url)
                                    {
                                        let img_h = sha256_bytes(&bytes);
                                        let is_echo = self
                                            .recent_pushed_imgs
                                            .get(&img_h)
                                            .map(|ts| now_secs() - ts < 120.0)
                                            .unwrap_or(false);
                                        if !is_echo {
                                            self.ui_bus.send(UiEvent::PhoneImage { mime, bytes });
                                        }
                                    }
                                } else {
                                    let joined_img_url = join_url(&cfg.gboard_url, image_url);
                                    let same_origin = url_origin(&joined_img_url)
                                        .zip(url_origin(&normalize_url(&cfg.gboard_url)))
                                        .map(|(a, b)| a == b)
                                        .unwrap_or(false);
                                    if same_origin {
                                        let full_img_url = append_query_params(
                                            &joined_img_url,
                                            &[
                                                (cfg.pair_field.as_str(), &self.pairing_code),
                                                ("clientId", &self.client_id),
                                            ],
                                        );
                                        if let Ok(img_resp) = self.agent.get(&full_img_url).call() {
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
                                                if let Some(mime) = detect_allowed_image_mime(&bytes)
                                                {
                                                    let img_h = sha256_bytes(&bytes);
                                                    let is_echo = self
                                                        .recent_pushed_imgs
                                                        .get(&img_h)
                                                        .map(|ts| now_secs() - ts < 120.0)
                                                        .unwrap_or(false);
                                                    if !is_echo {
                                                        self.ui_bus
                                                            .send(UiEvent::PhoneImage { mime, bytes });
                                                    }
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
                            if self.needs_baseline {
                                self.last_seen_phone = text.to_string();
                                self.needs_baseline = false;
                            } else if text != self.last_seen_phone {
                                self.last_seen_phone = text.to_string();
                                let digest = sha256_hex(text.trim());
                                let is_echo = sender_id == self.client_id
                                    || self
                                        .recent_pushed
                                        .get(&digest)
                                        .map(|ts| now_secs() - ts < 120.0)
                                        .unwrap_or(false);
                                if !is_echo {
                                    self.ui_bus.send(UiEvent::PhoneClip(text.to_string()));
                                }
                            }
                        } else {
                            self.needs_baseline = false;
                        }
                    } else {
                        self.needs_baseline = false;
                    }
                }
            }
            Err(ureq::Error::Status(401 | 403, _)) => {
                if self.try_recover_session() {
                    self.flush_pending_push();
                }
            }
            Err(e) => {
                self.poll_failures = self.poll_failures.saturating_add(1);
                if self.poll_failures == 2 {
                    eprintln!("Linclip poll failed ({}): {e}", self.poll_failures);
                    self.status_needs_restore = true;
                    self.ui_bus.send(UiEvent::Status("Offline (Err)".into()));
                } else if self.poll_failures % 10 == 0 {
                    eprintln!("Linclip poll failed ({}): {e}", self.poll_failures);
                }
            }
        }
    }
}

pub(crate) fn spawn_sync_worker(
    cfg_state: Arc<Mutex<Config>>,
    cmd_rx: mpsc::Receiver<SyncCmd>,
    ui_bus: UiBus,
) {
    thread::spawn(move || {
        let init_cfg = lock(&cfg_state).clone();
        let pairing_code = init_cfg.pairing_code.clone();
        let auto_pair_url = init_cfg.gboard_url.clone();
        let auto_pair_pending = init_cfg.gboard_enabled
            && !auto_pair_url.trim().is_empty()
            && pairing_code.len() == 4;

        let mut worker = SyncWorker {
            cfg_state,
            agent: build_http_agent(),
            client_id: make_client_id(),
            ui_bus,
            recent_pushed: HashMap::new(),
            recent_pushed_imgs: HashMap::new(),
            last_seen_phone: String::new(),
            last_seen_img: String::new(),
            pairing_code,
            auto_pair_url,
            auto_pair_pending,
            auto_pair_notified: false,
            connected: false,
            needs_baseline: false,
            status_needs_restore: false,
            poll_failures: 0,
            msg_seq: 0,
            next_poll: Instant::now(),
            next_auto_pair: Instant::now(),
            pending_push: None,
        };

        loop {
            if worker.auto_pair_pending && !worker.connected && Instant::now() >= worker.next_auto_pair {
                let u = worker.auto_pair_url.clone();
                let c = worker.pairing_code.clone();
                if !u.trim().is_empty() && c.len() == 4 {
                    if worker.try_pair(&u, &c, true) {
                        worker.flush_pending_push();
                    }
                } else {
                    worker.auto_pair_pending = false;
                }
            }

            let cfg = lock(&worker.cfg_state).clone();
            let timeout = if cfg.gboard_enabled && worker.connected {
                worker.next_poll.saturating_duration_since(Instant::now())
            } else if worker.auto_pair_pending {
                worker.next_auto_pair.saturating_duration_since(Instant::now())
            } else {
                Duration::from_secs(2)
            };

            match cmd_rx.recv_timeout(timeout) {
                Ok(cmd) => {
                    worker.handle_cmd(cmd);
                    while let Ok(more) = cmd_rx.try_recv() {
                        worker.handle_cmd(more);
                    }
                }
                Err(mpsc::RecvTimeoutError::Timeout) => {}
                Err(mpsc::RecvTimeoutError::Disconnected) => break,
            }

            let now = now_secs();
            worker.recent_pushed.retain(|_, ts| now - *ts < 120.0);
            worker.recent_pushed_imgs.retain(|_, ts| now - *ts < 120.0);

            let cfg = lock(&worker.cfg_state).clone();
            if cfg.gboard_enabled && worker.connected && Instant::now() >= worker.next_poll {
                worker.poll_once(&cfg);
            }
        }
    });
}
