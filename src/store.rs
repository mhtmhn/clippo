use anyhow::{ensure, Context, Result};
use fs2::FileExt as LockExt;
use gtk::{gio, glib, prelude::*};
use image::{ImageFormat, ImageReader};
use rusqlite::{functions::FunctionFlags, params, Connection, OptionalExtension};
use std::{
    env, fs,
    fs::{DirBuilder, File},
    io::{Cursor, Read, Write},
    os::unix::fs::DirBuilderExt,
    path::{Path, PathBuf},
    time::{Duration, SystemTime, UNIX_EPOCH},
};
use tempfile::NamedTempFile;

pub const TEXT_LIMIT: u64 = 1024 * 1024;
pub const IMAGE_LIMIT: u64 = 24 * 1024 * 1024;
const ITEM_BUDGET: usize = 300;
const BYTE_BUDGET: usize = 128 * 1024 * 1024;

pub fn now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_micros() as i64
}

pub fn data_dir() -> Result<PathBuf> {
    if let Some(base) = env::var_os("XDG_DATA_HOME")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
    {
        return Ok(base.join("clippo"));
    }
    Ok(PathBuf::from(env::var_os("HOME").context("HOME is unset")?).join(".local/share/clippo"))
}

pub struct Capture {
    mime: &'static str,
    bytes: Vec<u8>,
    description: String,
    thumbnail: Option<Vec<u8>>,
}

fn image_type(mime: &str) -> Option<(ImageFormat, &'static str, &'static str)> {
    match mime {
        "image/png" => Some((ImageFormat::Png, "png", "image/png")),
        "image/jpeg" => Some((ImageFormat::Jpeg, "jpg", "image/jpeg")),
        "image/webp" => Some((ImageFormat::WebP, "webp", "image/webp")),
        _ => None,
    }
}

impl Capture {
    pub fn read(mime: &str, input: impl Read) -> Result<Option<Self>> {
        let is_text = matches!(
            mime,
            "text/plain" | "text/plain;charset=utf-8" | "UTF8_STRING"
        );
        let files = matches!(
            mime,
            "text/uri-list" | "x-special/gnome-copied-files" | "application/x-gnome-copied-files"
        );
        let limit = if is_text || files {
            TEXT_LIMIT
        } else {
            IMAGE_LIMIT
        };
        let mut bytes = Vec::new();
        input.take(limit + 1).read_to_end(&mut bytes)?;
        if bytes.is_empty() || bytes.len() as u64 > limit {
            return Ok(None);
        }
        if files {
            let source = std::str::from_utf8(&bytes)?.trim_end_matches('\0');
            let mut lines = source.lines();
            if mime != "text/uri-list" {
                ensure!(
                    matches!(lines.next(), Some("copy" | "cut")),
                    "Invalid file selection"
                );
            }
            let mut uris = Vec::new();
            let mut names = Vec::new();
            let mut unique = std::collections::HashSet::new();
            for uri in lines
                .map(str::trim)
                .filter(|s| !s.is_empty() && !s.starts_with('#'))
            {
                ensure!(
                    !uri.contains(['\0', '\r']) && glib::Uri::parse_scheme(uri).is_some(),
                    "Invalid file URI"
                );
                let file = gio::File::for_uri(uri);
                let canonical = file.uri().to_string();
                if !unique.insert(canonical.clone()) {
                    continue;
                }
                names.push(
                    file.basename()
                        .map(|p| p.to_string_lossy().into_owned())
                        .unwrap_or_else(|| uri.to_owned()),
                );
                uris.push(canonical);
            }
            if uris.is_empty() {
                return Ok(None);
            }
            return Ok(Some(Self {
                mime: "text/uri-list",
                bytes: uris.join("\n").into_bytes(),
                description: names.join(", "),
                thumbnail: None,
            }));
        }
        if is_text {
            let body = std::str::from_utf8(&bytes).context("Clipboard text is not UTF-8")?;
            ensure!(!body.contains('\0'), "Clipboard text contains a NUL");
            return Ok(Some(Self {
                mime: "text/plain",
                bytes,
                description: String::new(),
                thumbnail: None,
            }));
        }

        let (format, _, mime) = image_type(mime).context("Unsupported clipboard format")?;
        let reader = || ImageReader::with_format(Cursor::new(&bytes), format);
        let (w, h) = reader().into_dimensions()?;
        ensure!(
            w > 0 && h > 0 && u64::from(w) * u64::from(h) <= 40_000_000,
            "Image exceeds pixel limit"
        );
        let thumb = reader().decode()?.thumbnail(108, 72);
        let mut thumbnail = Cursor::new(Vec::new());
        thumb.write_to(&mut thumbnail, ImageFormat::Png)?;
        let description = format!("{} image · {w} × {h}", mime[6..].to_uppercase());
        Ok(Some(Self {
            mime,
            bytes,
            description,
            thumbnail: Some(thumbnail.into_inner()),
        }))
    }
}

#[derive(Clone)]
pub struct Item {
    pub id: i64,
    pub mime: String,
    pub title: String,
    pub filename: Option<String>,
    pub thumbnail: Option<Vec<u8>>,
    pub bytes: i64,
    pub seen: i64,
}

const ITEM_COLUMNS: &str = "c.id,c.mime,substr(coalesce(nullif(c.description,''),c.body),1,240),c.filename,c.thumb,c.bytes,c.seen";
const SET_CURRENT: &str = "INSERT INTO current_clip(slot,clip,changed) VALUES(1,?,?)
    ON CONFLICT(slot) DO UPDATE SET clip=excluded.clip,changed=excluded.changed WHERE excluded.changed>=current_clip.changed";
#[derive(Clone, Copy)]
pub enum Edit {
    Trash,
    Restore,
    Delete,
}

fn read_item(r: &rusqlite::Row<'_>) -> rusqlite::Result<Item> {
    Ok(Item {
        id: r.get(0)?,
        mime: r.get(1)?,
        title: r.get(2)?,
        filename: r.get(3)?,
        thumbnail: r.get(4)?,
        bytes: r.get(5)?,
        seen: r.get(6)?,
    })
}

pub struct Store {
    db: Connection,
    root: PathBuf,
    items: usize,
    budget: usize,
}

fn private_dir(path: &Path) -> Result<()> {
    DirBuilder::new().recursive(true).mode(0o700).create(path)?;
    Ok(())
}

impl Store {
    pub fn open(root: PathBuf) -> Result<Self> {
        private_dir(&root.join("images"))?;
        let _guard = Self::lock(&root)?;
        let db = Connection::open(root.join("history.sqlite3"))?;
        db.busy_timeout(Duration::from_secs(5))?;
        db.execute_batch(
            "PRAGMA foreign_keys=ON; PRAGMA auto_vacuum=FULL;
            CREATE TABLE IF NOT EXISTS clips (
                id INTEGER PRIMARY KEY AUTOINCREMENT, digest TEXT NOT NULL UNIQUE,
                mime TEXT NOT NULL, body TEXT, description TEXT NOT NULL,
                filename TEXT UNIQUE, thumb BLOB, bytes INTEGER NOT NULL, seen INTEGER NOT NULL
            );
            CREATE INDEX IF NOT EXISTS recent ON clips(seen DESC, id DESC);
            CREATE TABLE IF NOT EXISTS trash (clip INTEGER PRIMARY KEY REFERENCES clips(id) ON DELETE CASCADE, deleted INTEGER NOT NULL);
            CREATE TABLE IF NOT EXISTS current_clip (slot INTEGER PRIMARY KEY CHECK(slot=1),
                clip INTEGER REFERENCES clips(id) ON DELETE SET NULL, changed INTEGER NOT NULL);
            CREATE TABLE IF NOT EXISTS current_extra (position INTEGER PRIMARY KEY,
                clip INTEGER UNIQUE NOT NULL REFERENCES clips(id) ON DELETE CASCADE);
            CREATE TRIGGER IF NOT EXISTS replace_current AFTER UPDATE ON current_clip
                BEGIN DELETE FROM current_extra; END;",
        )?;
        if db.query_row("PRAGMA user_version", [], |r| r.get::<_, i64>(0))? == 0 {
            db.execute_batch(
                "BEGIN IMMEDIATE; ALTER TABLE clips ADD COLUMN added INTEGER;
                UPDATE clips SET added=seen; PRAGMA user_version=1; COMMIT;",
            )?;
        }
        db.create_scalar_function("fold", 1, FunctionFlags::SQLITE_DETERMINISTIC, |ctx| {
            Ok(ctx
                .get::<Option<String>>(0)?
                .unwrap_or_default()
                .to_lowercase())
        })?;
        let store = Self {
            db,
            root,
            items: ITEM_BUDGET,
            budget: BYTE_BUDGET,
        };
        store.sweep()?;
        Ok(store)
    }

    // Serialize commits and sidecar cleanup across independent capture processes.
    fn lock(root: &Path) -> Result<File> {
        let file = File::options()
            .create(true)
            .truncate(false)
            .write(true)
            .open(root.join(".lock"))?;
        LockExt::lock_exclusive(&file)?;
        Ok(file)
    }

    pub fn image_path(&self, name: &str) -> PathBuf {
        self.root.join("images").join(name)
    }

    fn sweep(&self) -> Result<()> {
        let mut query = self
            .db
            .prepare("SELECT filename FROM clips WHERE filename IS NOT NULL")?;
        let live = query
            .query_map([], |r| r.get::<_, String>(0))?
            .collect::<rusqlite::Result<std::collections::HashSet<_>>>()?;
        for entry in fs::read_dir(self.root.join("images"))? {
            let entry = entry?;
            let name = entry.file_name();
            let name = name.to_string_lossy();
            if (name.starts_with("clippo-") || name.starts_with(".tmp"))
                && !live.contains(name.as_ref())
            {
                fs::remove_file(entry.path())?;
            }
        }
        Ok(())
    }

    pub fn save(&mut self, capture: Capture, seen: i64) -> Result<()> {
        let _guard = Self::lock(&self.root)?;
        let mut hash = blake3::Hasher::new();
        hash.update(capture.mime.as_bytes());
        hash.update(&[0]);
        if capture.mime == "text/uri-list" {
            let mut uris: Vec<_> = std::str::from_utf8(&capture.bytes)?.lines().collect();
            uris.sort_unstable();
            hash.update(uris.join("\n").as_bytes());
        } else {
            hash.update(&capture.bytes);
        }
        let digest = hash.finalize().to_hex().to_string();
        let mut body = None;
        let mut filename = None;
        if let Some((_, ext, _)) = image_type(capture.mime) {
            let name = format!("clippo-{digest}.{ext}");
            let path = self.image_path(&name);
            if !path.exists() {
                let mut temp = NamedTempFile::new_in(path.parent().unwrap())?;
                temp.write_all(&capture.bytes)?;
                temp.as_file().sync_all()?;
                temp.persist(&path)?;
                File::open(path.parent().unwrap())?.sync_all()?;
            }
            filename = Some(name);
        } else {
            body = Some(std::str::from_utf8(&capture.bytes)?);
        }
        let tx = self.db.transaction()?;
        let id: i64 = tx.query_row(
            "INSERT INTO clips(digest,mime,body,description,filename,thumb,bytes,seen,added)
            VALUES(?,?,?,?,?,?,?,?8,?8) ON CONFLICT(digest) DO UPDATE SET seen=max(seen,excluded.seen) RETURNING id",
            params![
                digest,
                capture.mime,
                body,
                capture.description,
                filename,
                capture.thumbnail,
                capture.bytes.len(),
                seen
            ], |r|r.get(0),
        )?;
        tx.execute("DELETE FROM trash WHERE clip=? AND deleted<=?", (id, seen))?;
        tx.execute(SET_CURRENT, (id, seen))?;
        tx.execute(
            "DELETE FROM clips WHERE id IN (
            SELECT id FROM (
                SELECT id, row_number() OVER recent AS n,
                    sum(bytes + coalesce(length(thumb),0)) OVER recent AS used
                FROM clips LEFT JOIN trash ON clip=id WINDOW recent AS (ORDER BY (deleted IS NULL) DESC, coalesce(deleted,seen) DESC, id DESC ROWS UNBOUNDED PRECEDING)
            ) WHERE n > ? OR used > ?)",
            (self.items, self.budget),
        )?;
        tx.commit()?;
        self.sweep()
    }

    pub fn search(&self, term: &str, limit: usize, trashed: bool) -> Result<Vec<Item>> {
        let mut query = self.db.prepare_cached(&format!(
            "SELECT {ITEM_COLUMNS} FROM clips c LEFT JOIN trash t ON t.clip=c.id
            WHERE (t.clip IS NOT NULL)=?3 AND (?1='' OR instr(fold(c.body),?1)>0
                OR instr(fold(c.description),?1)>0 OR instr(c.mime,?1)>0)
            ORDER BY coalesce(t.deleted,c.added,c.seen) DESC,c.id DESC LIMIT ?2"
        ))?;
        let rows = query.query_map((term.trim().to_lowercase(), limit, trashed), read_item)?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    #[cfg(test)]
    pub fn current(&self) -> Result<Option<Item>> {
        Ok(self
            .db
            .query_row(
                &format!(
                    "SELECT {ITEM_COLUMNS} FROM current_clip s JOIN clips c ON c.id=s.clip
            WHERE NOT EXISTS(SELECT 1 FROM trash WHERE clip=c.id)"
                ),
                [],
                read_item,
            )
            .optional()?)
    }

    pub fn current_items(&self) -> Result<Vec<Item>> {
        let mut q=self.db.prepare_cached(&format!("SELECT {ITEM_COLUMNS} FROM (
            SELECT 0 AS position,clip FROM current_clip UNION ALL SELECT position,clip FROM current_extra
            ) s JOIN clips c ON c.id=s.clip WHERE NOT EXISTS(SELECT 1 FROM trash WHERE clip=c.id)
            ORDER BY s.position"))?;
        let rows = q.query_map([], read_item)?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    pub fn select_group(&mut self, ids: &[i64], when: i64) -> Result<()> {
        let tx = self.db.transaction()?;
        if tx.execute(SET_CURRENT, (ids.first().copied(), when))? > 0 {
            for (idx, id) in ids.iter().enumerate().skip(1) {
                tx.execute(
                    "INSERT INTO current_extra(position,clip) VALUES(?,?)",
                    (idx, id),
                )?;
            }
        }
        tx.commit()?;
        Ok(())
    }

    pub fn select(&self, id: Option<i64>, when: i64) -> Result<()> {
        self.db.execute(SET_CURRENT, (id, when))?;
        Ok(())
    }

    pub fn text(&self, id: i64) -> Result<String> {
        self.db
            .query_row(
                "SELECT body FROM clips WHERE id=? AND body IS NOT NULL",
                [id],
                |r| r.get(0),
            )
            .optional()?
            .context("This item has expired")
    }

    pub fn edit(&mut self, ids: &[i64], action: Edit) -> Result<()> {
        let _guard = Self::lock(&self.root)?;
        let tx = self.db.transaction()?;
        let at = now();
        for id in ids {
            if !matches!(action, Edit::Restore) {
                tx.execute("UPDATE current_clip SET clip=NULL WHERE clip=?1 OR EXISTS(SELECT 1 FROM current_extra WHERE clip=?1)", [id])?;
            }
            match action {
                Edit::Trash => {
                    tx.execute(
                        "INSERT OR IGNORE INTO trash SELECT id,? FROM clips WHERE id=?",
                        (at, id),
                    )?;
                }
                Edit::Restore => {
                    tx.execute("DELETE FROM trash WHERE clip=?", [id])?;
                }
                Edit::Delete => {
                    tx.execute("DELETE FROM clips WHERE id=?", [id])?;
                }
            }
        }
        tx.commit()?;
        if matches!(action, Edit::Delete) {
            self.sweep()?;
        }
        Ok(())
    }

    pub fn clear(&mut self) -> Result<()> {
        let _guard = Self::lock(&self.root)?;
        self.db.execute("DELETE FROM clips", [])?;
        self.sweep()
    }

    pub fn version(&self) -> Result<i64> {
        Ok(self.db.query_row("PRAGMA data_version", [], |r| r.get(0))?)
    }

    pub fn stats(&self) -> Result<(usize, usize)> {
        Ok(self.db.query_row(
            "SELECT count(*),coalesce(sum(bytes),0) FROM clips WHERE NOT EXISTS(SELECT 1 FROM trash WHERE clip=id)",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?)
    }
}

pub fn ingest(mime: &str, input: impl Read, seen: i64) -> Result<()> {
    let capture = Capture::read(mime, input);
    let mut store = Store::open(data_dir()?)?;
    match capture {
        Ok(Some(clip)) => store.save(clip, seen),
        other => {
            store.select(None, seen)?;
            other.map(|_| ())
        }
    }
}

#[cfg(test)]
mod tests;
