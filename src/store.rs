use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::sync::Mutex;
use std::time::Duration;

use rusqlite::{params, Connection};

use crate::config::{
    data_dir, ensure_private_dir, img_dir, lock, now_secs, sha256_bytes, sha256_hex,
    MAX_IMAGE_BYTES, MAX_TEXT_BYTES,
};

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

fn strip_html_comments_and_non_content(html: &str) -> String {
    let mut s = html.to_string();
    while let Some(start) = s.find("<!--") {
        if let Some(end) = s[start + 4..].find("-->") {
            s.replace_range(start..start + 4 + end + 3, "");
        } else {
            s.truncate(start);
            break;
        }
    }
    for tag in ["style", "script", "head"] {
        let open = format!("<{tag}");
        let close = format!("</{tag}>");
        let lower = s.to_ascii_lowercase();
        let lc_bytes = lower.as_bytes();
        let mut out = String::with_capacity(s.len());
        let mut cur = 0;
        while cur < s.len() {
            if let Some(rel) = lower[cur..].find(&open) {
                let start = cur + rel;
                let after = start + open.len();
                let is_boundary = lc_bytes
                    .get(after)
                    .map(|b| b.is_ascii_whitespace() || *b == b'>' || *b == b'/')
                    .unwrap_or(false);
                if !is_boundary {
                    out.push_str(&s[cur..after]);
                    cur = after;
                    continue;
                }
                out.push_str(&s[cur..start]);
                if let Some(end_rel) = lower[after..].find(&close) {
                    cur = after + end_rel + close.len();
                } else {
                    cur = s.len();
                }
            } else {
                out.push_str(&s[cur..]);
                break;
            }
        }
        s = out;
    }
    s
}

fn normalize_css_color(raw: &str) -> Option<String> {
    let v = raw
        .trim()
        .trim_end_matches("!important")
        .trim()
        .to_ascii_lowercase();
    if v.is_empty()
        || matches!(
            v.as_str(),
            "inherit" | "initial" | "unset" | "revert" | "currentcolor" | "transparent" | "none"
        )
    {
        return None;
    }
    if v.starts_with("rgba(") && v.ends_with(')') {
        let inner = &v[5..v.len() - 1];
        if let Some(alpha) = inner.split(',').nth(3) {
            if alpha.trim().parse::<f64>().ok() == Some(0.0) {
                return None;
            }
        }
    }
    Some(v.split_whitespace().collect::<String>())
}

fn css_style_is_rich(
    style: &str,
    fg_colors: &mut Vec<String>,
    bg_colors: &mut Vec<String>,
) -> bool {
    for decl in style.split(';') {
        let Some((prop, val)) = decl.split_once(':') else {
            continue;
        };
        let prop = prop.trim().to_ascii_lowercase();
        let val = val
            .trim()
            .trim_end_matches("!important")
            .trim()
            .to_ascii_lowercase();
        match prop.as_str() {
            "font-weight" => {
                if matches!(val.as_str(), "bold" | "bolder" | "600" | "700" | "800" | "900") {
                    return true;
                }
            }
            "font-style" => {
                if matches!(val.as_str(), "italic" | "oblique") {
                    return true;
                }
            }
            "text-decoration" | "text-decoration-line" => {
                if val.contains("underline")
                    || val.contains("line-through")
                    || val.contains("overline")
                {
                    return true;
                }
            }
            "color" => {
                if let Some(c) = normalize_css_color(&val) {
                    if !fg_colors.contains(&c) {
                        fg_colors.push(c);
                    }
                }
            }
            "background-color" => {
                if let Some(c) = normalize_css_color(&val) {
                    if !bg_colors.contains(&c) {
                        bg_colors.push(c);
                    }
                }
            }
            _ => {}
        }
    }
    fg_colors.len() >= 2 || bg_colors.len() >= 2
}

fn extract_attr_value(attrs: &str, attr_name: &str) -> Option<String> {
    let lower = attrs.to_ascii_lowercase();
    let bytes = lower.as_bytes();
    let mut start = 0;
    while let Some(rel) = lower[start..].find(attr_name) {
        let pos = start + rel;
        let prev_ok = pos == 0
            || bytes[pos - 1].is_ascii_whitespace()
            || bytes[pos - 1] == b'"'
            || bytes[pos - 1] == b'\'';
        let after = pos + attr_name.len();
        if !prev_ok {
            start = after;
            continue;
        }
        let rest_orig = &attrs[after..];
        let rest_trim = rest_orig.trim_start();
        if let Some(after_eq) = rest_trim.strip_prefix('=') {
            let v = after_eq.trim_start();
            if let Some(stripped) = v.strip_prefix('"') {
                if let Some(end) = stripped.find('"') {
                    return Some(stripped[..end].to_string());
                }
            } else if let Some(stripped) = v.strip_prefix('\'') {
                if let Some(end) = stripped.find('\'') {
                    return Some(stripped[..end].to_string());
                }
            } else {
                let end = v.find(|c: char| c.is_ascii_whitespace()).unwrap_or(v.len());
                return Some(v[..end].to_string());
            }
        }
        start = after;
    }
    None
}

fn find_tag_end(s: &str) -> Option<usize> {
    let mut quote: Option<u8> = None;
    for (idx, b) in s.bytes().enumerate() {
        match quote {
            Some(q) if b == q => quote = None,
            Some(_) => {}
            None if b == b'"' || b == b'\'' => quote = Some(b),
            None if b == b'>' => return Some(idx),
            None => {}
        }
    }
    None
}

/// Returns true only when clipboard HTML carries actual visual/semantic formatting,
/// ignoring boilerplate wrappers emitted by browsers/editors on plain text copies.
pub(crate) fn is_meaningful_html(html: &str) -> bool {
    let cleaned = strip_html_comments_and_non_content(html);
    let bytes = cleaned.as_bytes();
    let mut fg_colors: Vec<String> = Vec::new();
    let mut bg_colors: Vec<String> = Vec::new();
    let mut i = 0;

    while i < bytes.len() {
        if bytes[i] != b'<' {
            i += 1;
            continue;
        }
        let Some(close_rel) = find_tag_end(&cleaned[i + 1..]) else {
            break;
        };
        let inner = cleaned[i + 1..i + 1 + close_rel].trim();
        i += close_rel + 2;
        if inner.is_empty() || inner.starts_with('/') || inner.starts_with('!') {
            continue;
        }
        let name_end = inner
            .find(|c: char| c.is_ascii_whitespace() || c == '/')
            .unwrap_or(inner.len());
        let tag_name = inner[..name_end].to_ascii_lowercase();
        let attrs = &inner[name_end..];

        match tag_name.as_str() {
            "b" | "strong" | "i" | "em" | "u" | "s" | "del" | "ins" | "mark" | "sup" | "sub"
            | "code" | "kbd" | "samp" | "var" | "blockquote" | "h1" | "h2" | "h3" | "h4" | "h5"
            | "h6" | "ul" | "ol" | "li" | "dl" | "dt" | "dd" | "table" | "thead" | "tbody"
            | "tfoot" | "tr" | "td" | "th" | "img" | "hr" | "figure" | "figcaption" => return true,
            "a" => {
                if let Some(href) = extract_attr_value(attrs, "href") {
                    if !href.trim().is_empty() {
                        return true;
                    }
                }
            }
            _ => {}
        }

        if let Some(style) = extract_attr_value(attrs, "style") {
            if css_style_is_rich(&style, &mut fg_colors, &mut bg_colors) {
                return true;
            }
        }
    }

    false
}

fn has_rtf_control_word(rtf: &str, word: &str, reject_zero: bool) -> bool {
    let bytes = rtf.as_bytes();
    let wbytes = word.as_bytes();
    let mut i = 0;
    while i + wbytes.len() < bytes.len() {
        if bytes[i] == b'\\' && bytes[i + 1..].starts_with(wbytes) {
            let after = i + 1 + wbytes.len();
            if i > 0 && bytes[i - 1] == b'\\' {
                i += 2;
                continue;
            }
            match bytes.get(after) {
                Some(b) if b.is_ascii_alphabetic() => {}
                Some(b'0') if reject_zero => {}
                _ => return true,
            }
        }
        i += 1;
    }
    false
}

/// Returns true only when clipboard RTF carries actual rich formatting
/// rather than a plain-text wrapper header.
pub(crate) fn is_meaningful_rtf(rtf: &str) -> bool {
    let trimmed = rtf.trim_start();
    if !trimmed.to_ascii_lowercase().starts_with("{\\rtf") {
        return false;
    }
    if ["b", "i", "ul", "strike", "super", "sub"]
        .iter()
        .any(|w| has_rtf_control_word(trimmed, w, true))
    {
        return true;
    }
    if ["trowd", "listtext", "pntext"]
        .iter()
        .any(|w| has_rtf_control_word(trimmed, w, false))
    {
        return true;
    }
    if trimmed.contains("HYPERLINK") {
        return true;
    }
    // Count distinct non-zero \cfN foreground color references.
    let bytes = trimmed.as_bytes();
    let mut colors: Vec<u32> = Vec::new();
    let mut i = 0;
    while i + 4 < bytes.len() {
        if bytes[i] == b'\\' && bytes[i + 1] == b'c' && bytes[i + 2] == b'f' {
            let mut j = i + 3;
            let mut num: u32 = 0;
            let mut digits = false;
            while j < bytes.len() && bytes[j].is_ascii_digit() {
                digits = true;
                num = num.saturating_mul(10).saturating_add((bytes[j] - b'0') as u32);
                j += 1;
            }
            if digits && num > 0 && !colors.contains(&num) {
                colors.push(num);
                if colors.len() >= 2 {
                    return true;
                }
            }
            i = j;
            continue;
        }
        i += 1;
    }
    false
}

#[derive(Default)]
pub(crate) struct LastDigests {
    pub(crate) text: String,
    pub(crate) image: String,
}

#[derive(Clone)]
pub(crate) struct ClipRow {
    pub(crate) id: i64,
    pub(crate) kind: String,
    pub(crate) content: String,
    pub(crate) html_content: Option<String>,
    pub(crate) rtf_content: Option<String>,
    pub(crate) image_path: Option<String>,
    pub(crate) sha256: String,
    pub(crate) pinned: bool,
    pub(crate) source: String,
    pub(crate) tag: Option<String>,
}

impl ClipRow {
    pub(crate) fn has_meaningful_html(&self) -> bool {
        self.html_content
            .as_deref()
            .map(is_meaningful_html)
            .unwrap_or(false)
    }

    pub(crate) fn has_meaningful_rtf(&self) -> bool {
        self.rtf_content
            .as_deref()
            .map(is_meaningful_rtf)
            .unwrap_or(false)
    }

    pub(crate) fn has_rich_text(&self) -> bool {
        self.has_meaningful_html() || self.has_meaningful_rtf()
    }
}

pub(crate) struct Store {
    conn: Mutex<Connection>,
}

impl Store {
    pub(crate) fn open() -> rusqlite::Result<Self> {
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
                html_content TEXT,
                rtf_content TEXT,
                image_path TEXT,
                sha256 TEXT UNIQUE NOT NULL,
                pinned INTEGER NOT NULL DEFAULT 0,
                source TEXT NOT NULL DEFAULT 'local',
                tag TEXT,
                last_used REAL NOT NULL
            );",
        )?;
        conn.execute_batch("PRAGMA journal_mode = WAL; PRAGMA synchronous = NORMAL;")?;
        let _ = conn.execute(
            "ALTER TABLE clips ADD COLUMN kind TEXT NOT NULL DEFAULT 'text'",
            [],
        );
        let _ = conn.execute("ALTER TABLE clips ADD COLUMN html_content TEXT", []);
        let _ = conn.execute("ALTER TABLE clips ADD COLUMN rtf_content TEXT", []);
        let _ = conn.execute("ALTER TABLE clips ADD COLUMN image_path TEXT", []);
        let _ = conn.execute("ALTER TABLE clips ADD COLUMN tag TEXT", []);
        Self::scrub_bogus_rich_text(&conn);
        Ok(Self {
            conn: Mutex::new(conn),
        })
    }

    fn scrub_bogus_rich_text(conn: &Connection) {
        let rows: Vec<(i64, String, Option<String>, Option<String>)> = conn
            .prepare(
                "SELECT id, content, html_content, rtf_content FROM clips \
                 WHERE html_content IS NOT NULL OR rtf_content IS NOT NULL",
            )
            .and_then(|mut stmt| {
                stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))
                    .map(|it| it.filter_map(Result::ok).collect())
            })
            .unwrap_or_default();
        for (id, content, html_opt, rtf_opt) in rows {
            let new_html = html_opt.as_deref().filter(|h| is_meaningful_html(h)).map(str::to_string);
            let new_rtf = rtf_opt.as_deref().filter(|r| is_meaningful_rtf(r)).map(str::to_string);
            if new_html == html_opt && new_rtf == rtf_opt {
                continue;
            }
            let new_digest = Self::text_digest(&content, new_html.as_deref(), new_rtf.as_deref());
            let updated = conn
                .execute(
                    "UPDATE OR IGNORE clips SET html_content = ?1, rtf_content = ?2, sha256 = ?3 WHERE id = ?4",
                    params![new_html, new_rtf, new_digest, id],
                )
                .unwrap_or(0);
            if updated == 0 {
                if let Ok(existing_id) = conn.query_row(
                    "SELECT id FROM clips WHERE sha256 = ?1 AND id != ?2",
                    params![new_digest, id],
                    |r| r.get::<_, i64>(0),
                ) {
                    let _ = conn.execute(
                        "UPDATE clips SET \
                             pinned = MAX(pinned, (SELECT pinned FROM clips WHERE id = ?1)), \
                             last_used = MAX(last_used, (SELECT last_used FROM clips WHERE id = ?1)), \
                             source = CASE WHEN source = 'phone' OR (SELECT source FROM clips WHERE id = ?1) = 'phone' THEN 'phone' ELSE source END, \
                             tag = COALESCE(NULLIF(tag, ''), (SELECT tag FROM clips WHERE id = ?1)) \
                         WHERE id = ?2",
                        params![id, existing_id],
                    );
                    let _ = conn.execute("DELETE FROM clips WHERE id = ?1", params![id]);
                } else {
                    let _ = conn.execute(
                        "UPDATE clips SET html_content = ?1, rtf_content = ?2 WHERE id = ?3",
                        params![new_html, new_rtf, id],
                    );
                }
            }
        }
    }

    pub(crate) fn text_digest(text: &str, html: Option<&str>, rtf: Option<&str>) -> String {
        if html.is_none() && rtf.is_none() {
            sha256_hex(&format!("text:{text}"))
        } else {
            sha256_hex(&format!(
                "rich:{text}\0{}\0{}",
                html.unwrap_or(""),
                rtf.unwrap_or("")
            ))
        }
    }

    pub(crate) fn upsert_text(&self, text: &str, source: &str, max_items: usize) -> bool {
        self.upsert_text_rich(text, None, None, source, max_items)
    }

    pub(crate) fn upsert_text_rich(
        &self,
        text: &str,
        html: Option<&str>,
        rtf: Option<&str>,
        source: &str,
        max_items: usize,
    ) -> bool {
        if text.trim().is_empty() || text.len() > MAX_TEXT_BYTES {
            return false;
        }
        let html = html.filter(|s| {
            !s.trim().is_empty() && s.len() <= MAX_TEXT_BYTES && is_meaningful_html(s)
        });
        let rtf = rtf.filter(|s| {
            !s.trim().is_empty() && s.len() <= MAX_TEXT_BYTES && is_meaningful_rtf(s)
        });
        let digest = Self::text_digest(text, html, rtf);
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
                "INSERT INTO clips (kind, content, html_content, rtf_content, image_path, sha256, pinned, source, last_used) VALUES ('text', ?1, ?2, ?3, NULL, ?4, 0, ?5, ?6)",
                params![text, html, rtf, digest, source, ts],
            );
            Self::prune_locked(&conn, max_items);
            return true;
        }
        false
    }

    pub(crate) fn upsert_image(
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

    pub(crate) fn list(&self, query: &str, filter: &str) -> Vec<ClipRow> {
        let conn = lock(&self.conn);
        let mut sql = String::from(
            "SELECT id, kind, content, html_content, rtf_content, image_path, sha256, pinned, source, tag FROM clips WHERE 1=1",
        );
        if filter == "pinned" {
            sql.push_str(" AND pinned = 1");
        } else if filter == "phone" {
            sql.push_str(" AND source = 'phone'");
        } else if filter == "images" {
            sql.push_str(" AND kind = 'image'");
        }
        let q = query.trim().to_lowercase();
        let q_unhash = q.strip_prefix('#').unwrap_or(&q).to_string();
        if !q.is_empty() {
            sql.push_str(
                r" AND (LOWER(content) LIKE ?1 ESCAPE '\' OR LOWER(COALESCE(tag, '')) LIKE ?2 ESCAPE '\')",
            );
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
                html_content: r.get(3)?,
                rtf_content: r.get(4)?,
                image_path: r.get(5)?,
                sha256: r.get(6)?,
                pinned: r.get::<_, i64>(7)? != 0,
                source: r.get(8)?,
                tag: r.get(9)?,
            })
        };

        if q.is_empty() {
            stmt.query_map([], map_row)
                .map(|rows| rows.filter_map(Result::ok).collect())
                .unwrap_or_default()
        } else {
            let pat = format!("%{}%", escape_sql_like(&q));
            let tag_pat = format!("%{}%", escape_sql_like(&q_unhash));
            stmt.query_map(params![pat, tag_pat], map_row)
                .map(|rows| rows.filter_map(Result::ok).collect())
                .unwrap_or_default()
        }
    }

    pub(crate) fn get_by_id(&self, id: i64) -> Option<ClipRow> {
        let conn = lock(&self.conn);
        conn.query_row(
            "SELECT id, kind, content, html_content, rtf_content, image_path, sha256, pinned, source, tag FROM clips WHERE id = ?1",
            params![id],
            |r| {
                Ok(ClipRow {
                    id: r.get(0)?,
                    kind: r.get(1)?,
                    content: r.get(2)?,
                    html_content: r.get(3)?,
                    rtf_content: r.get(4)?,
                    image_path: r.get(5)?,
                    sha256: r.get(6)?,
                    pinned: r.get::<_, i64>(7)? != 0,
                    source: r.get(8)?,
                    tag: r.get(9)?,
                })
            },
        )
        .ok()
    }

    pub(crate) fn touch(&self, id: i64) {
        let conn = lock(&self.conn);
        let _ = conn.execute(
            "UPDATE clips SET last_used = ?1 WHERE id = ?2",
            params![now_secs(), id],
        );
    }

    pub(crate) fn toggle_pin(&self, id: i64) {
        let conn = lock(&self.conn);
        let _ = conn.execute(
            "UPDATE clips SET pinned = 1 - pinned WHERE id = ?1",
            params![id],
        );
    }

    pub(crate) fn set_tag(&self, id: i64, raw_tag: &str) {
        let collapsed: String = raw_tag
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ");
        let trimmed = collapsed.trim().trim_start_matches('#').trim();
        let clean: Option<String> = if trimmed.is_empty() {
            None
        } else {
            Some(trimmed.chars().take(32).collect())
        };
        let conn = lock(&self.conn);
        let _ = conn.execute(
            "UPDATE clips SET tag = ?1 WHERE id = ?2",
            params![clean, id],
        );
    }

    pub(crate) fn delete(&self, id: i64) -> Option<String> {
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

    pub(crate) fn clear_unpinned(&self) {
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
