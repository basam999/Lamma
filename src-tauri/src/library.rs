use crate::{convert::Format, phone::Item};
use anyhow::{Context, Result, bail, ensure};
use rusqlite::{Connection, OpenFlags, params};
use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::collections::HashSet;
use std::fs::{self, File, OpenOptions};
use std::io::{Read, Write};
use std::os::windows::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use tempfile::NamedTempFile;

const INDEX: &str = "lamma-library.db";
const LOCK: &str = ".lamma-lock";

#[derive(Deserialize)]
pub struct Selection {
    pub ticket: u64,
    pub ids: HashSet<String>,
    pub jpg: bool,
    pub mp4: bool,
    pub keep: bool,
}

fn local_path(value: &str) -> bool {
    Path::new(value)
        .components()
        .all(|c| matches!(c, std::path::Component::Normal(_)))
}

pub fn refresh(root: &Path, device: &str, items: &mut [Item]) -> Result<()> {
    for item in &mut *items {
        item.copied = false
    }
    let path = root.join(INDEX);
    if !path.try_exists()? {
        return Ok(());
    }
    let db = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    db.execute_batch("PRAGMA trusted_schema = OFF;")?;
    let mut existing = HashSet::new();
    if db.table_exists(None, "imports")? {
        let mut stmt =
            db.prepare("SELECT source,bytes,modified,output FROM imports WHERE phone=?")?;
        let mut rows = stmt.query([device])?;
        while let Some(row) = rows.next()? {
            let output: String = row.get(3)?;
            if local_path(&output) && root.join(output).is_file() {
                existing.insert((
                    row.get::<_, String>(0)?,
                    u64::try_from(row.get::<_, i64>(1)?)?,
                    row.get::<_, i64>(2)?,
                ));
            }
        }
    }
    // Read the original four-column library without modifying existing records.
    let mut previous = HashSet::new();
    if db.table_exists(None, "media")? {
        let mut old = db.prepare("SELECT afc_path,st_size,CAST(st_mtime AS INTEGER) FROM media")?;
        let mut rows = old.query([])?;
        while let Some(row) = rows.next()? {
            previous.insert((
                row.get::<_, String>(0)?,
                u64::try_from(row.get::<_, i64>(1)?)?,
                row.get::<_, i64>(2)?,
            ));
        }
    }
    for item in items {
        item.copied = existing.contains(&(item.path.clone(), item.bytes, item.modified))
            || (previous.contains(&(item.path.clone(), item.bytes, item.modified / 1_000_000_000))
                && root.join(&item.name).is_file());
    }
    Ok(())
}

pub struct Library {
    root: PathBuf,
    db: Connection,
    _lease: File,
}
fn sidecar(path: &Path) -> Result<File> {
    ensure!(!path.is_symlink(), "Unexpected link in library");
    Ok(OpenOptions::new()
        .create(true)
        .read(true)
        .write(true)
        .truncate(false)
        .attributes(2)
        .open(path)?)
}
impl Library {
    pub fn open(root: &Path) -> Result<Self> {
        let lease = sidecar(&root.join(LOCK))?;
        lease.try_lock().context("Destination in use")?;
        let path = root.join(INDEX);
        drop(sidecar(&path)?);
        let db = Connection::open(path)?;
        db.execute_batch(
            "PRAGMA trusted_schema=OFF;
            CREATE TABLE IF NOT EXISTS imports (
              phone TEXT NOT NULL, source TEXT NOT NULL, bytes INTEGER NOT NULL,
              modified INTEGER NOT NULL, output TEXT NOT NULL,
              imported TEXT DEFAULT CURRENT_TIMESTAMP,
              PRIMARY KEY(phone,source,bytes,modified)
            );",
        )?;
        Ok(Self {
            root: root.into(),
            db,
            _lease: lease,
        })
    }

    pub fn record(&self, device: &str, item: &Item, target: &Path) -> Result<()> {
        let relative = target.strip_prefix(&self.root)?.to_string_lossy();
        self.db.execute(
            "INSERT OR REPLACE INTO imports(phone,source,bytes,modified,output)
            VALUES(?,?,?,?,?)",
            params![
                device,
                item.path,
                i64::try_from(item.bytes)?,
                item.modified,
                relative
            ],
        )?;
        Ok(())
    }

    pub fn stage(&self, item: &Item, layout: &str) -> Result<Stage> {
        let dir = if layout == "months" {
            self.root.join(&item.taken[..4]).join(&item.taken[5..7])
        } else {
            self.root.clone()
        };
        fs::create_dir_all(&dir)?;
        ensure!(
            dir.canonicalize()?.starts_with(self.root.canonicalize()?),
            "Destination escapes library"
        );
        let name = if layout == "dates" {
            format!(
                "{}_{}",
                item.taken.replace('T', "_").replace(':', "-"),
                item.name
            )
        } else {
            item.name.clone()
        };
        let raw = NamedTempFile::new_in(&dir)?;
        Ok(Stage {
            dir,
            name,
            raw,
            hash: Sha256::new(),
        })
    }
}

pub struct Stage {
    dir: PathBuf,
    name: String,
    raw: NamedTempFile,
    hash: Sha256,
}

#[derive(Debug)]
pub enum FileIssue {
    Integrity,
    Conversion(Format),
}

impl std::fmt::Display for FileIssue {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{self:?}")
    }
}

impl std::error::Error for FileIssue {}

impl Stage {
    pub fn append(&mut self, chunk: &[u8]) -> Result<()> {
        self.raw.write_all(chunk)?;
        self.hash.update(chunk);
        Ok(())
    }

    pub fn finish(
        self,
        bytes: u64,
        settings: &Selection,
        stop: &AtomicBool,
        record: impl FnOnce(&Path) -> Result<()>,
    ) -> Result<PathBuf> {
        let Self {
            dir,
            name,
            raw,
            hash,
        } = self;
        raw.as_file().sync_all()?;
        ensure!(
            raw.as_file().metadata()?.len() == bytes,
            FileIssue::Integrity
        );
        let mut disk = Sha256::new();
        let mut reader = File::open(raw.path())?;
        let mut block = vec![0; 256 * 1024];
        loop {
            ensure!(!stop.load(Ordering::Relaxed), "Cancelled");
            let count = reader.read(&mut block)?;
            if count == 0 {
                break;
            }
            disk.update(&block[..count]);
        }
        drop(reader);
        ensure!(hash.finalize() == disk.finalize(), FileIssue::Integrity);
        ensure!(!stop.load(Ordering::Relaxed), "Cancelled");
        let format = Format::from_name(&name, settings.jpg, settings.mp4);
        let converted = if let Some(fmt) = format {
            let tmp = NamedTempFile::new_in(&dir)?;
            fmt.write(raw.path(), tmp.path(), stop)
                .context(FileIssue::Conversion(fmt))?;
            Some(tmp)
        } else {
            None
        };
        ensure!(!stop.load(Ordering::Relaxed), "Cancelled");
        let (stem, ext) = name.rsplit_once('.').context("Missing extension")?;
        let (target, original) = reserve_names(&dir, stem, ext, format, settings.keep)?;
        // Only roll back paths created by this attempt. A retry must not leave
        // duplicate media if persisting the second file or recording it failed.
        let keep_original = converted.is_some() && settings.keep;
        if let Some(new) = converted {
            if keep_original {
                raw.persist_noclobber(&original)?;
            }
            if let Err(err) = new.persist_noclobber(&target) {
                if keep_original {
                    fs::remove_file(&original)?;
                }
                return Err(err.into());
            }
        } else {
            raw.persist_noclobber(&target)?;
        }
        if let Err(err) = record(&target) {
            fs::remove_file(&target)?;
            if keep_original {
                fs::remove_file(&original)?;
            }
            return Err(err);
        }
        Ok(target)
    }
}

fn reserve_names(
    dir: &Path,
    stem: &str,
    ext: &str,
    format: Option<Format>,
    keep: bool,
) -> Result<(PathBuf, PathBuf)> {
    for i in 0..100_000 {
        let prefix = if i == 0 {
            stem.to_string()
        } else {
            format!("{stem} ({i})")
        };
        let suffix = format.map(Format::extension).unwrap_or(ext);
        let target = dir.join(format!("{prefix}.{suffix}"));
        let original = dir.join(format!("{prefix}.{ext}"));
        if !target.try_exists()? && (!keep || !original.try_exists()?) {
            return Ok((target, original));
        }
    }
    bail!("Too many matching names")
}

#[cfg(test)]
mod tests {
    use super::*;
    fn sample() -> Item {
        Item {
            id: "1".into(),
            path: "/DCIM/100APPLE/A.JPG".into(),
            name: "A.JPG".into(),
            taken: "2026-03-10T09:30".into(),
            modified: 1000,
            bytes: 4,
            kind: "photos",
            favorite: false,
            copied: false,
        }
    }
    fn prefs() -> Selection {
        Selection {
            ids: HashSet::new(),
            ticket: 1,
            jpg: true,
            mp4: true,
            keep: false,
        }
    }
    #[test]
    fn verify_no_overwrite_and_rescan() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let root = dir.path();
        let db = Library::open(root)?;
        assert!(Library::open(root).is_err());
        let mut data = [sample()];
        fs::write(root.join("A.JPG"), b"before")?;
        let mut stage = db.stage(&data[0], "plain")?;
        stage.append(b"test")?;
        let target = stage.finish(4, &prefs(), &AtomicBool::new(false), |path| {
            db.record("one", &data[0], path)
        })?;
        assert_eq!(target, root.join("A (1).JPG"));
        assert_eq!(fs::read(root.join("A.JPG"))?, b"before");
        assert_eq!(fs::read(&target)?, b"test");
        refresh(root, "one", &mut data)?;
        assert!(data[0].copied);
        refresh(root, "two", &mut data)?;
        assert!(!data[0].copied);
        Ok(())
    }

    #[test]
    fn failed_import_leaves_no_media() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let db = Library::open(dir.path())?;
        let mut stage = db.stage(&sample(), "months")?;
        stage.append(b"data")?;
        assert!(
            stage
                .finish(5, &prefs(), &AtomicBool::new(false), |_| Ok(()))
                .is_err()
        );
        assert_eq!(dir.path().join("2026/03").read_dir()?.count(), 0);
        let stage = db.stage(&sample(), "plain")?;
        assert!(
            stage
                .finish(0, &prefs(), &AtomicBool::new(true), |_| Ok(()))
                .is_err()
        );
        assert!(!dir.path().join("A.JPG").exists());
        fs::write(dir.path().join("A.JPG"), b"original")?;
        let mut stage = db.stage(&sample(), "plain")?;
        stage.append(b"test")?;
        assert!(
            stage
                .finish(4, &prefs(), &AtomicBool::new(false), |_| bail!(
                    "database unavailable"
                ))
                .is_err()
        );
        assert!(!dir.path().join("A (1).JPG").exists());
        assert_eq!(fs::read(dir.path().join("A.JPG"))?, b"original");
        Ok(())
    }

    #[test]
    fn same_suffix_for_both_copies() -> Result<()> {
        let dir = tempfile::tempdir()?;
        fs::write(dir.path().join("photo.JPG"), b"test")?;
        let (jpeg, heic) = reserve_names(dir.path(), "photo", "heic", Some(Format::Photo), true)?;
        assert!(jpeg.ends_with("photo (1).JPG") && heic.ends_with("photo (1).heic"));
        Ok(())
    }
}
