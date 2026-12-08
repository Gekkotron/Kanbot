//! Images attached to cards (docs/BEHAVIOR.md, B.1.8). The type comes from the file's
//! signature, never from its name or the client's Content-Type; SVG is left out on purpose
//! because it can carry script.

use std::collections::HashMap;
use std::hash::{BuildHasher, Hasher, RandomState};
use std::path::{Path, PathBuf};

use rusqlite::{Connection, OptionalExtension, Row, params};
use serde::Serialize;

use super::history;
use super::tasks::require_exists;
use super::{Result, StoreError};
use crate::domain::time::now_iso;

pub const MAX_BYTES: usize = 10 * 1024 * 1024;
pub const MAX_PER_TASK: i64 = 20;

/// The attachment JSON, in the field order clients see.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Attachment {
    pub id: String,
    pub filename: String,
    pub mime: String,
    pub size: i64,
    pub created_at: String,
    pub actor: String,
    pub url: String,
    pub path: String,
}

/// `(mime, extension)` of a PNG, JPEG, GIF or WebP image, by its first bytes.
pub fn sniff_image(data: &[u8]) -> Option<(&'static str, &'static str)> {
    if data.starts_with(b"\x89PNG\r\n\x1a\n") {
        Some(("image/png", "png"))
    } else if data.starts_with(b"\xff\xd8\xff") {
        Some(("image/jpeg", "jpg"))
    } else if data.starts_with(b"GIF87a") || data.starts_with(b"GIF89a") {
        Some(("image/gif", "gif"))
    } else if data.len() >= 12 && &data[..4] == b"RIFF" && &data[8..12] == b"WEBP" {
        Some(("image/webp", "webp"))
    } else {
        None
    }
}

fn ext_of(mime: &str) -> &'static str {
    match mime {
        "image/png" => "png",
        "image/jpeg" => "jpg",
        "image/gif" => "gif",
        "image/webp" => "webp",
        _ => "bin",
    }
}

/// The shown name: the part after the last `/` or `\`, control characters removed,
/// trimmed, at most 120 characters; `image.<ext>` when nothing is left.
pub fn clean_filename(name: Option<&str>, ext: &str) -> String {
    let name = name.unwrap_or("").replace('\\', "/");
    let base = name.rsplit('/').next().unwrap_or("");
    let cleaned: String = base
        .chars()
        .filter(|c| !matches!(*c as u32, 0..=0x1f | 0x7f))
        .collect();
    let cleaned: String = cleaned.trim().chars().take(120).collect();
    if cleaned.is_empty() {
        format!("image.{ext}")
    } else {
        cleaned
    }
}

fn token_hex8() -> String {
    format!("{:016x}", RandomState::new().build_hasher().finish())
}

fn absolute(p: PathBuf) -> PathBuf {
    std::path::absolute(&p).unwrap_or(p)
}

fn file_path(att_dir: &Path, task_id: &str, att_id: &str, ext: &str) -> PathBuf {
    absolute(att_dir.join(task_id).join(format!("{att_id}.{ext}")))
}

fn from_row(att_dir: &Path, r: &Row) -> rusqlite::Result<Attachment> {
    let id: String = r.get(0)?;
    let task_id: String = r.get(1)?;
    let mime: String = r.get(3)?;
    let path = file_path(att_dir, &task_id, &id, ext_of(&mime));
    Ok(Attachment {
        url: format!("/api/tasks/{task_id}/attachments/{id}"),
        filename: r.get(2)?,
        size: r.get(4)?,
        created_at: r.get(5)?,
        actor: r.get(6)?,
        path: path.to_string_lossy().into_owned(),
        mime,
        id,
    })
}

const COLUMNS: &str = "id, task_id, filename, mime, size, created_at, actor";

/// Store an image for a card and log it. The file is written inside the caller's
/// transaction; when anything fails the file is removed again.
pub fn add(
    conn: &Connection,
    att_dir: &Path,
    task_id: &str,
    data: &[u8],
    filename: Option<&str>,
    actor: &str,
) -> Result<Attachment> {
    if data.len() > MAX_BYTES {
        return Err(StoreError::TooLarge(format!(
            "image is {} MB; the limit is {} MB",
            data.len() / (1024 * 1024),
            MAX_BYTES / (1024 * 1024)
        )));
    }
    let (mime, ext) = sniff_image(data).ok_or_else(|| {
        StoreError::Invalid("only PNG, JPEG, GIF or WebP images can be attached".into())
    })?;
    require_exists(conn, task_id)?;
    let n: i64 = conn.query_row(
        "SELECT COUNT(*) FROM task_attachments WHERE task_id=?1",
        [task_id],
        |r| r.get(0),
    )?;
    if n >= MAX_PER_TASK {
        return Err(StoreError::Invalid(format!(
            "a card holds at most {MAX_PER_TASK} images; remove one first"
        )));
    }
    let id = token_hex8();
    let filename = clean_filename(filename, ext);
    let created_at = now_iso();
    let actor = if actor.is_empty() { "user" } else { actor };
    conn.execute(
        "INSERT INTO task_attachments (id, task_id, filename, mime, size, created_at, actor) \
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
        params![
            id,
            task_id,
            filename,
            mime,
            data.len() as i64,
            created_at,
            actor
        ],
    )?;
    history::insert(
        conn,
        task_id,
        &created_at,
        actor,
        "attach",
        (None, None),
        Some(&filename),
    )?;
    let path = file_path(att_dir, task_id, &id, ext);
    if let Err(e) = write_file(&path, data) {
        let _ = std::fs::remove_file(&path);
        return Err(e.into());
    }
    Ok(Attachment {
        url: format!("/api/tasks/{task_id}/attachments/{id}"),
        path: path.to_string_lossy().into_owned(),
        mime: mime.into(),
        size: data.len() as i64,
        id,
        filename,
        created_at,
        actor: actor.into(),
    })
}

fn write_file(path: &Path, data: &[u8]) -> std::io::Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let mut part = path.as_os_str().to_owned();
    part.push(".part");
    let part = PathBuf::from(part);
    std::fs::write(&part, data)?;
    std::fs::rename(&part, path)
}

/// One of the card's images with the path of its file.
pub fn get(
    conn: &Connection,
    att_dir: &Path,
    task_id: &str,
    att_id: &str,
) -> Result<Option<(Attachment, PathBuf)>> {
    let found = conn
        .query_row(
            &format!("SELECT {COLUMNS} FROM task_attachments WHERE id=?1 AND task_id=?2"),
            [att_id, task_id],
            |r| from_row(att_dir, r),
        )
        .optional()?;
    Ok(found.map(|a| {
        let path = PathBuf::from(&a.path);
        (a, path)
    }))
}

/// Remove an image (row, then file) and log it; `false` when there was none.
pub fn delete(
    conn: &Connection,
    att_dir: &Path,
    task_id: &str,
    att_id: &str,
    actor: &str,
) -> Result<bool> {
    let Some((att, path)) = get(conn, att_dir, task_id, att_id)? else {
        return Ok(false);
    };
    conn.execute("DELETE FROM task_attachments WHERE id=?1", [att_id])?;
    history::insert(
        conn,
        task_id,
        &now_iso(),
        actor,
        "detach",
        (None, None),
        Some(&att.filename),
    )?;
    let _ = std::fs::remove_file(path);
    Ok(true)
}

/// The images of several cards in upload order, keyed by card id.
pub fn for_tasks(
    conn: &Connection,
    att_dir: &Path,
    ids: &[String],
) -> Result<HashMap<String, Vec<Attachment>>> {
    let mut out: HashMap<String, Vec<Attachment>> = HashMap::new();
    for chunk in ids.chunks(500) {
        let marks = vec!["?"; chunk.len()].join(",");
        let mut st = conn.prepare(&format!(
            "SELECT {COLUMNS} FROM task_attachments WHERE task_id IN ({marks}) \
             ORDER BY created_at, rowid"
        ))?;
        let rows = st.query_map(rusqlite::params_from_iter(chunk), |r| {
            Ok((r.get::<_, String>(1)?, from_row(att_dir, r)?))
        })?;
        for row in rows {
            let (task_id, a) = row?;
            out.entry(task_id).or_default().push(a);
        }
    }
    Ok(out)
}
