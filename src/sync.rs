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

pub(crate) fn spawn_sync_worker(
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
                    let text_digest = sha256_hex(text.trim());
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
                            recent_pushed.insert(text_digest, now_secs());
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
                SyncCmd::Disconnect => {
                    *connected = false;
                    *auto_pair_pending = false;
                    *auto_pair_notified = false;
                    *poll_failures = 0;
                    *needs_baseline = false;
                    pairing_code.clear();
                    {
                        let mut c = lock(cfg_state);
                        c.gboard_enabled = false;
                        c.pairing_code.clear();
                        save_config(&c);
                    }
                    ui_bus.send(UiEvent::Status("Not connected".into()));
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
                    let img_digest = sha256_bytes(&bytes);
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
                            recent_pushed_imgs.insert(img_digest, now_secs());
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
                                            let joined_img_url = join_url(&cfg.gboard_url, image_url);
                                            let same_origin = url_origin(&joined_img_url)
                                                .zip(url_origin(&normalize_url(&cfg.gboard_url)))
                                                .map(|(a, b)| a == b)
                                                .unwrap_or(false);
                                            if same_origin {
                                                let full_img_url = append_query_params(
                                                    &joined_img_url,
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
