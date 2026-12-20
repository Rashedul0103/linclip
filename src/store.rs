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
}

impl ClipRow {
    pub(crate) fn has_rich_text(&self) -> bool {
        self.html_content.is_some() || self.rtf_content.is_some()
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
        Ok(Self {
            conn: Mutex::new(conn),
        })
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
        let html = html.filter(|s| !s.trim().is_empty() && s.len() <= MAX_TEXT_BYTES);
        let rtf = rtf.filter(|s| !s.trim().is_empty() && s.len() <= MAX_TEXT_BYTES);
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
            "SELECT id, kind, content, html_content, rtf_content, image_path, sha256, pinned, source FROM clips WHERE 1=1",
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
                html_content: r.get(3)?,
                rtf_content: r.get(4)?,
                image_path: r.get(5)?,
                sha256: r.get(6)?,
                pinned: r.get::<_, i64>(7)? != 0,
                source: r.get(8)?,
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

    pub(crate) fn get_by_id(&self, id: i64) -> Option<ClipRow> {
        let conn = lock(&self.conn);
        conn.query_row(
            "SELECT id, kind, content, html_content, rtf_content, image_path, sha256, pinned, source FROM clips WHERE id = ?1",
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
