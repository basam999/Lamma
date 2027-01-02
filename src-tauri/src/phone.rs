use anyhow::{Result, bail, ensure};
use chrono::{DateTime, Local};
use idevice::{
    IdeviceService,
    afc::{AfcClient, opcode::AfcFopenMode},
    lockdown::LockdownClient,
    usbmuxd::{Connection, UsbmuxdAddr, UsbmuxdDevice},
};
use rusqlite::Connection as Database;
use serde::Serialize;
use std::{
    collections::{HashMap, HashSet},
    fs::File,
    io::Write,
    path::Path,
    time::Duration,
};
use tokio::time::timeout;

pub async fn detect(preferred: Option<&str>) -> Result<Option<UsbmuxdDevice>> {
    let mut mux = UsbmuxdAddr::default().connect(1).await?;
    let mut usb: Vec<_> = mux
        .get_devices()
        .await?
        .into_iter()
        .filter(|device| device.connection_type == Connection::Usb)
        .collect();
    usb.sort_by_key(|device| (preferred != Some(device.udid.as_str()), device.device_id));
    Ok(usb.into_iter().next())
}

pub async fn connect(device: &UsbmuxdDevice) -> Result<AfcClient> {
    let provider = device.to_provider(UsbmuxdAddr::default(), "Lamma");
    Ok(AfcClient::connect(&provider).await?)
}

pub async fn name(device: &UsbmuxdDevice) -> Option<String> {
    let provider = device.to_provider(UsbmuxdAddr::default(), "Lamma");
    let mut session = LockdownClient::connect(&provider).await.ok()?;
    session
        .get_value(Some("DeviceName"), None)
        .await
        .ok()?
        .as_string()
        .map(str::to_owned)
}

#[derive(Clone, Debug, Serialize)]
pub struct Item {
    pub id: String,
    pub name: String,
    pub bytes: u64,
    pub taken: String,
    pub favorite: bool,
    pub kind: &'static str,
    pub copied: bool,
    #[serde(skip)]
    pub path: String,
    #[serde(skip)]
    pub modified: i64,
}

pub struct Index {
    pub items: Vec<Item>,
    pub metadata: bool,
    pub missed: usize,
}

#[derive(Default)]
struct Photo {
    taken: Option<i64>,
    favorite: bool,
    excluded: bool,
    subtype: i32,
}

pub async fn download(
    afc: &mut AfcClient,
    path: &str,
    mut left: u64,
    mut sink: impl FnMut(&[u8]) -> Result<()>,
) -> Result<()> {
    let mut file = timeout(
        Duration::from_secs(12),
        afc.open(path, AfcFopenMode::RdOnly),
    )
    .await??;
    let result = async {
        while left > 0 {
            let count = left.min(512 * 1024) as usize;
            let block = timeout(Duration::from_secs(20), file.read_n(count)).await??;
            ensure!(
                !block.is_empty() && block.len() <= count,
                "Incomplete USB read"
            );
            sink(&block)?;
            left -= block.len() as u64;
        }
        Ok(())
    }
    .await;
    timeout(Duration::from_secs(8), file.close()).await??;
    result
}

fn read_catalog(path: &Path) -> Result<HashMap<String, Photo>> {
    let db = Database::open_with_flags(path, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    db.execute_batch("PRAGMA trusted_schema=OFF; PRAGMA query_only=ON;")?;
    let mut query = db.prepare(
        "SELECT ZDIRECTORY,ZFILENAME,CAST(ZDATECREATED AS INTEGER),
        COALESCE(ZFAVORITE,0),COALESCE(ZHIDDEN,0),COALESCE(ZTRASHEDSTATE,0),COALESCE(ZKINDSUBTYPE,0)
        FROM ZASSET WHERE ZDIRECTORY IS NOT NULL AND ZFILENAME IS NOT NULL",
    )?;
    let mut entries = HashMap::new();
    let mut cursor = query.query([])?;
    while let Some(row) = cursor.next()? {
        let directory: String = row.get(0)?;
        let name: String = row.get(1)?;
        let key = format!("{directory}/{name}")
            .trim_start_matches('/')
            .to_ascii_lowercase();
        let taken = row
            .get::<_, Option<i64>>(2)?
            .and_then(|v| v.checked_add(978307200));
        let photo = Photo {
            taken,
            favorite: row.get(3)?,
            excluded: row.get::<_, bool>(4)? || row.get::<_, i64>(5)? != 0,
            subtype: row.get(6)?,
        };
        entries.insert(key, photo);
    }
    ensure!(!entries.is_empty(), "No photo records");
    Ok(entries)
}

async fn catalog(afc: &mut AfcClient) -> Result<HashMap<String, Photo>> {
    let cache = tempfile::tempdir()?;
    for name in ["Photos.sqlite", "Photos.sqlite-wal"] {
        let remote = format!("/PhotoData/{name}");
        let info = match afc.get_file_info(&*remote).await {
            Err(_) if name.ends_with("-wal") => continue,
            other => other?,
        };
        ensure!(info.size < 2_000_000_000, "Library exceeds metadata limit");
        let mut file = File::create(cache.path().join(name))?;
        download(afc, &remote, info.size as u64, |block| {
            Ok(file.write_all(block)?)
        })
        .await?;
    }
    read_catalog(&cache.path().join("Photos.sqlite"))
}

fn safe_component(name: &str) -> bool {
    !name.is_empty()
        && !name.starts_with('.')
        && !name.ends_with(['.', ' '])
        && !name.contains(['\\', '/', ':', '*', '?', '"', '<', '>', '|'])
        && !name.chars().any(char::is_control)
}
fn media_kind(ext: &str) -> Option<&'static str> {
    match ext {
        "heic" | "heif" | "jpg" | "jpeg" | "png" | "dng" | "tif" | "tiff" | "gif" | "webp"
        | "avif" => Some("photos"),
        "mov" | "mp4" | "m4v" => Some("videos"),
        _ => None,
    }
}

pub async fn scan(afc: &mut AfcClient, mut report: impl FnMut(usize, &str)) -> Result<Index> {
    report(0, "reading-photos");
    let tags = catalog(afc).await.unwrap_or_default();
    let metadata = !tags.is_empty();
    let mut items = Vec::new();
    let mut missed = 0;
    let dirs = afc.list_dir("/DCIM").await?;
    report(0, "files");
    for folder in dirs.into_iter().filter(|s| safe_component(s)) {
        let root = format!("DCIM/{folder}");
        let Ok(names) = afc.list_dir(format!("/{root}")).await else {
            missed += 1;
            continue;
        };
        let files: HashSet<_> = names.iter().map(|n| n.to_ascii_lowercase()).collect();
        for name in names.into_iter().filter(|s| safe_component(s)) {
            let lower = name.to_ascii_lowercase();
            let Some((stem, ext)) = lower.rsplit_once('.') else {
                continue;
            };
            let Some(mut kind) = media_kind(ext) else {
                continue;
            };
            let path = format!("/{root}/{name}");
            let key = format!("{root}/{stem}").to_ascii_lowercase();
            let paired = ext == "mov"
                && ["heic", "jpg", "jpeg"]
                    .iter()
                    .any(|e| files.contains(&format!("{stem}.{e}")));
            let photo = tags.get(&format!("{key}.{ext}")).or_else(|| {
                if !paired {
                    return None;
                }
                ["heic", "jpg", "jpeg"]
                    .iter()
                    .find_map(|e| tags.get(&format!("{key}.{e}")))
            });
            if photo.is_some_and(|p| p.excluded) {
                continue;
            }
            // Missing entries may belong to a hidden item or an edit.
            if metadata && photo.is_none() {
                missed += 1;
                continue;
            }
            let info = match timeout(Duration::from_secs(10), afc.get_file_info(&*path)).await? {
                Ok(info) if info.st_ifmt == "S_IFREG" && info.size > 0 => info,
                _ => {
                    missed += 1;
                    continue;
                }
            };
            let sub = photo.map(|p| p.subtype).unwrap_or_default();
            kind = match kind {
                "photos" if files.contains(&format!("{stem}.mov")) => "livePhotos",
                "videos" if paired => "liveVideos",
                "photos" if sub == 10 => "screenshots",
                "videos" if sub == 11 => "screenRecordings",
                _ => kind,
            };
            let date = photo
                .and_then(|p| p.taken)
                .and_then(|secs| DateTime::from_timestamp(secs, 0))
                .unwrap_or(info.creation.and_utc())
                .with_timezone(&Local);
            let modified = info
                .modified
                .and_utc()
                .timestamp_nanos_opt()
                .unwrap_or_default();
            items.push(Item {
                id: items.len().to_string(),
                name,
                path,
                modified,
                kind,
                favorite: photo.is_some_and(|p| p.favorite),
                taken: date.format("%Y-%m-%dT%H:%M").to_string(),
                bytes: info.size as u64,
                copied: false,
            });
            if items.len() % 40 == 0 {
                report(items.len(), "files")
            }
        }
    }
    items.sort_by(|a, b| b.taken.cmp(&a.taken).then_with(|| a.name.cmp(&b.name)));
    Ok(Index {
        items,
        metadata,
        missed,
    })
}

pub async fn thumbnail(afc: &mut AfcClient, item: &Item) -> Result<Vec<u8>> {
    for suffix in ["5005.JPG", "5003.JPG", "5001.JPG"] {
        let path = format!("/PhotoData/Thumbnails/V2{}/{suffix}", item.path);
        let Ok(info) = afc.get_file_info(&*path).await else {
            continue;
        };
        if info.size > 3 * 1024 * 1024 {
            continue;
        }
        let mut data = Vec::with_capacity(info.size);
        download(afc, &path, info.size as u64, |b| {
            data.extend_from_slice(b);
            Ok(())
        })
        .await?;
        if data.starts_with(&[255, 216]) {
            return Ok(data);
        }
    }
    bail!("Preview unavailable")
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_camera_files() {
        for value in ["..", "..\\escape", "x:y", "a/b", "a?.jpg", "x."] {
            assert!(!safe_component(value))
        }
        assert!(safe_component("IMG_0356.HEIC"));
        assert_eq!(media_kind("aae"), None);
    }
    #[test]
    fn metadata_visibility() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("catalog");
        let db = Database::open(&path).unwrap();
        db.execute_batch("CREATE TABLE ZASSET(ZDIRECTORY,ZFILENAME,ZDATECREATED,ZFAVORITE,ZHIDDEN,ZTRASHEDSTATE,ZKINDSUBTYPE);
          INSERT INTO ZASSET VALUES('DCIM/100APPLE','A.JPG',0,1,0,0,0),('DCIM/100APPLE','B.JPG',0,0,1,0,0),('DCIM/100APPLE','C.JPG',0,0,0,1,0);").unwrap();
        let rows = read_catalog(&path).unwrap();
        assert!(rows["dcim/100apple/a.jpg"].favorite);
        assert!(rows["dcim/100apple/b.jpg"].excluded);
        assert!(rows["dcim/100apple/c.jpg"].excluded);
    }
}
