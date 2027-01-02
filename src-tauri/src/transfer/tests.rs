use super::*;
use crate::library;
use std::fs;

#[derive(Default)]
struct TestPhone {
    reads: Vec<String>,
    disconnect: Option<usize>,
    unreadable: Option<usize>,
    changed: Option<usize>,
    truncated: Option<usize>,
    content: Vec<u8>,
}

impl Source for TestPhone {
    async fn read(
        &mut self,
        item: &Item,
        mut sink: impl FnMut(&[u8]) -> Result<()>,
    ) -> Result<(), ReadError> {
        self.reads.push(item.id.clone());
        let index = item.id.parse().ok();
        if self.changed == index {
            return Err(ReadError::Changed);
        }
        if self.unreadable == index {
            return Err(ReadError::Unreadable);
        }
        let bytes = if self.content.is_empty() {
            b"test"
        } else {
            self.content.as_slice()
        };
        sink(&bytes[..2]).map_err(|_| ReadError::Unreadable)?;
        if self.disconnect == index {
            return Err(ReadError::Disconnected);
        }
        if self.truncated != index {
            sink(&bytes[2..]).map_err(|_| ReadError::Unreadable)?;
        }
        Ok(())
    }
}

fn files(names: &[&str]) -> Vec<Item> {
    names
        .iter()
        .enumerate()
        .map(|(i, name)| Item {
            id: i.to_string(),
            path: format!("/DCIM/{name}"),
            name: name.to_string(),
            bytes: 4,
            taken: "2026-03-10T09:30".into(),
            modified: 1000,
            copied: false,
            favorite: false,
            kind: if name.ends_with("MP4") || name.ends_with("MOV") {
                "videos"
            } else {
                "photos"
            },
        })
        .collect()
}

fn batch(dir: &Path, items: &[Item]) -> Batch {
    let selection = Selection {
        ids: items.iter().map(|item| item.id.clone()).collect(),
        ticket: 7,
        jpg: true,
        mp4: true,
        keep: true,
    };
    Batch::new("phone-a", dir, "plain", selection, items).unwrap()
}

fn attempt(
    batch: &mut Batch,
    device: &mut TestPhone,
    items: &mut [Item],
    stop: &AtomicBool,
) -> Result<Value> {
    let library = Library::open(&batch.root)?;
    library::refresh(&batch.root, &batch.phone, items)?;
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    let end = rt.block_on(batch.run(device, &library, items, stop, |message| {
        assert_eq!(message["active"], true);
        assert!(message["bytes"].as_u64().unwrap() <= message["totalBytes"].as_u64().unwrap());
    }));
    Ok(batch.summary(end, items))
}

#[test]
fn reconnect_continues_at_the_first_uncommitted_file() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let dest = dir.path();
    let mut items = files(&["A.JPG", "B.MP4", "C.JPG"]);
    items[2].kind = "screenshots";
    let mut job = batch(dest, &items);
    assert!(job.matches("phone-a", 7, dest));
    assert!(!job.matches("phone-b", 7, dest));
    assert!(!job.matches("phone-a", 8, dest));
    assert!(!job.matches("phone-a", 7, &dest.join("elsewhere")));
    let stop = AtomicBool::new(false);
    let mut device = TestPhone {
        disconnect: Some(1),
        ..Default::default()
    };
    let first = attempt(&mut job, &mut device, &mut items, &stop)?;
    assert_eq!(first["end"], "unplugged");
    assert_eq!(first["copiedIds"], json!(["0"]));
    assert!(items[0].copied && !items[1].copied && !items[2].copied);
    assert_eq!(first["remaining"], 2);
    assert_eq!(first["bytes"], 4);
    assert_eq!(first["failed"], 0);
    assert!(!dest.join("B.MP4").exists());
    // An interrupted staging file is gone and the folder lock has been released.
    assert_eq!(fs::read_dir(dest)?.count(), 3);
    device.disconnect = Some(2);
    let second = attempt(&mut job, &mut device, &mut items, &stop)?;
    assert_eq!(second["end"], "unplugged");
    assert_eq!(second["bytes"], 8);
    assert_eq!(second["remaining"], 1);
    device.disconnect = None;
    let summary = attempt(&mut job, &mut device, &mut items, &stop)?;
    assert_eq!(summary["end"], "done");
    assert_eq!(summary["total"], 3);
    assert_eq!(summary["imported"], 3);
    assert_eq!(summary["verified"], 3);
    assert_eq!(summary["photos"], 2);
    assert_eq!(summary["videos"], 1);
    assert_eq!(summary["converted"], 0);
    assert_eq!(summary["bytes"], 12);
    assert_eq!(summary["remaining"], 0);
    assert_eq!(summary["copiedIds"], json!(["0", "1", "2"]));
    assert_eq!(device.reads, ["0", "1", "1", "2", "2"]);
    assert_eq!(fs::read_dir(dest)?.count(), 5);
    assert_eq!(fs::read(dest.join("B.MP4"))?, b"test");
    Ok(())
}

#[test]
fn failures_survive_disconnect_and_retry_does_not_repeat_successes() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let mut items = files(&["A.JPG", "B.JPG", "C.MP4", "D.JPG", "E.JPG"]);
    let mut job = batch(dir.path(), &items);
    let stop = AtomicBool::new(false);
    let mut device = TestPhone {
        unreadable: Some(0),
        changed: Some(1),
        truncated: Some(2),
        disconnect: Some(4),
        ..Default::default()
    };
    let paused = attempt(&mut job, &mut device, &mut items, &stop)?;
    assert_eq!(paused["end"], "unplugged");
    assert_eq!(paused["failed"], 3);
    assert_eq!(paused["remaining"], 1);
    assert_eq!(paused["imported"], 1);
    assert_eq!(paused["failures"][0]["code"], "read");
    assert_eq!(paused["failures"][1]["code"], "changed");
    assert_eq!(paused["failures"][2]["code"], "integrity");
    let mut connected = TestPhone::default();
    let result = attempt(&mut job, &mut connected, &mut items, &stop)?;
    assert_eq!(connected.reads, ["4"]);
    assert_eq!(result["end"], "failed");
    assert_eq!(result["imported"], 2);
    assert_eq!(result["remaining"], 0);
    assert_eq!(result["verified"], 2);
    assert_eq!(result["failed"], 3);
    let result = attempt(&mut job, &mut connected, &mut items, &stop)?;
    assert_eq!(connected.reads, ["4", "0", "1", "2"]);
    assert_eq!(result["end"], "done");
    assert_eq!(result["failed"], 0);
    assert_eq!(result["verified"], 5);
    assert_eq!(result["bytes"], 20);
    assert_eq!(result["videos"], 1);
    assert_eq!(fs::read_dir(dir.path())?.count(), 7);
    Ok(())
}

#[test]
fn stop_and_existing_import_are_not_failures() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let mut items = files(&["A.JPG", "B.JPG"]);
    let mut job = batch(dir.path(), &items);
    let mut device = TestPhone::default();
    let stopped = attempt(&mut job, &mut device, &mut items, &AtomicBool::new(true))?;
    assert_eq!(stopped["end"], "stopped");
    assert_eq!(stopped["remaining"], 2);
    assert!(device.reads.is_empty());
    let saved = dir.path().join("A.JPG");
    fs::write(&saved, b"existing")?;
    Library::open(dir.path())?.record("phone-a", &items[0], &saved)?;
    let result = attempt(&mut job, &mut device, &mut items, &AtomicBool::new(false))?;
    assert_eq!(device.reads, ["1"]);
    assert_eq!(result["end"], "done");
    assert_eq!(result["skipped"], 1);
    assert_eq!(result["verified"], 1);
    assert_eq!(result["bytes"], 4);
    assert_eq!(fs::read(saved)?, b"existing");
    Ok(())
}

#[test]
fn conversion_failure_is_reported_without_marking_the_original_copied() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let mut items = files(&["A.HEIC", "B.JPG"]);
    let mut job = batch(dir.path(), &items);
    let result = attempt(
        &mut job,
        &mut TestPhone::default(),
        &mut items,
        &AtomicBool::new(false),
    )?;
    assert_eq!(
        result["failures"],
        json!([{"name":"A.HEIC","code":"photo"}])
    );
    assert_eq!(result["converted"], 0);
    assert_eq!(result["imported"], 1);
    assert_eq!(result["verified"], 1);
    assert!(!items[0].copied && items[1].copied);
    assert!(!dir.path().join("A.HEIC").exists());
    assert!(!dir.path().join("A.JPG").exists());
    Ok(())
}

#[test]
#[ignore = "Requires FFmpeg on PATH"]
fn converted_video_and_kept_original_count_as_one_source() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let mov = dir.path().join("test-video.mov");
    let status = std::process::Command::new("ffmpeg.exe")
        .args([
            "-nostdin",
            "-loglevel",
            "error",
            "-f",
            "lavfi",
            "-i",
            "color=c=green:s=64x64:d=0.1",
            "-c:v",
            "mpeg4",
        ])
        .arg(&mov)
        .status()?;
    assert!(status.success());
    let mut device = TestPhone {
        content: fs::read(mov)?,
        ..Default::default()
    };
    let mut items = files(&["A.MOV"]);
    items[0].bytes = device.content.len() as u64;
    let mut job = batch(dir.path(), &items);
    let result = attempt(&mut job, &mut device, &mut items, &AtomicBool::new(false))?;
    assert_eq!(result["end"], "done");
    assert_eq!(result["converted"], 1);
    assert_eq!(result["videos"], 1);
    assert_eq!(result["verified"], 1);
    assert_eq!(result["photos"], 0);
    assert!(dir.path().join("A.MP4").is_file());
    assert_eq!(fs::read(dir.path().join("A.MOV"))?, device.content);
    Ok(())
}
