use crate::{
    convert::Format,
    library::{FileIssue, Library, Selection},
    phone::{self, Item},
};
use anyhow::{Result, ensure};
use idevice::{afc::AfcClient, usbmuxd::UsbmuxdDevice};
use serde::Serialize;
use serde_json::{Value, json};
use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};
use tokio::time::timeout;

#[derive(Clone, Copy, PartialEq, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum End {
    Done,
    Failed,
    Stopped,
    Unplugged,
    Full,
    Destination,
}

pub enum ReadError {
    Disconnected,
    Changed,
    Unreadable,
}

pub trait Source {
    async fn read(
        &mut self,
        item: &Item,
        sink: impl FnMut(&[u8]) -> Result<()>,
    ) -> Result<(), ReadError>;
}

pub struct UsbSource<'a> {
    device: &'a UsbmuxdDevice,
    client: AfcClient,
}

impl<'a> UsbSource<'a> {
    pub async fn open(device: &'a UsbmuxdDevice) -> Option<Self> {
        let client = timeout(Duration::from_secs(8), phone::connect(device))
            .await
            .ok()?
            .ok()?;
        Some(Self { device, client })
    }

    // A read error can be a missing file or a lost cable. Never continue on a
    // broken AFC stream, even if a quick reconnect already made the phone visible.
    async fn probe(&mut self) -> ReadError {
        if let Ok(Ok(Some(current))) = timeout(
            Duration::from_secs(4),
            phone::detect(Some(&self.device.udid)),
        )
        .await
            && current.udid == self.device.udid
            && current.device_id == self.device.device_id
            && let Some(fresh) = Self::open(self.device).await
        {
            self.client = fresh.client;
            ReadError::Unreadable
        } else {
            ReadError::Disconnected
        }
    }
}

impl Source for UsbSource<'_> {
    async fn read(
        &mut self,
        item: &Item,
        mut sink: impl FnMut(&[u8]) -> Result<()>,
    ) -> Result<(), ReadError> {
        let Ok(Ok(info)) = timeout(
            Duration::from_secs(10),
            self.client.get_file_info(&*item.path),
        )
        .await
        else {
            return Err(self.probe().await);
        };
        if info.st_ifmt != "S_IFREG"
            || info.size as u64 != item.bytes
            || info.modified.and_utc().timestamp_nanos_opt() != Some(item.modified)
        {
            return Err(ReadError::Changed);
        }
        let mut local_error = false;
        let download = phone::download(&mut self.client, &item.path, item.bytes, |block| {
            let result = sink(block);
            local_error = result.is_err();
            result
        })
        .await;
        if local_error {
            // A cancellation or a failed disk write does not need a USB probe.
            return Err(ReadError::Unreadable);
        }
        if download.is_err() {
            return Err(self.probe().await);
        }
        Ok(())
    }
}

// Indices refer to a single retained scan. Never apply them to a new scan,
// even if its item IDs happen to be identical.
pub struct Batch {
    pub phone: String,
    pub root: PathBuf,
    layout: String,
    options: Selection,
    queue: VecDeque<usize>,
    failures: Vec<(usize, &'static str)>,
    total: usize,
    total_bytes: u64,
    completed: u64,
    elapsed: Duration,
    copied: Vec<String>,
    skipped: Vec<String>,
    videos: usize,
    converted: usize,
}

impl Batch {
    pub fn new(
        phone: &str,
        root: &Path,
        layout: &str,
        mut options: Selection,
        items: &[Item],
    ) -> Result<Self> {
        let total = options.ids.len();
        ensure!(!phone.is_empty(), "Missing iPhone identity");
        let wanted = std::mem::take(&mut options.ids);
        let queue: VecDeque<_> = items
            .iter()
            .enumerate()
            .filter_map(|(i, item)| (wanted.contains(&item.id) && !item.copied).then_some(i))
            .collect();
        ensure!(
            total > 0 && queue.len() == total,
            "Selection changed. Scan again."
        );
        Ok(Self {
            total_bytes: queue.iter().map(|&i| items[i].bytes).sum(),
            phone: phone.into(),
            root: root.into(),
            layout: layout.into(),
            options,
            queue,
            total,
            failures: vec![],
            completed: 0,
            elapsed: Duration::ZERO,
            copied: vec![],
            skipped: vec![],
            videos: 0,
            converted: 0,
        })
    }

    pub fn matches(&self, phone: &str, ticket: u64, root: &Path) -> bool {
        self.phone == phone && self.options.ticket == ticket && self.root == root
    }

    // Finish untouched work first. Once there is no remaining queue, the retry
    // button schedules just the failed items, never the successful ones.
    fn prepare(&mut self, items: &[Item]) -> u64 {
        if self.queue.is_empty() {
            self.queue.extend(self.failures.drain(..).map(|(i, _)| i));
        }
        let mut bytes = 0;
        self.queue.retain(|&i| {
            let item = &items[i];
            if item.copied {
                self.skipped.push(item.id.clone());
                self.total_bytes -= item.bytes;
                false
            } else {
                bytes += item.bytes;
                true
            }
        });
        bytes
    }

    pub async fn run(
        &mut self,
        source: &mut impl Source,
        library: &Library,
        items: &mut [Item],
        stop: &AtomicBool,
        mut notify: impl FnMut(Value),
    ) -> End {
        let remaining = self.prepare(items);
        if fs4::available_space(&self.root).unwrap_or(u64::MAX) < remaining {
            return End::Full;
        }
        let mut attempt = Attempt {
            started: Instant::now(),
            received: 0,
            remaining,
        };
        let outcome = loop {
            let Some(&index) = self.queue.front() else {
                break if self.failures.is_empty() {
                    End::Done
                } else {
                    End::Failed
                };
            };
            let item = &mut items[index];
            if stop.load(Ordering::Relaxed) {
                break End::Stopped;
            }
            let format = Format::from_name(&item.name, self.options.jpg, self.options.mp4);
            let Ok(mut stage) = library.stage(item, &self.layout) else {
                break End::Destination;
            };
            let mut last_update = Instant::now();
            let mut written = 0;
            let mut write_error = false;
            notify(self.progress(item, &attempt, 0, false));
            let read = source
                .read(item, |block| {
                    ensure!(!stop.load(Ordering::Relaxed), "Cancelled");
                    if let Err(e) = stage.append(block) {
                        write_error = true;
                        return Err(e);
                    }
                    written += block.len() as u64;
                    attempt.received += block.len() as u64;
                    if last_update.elapsed() >= Duration::from_millis(180) {
                        notify(self.progress(item, &attempt, written, false));
                        last_update = Instant::now();
                    }
                    Ok(())
                })
                .await;
            if stop.load(Ordering::Relaxed) {
                break End::Stopped;
            }
            if write_error {
                break End::Destination;
            }
            let failure = match read {
                Err(ReadError::Disconnected) => break End::Unplugged,
                Err(ReadError::Changed) => Some("changed"),
                Err(ReadError::Unreadable) => Some("read"),
                Ok(()) => {
                    notify(self.progress(item, &attempt, written, format.is_some()));
                    match stage.finish(item.bytes, &self.options, stop, |target| {
                        library.record(&self.phone, item, target)
                    }) {
                        Ok(_) => None,
                        Err(_) if stop.load(Ordering::Relaxed) => break End::Stopped,
                        Err(err) => match err.downcast_ref::<FileIssue>() {
                            Some(FileIssue::Integrity) => Some("integrity"),
                            Some(FileIssue::Conversion(Format::Photo)) => Some("photo"),
                            Some(FileIssue::Conversion(Format::Movie)) => Some("video"),
                            None => break End::Destination,
                        },
                    }
                }
            };
            self.queue.pop_front();
            if let Some(reason) = failure {
                self.failures.push((index, reason));
                attempt.remaining -= item.bytes.saturating_sub(written);
            } else {
                // Commit the checkpoint only after both verification and indexing.
                item.copied = true;
                self.completed += item.bytes;
                self.copied.push(item.id.clone());
                self.videos += usize::from(matches!(
                    item.kind,
                    "videos" | "screenRecordings" | "liveVideos"
                ));
                self.converted += usize::from(format.is_some());
            }
        };
        self.elapsed += attempt.started.elapsed();
        outcome
    }

    fn progress(&self, item: &Item, attempt: &Attempt, written: u64, converting: bool) -> Value {
        let eta = (attempt.received > 0 && !converting).then(|| {
            let rate = attempt.received as f64 / attempt.started.elapsed().as_secs_f64();
            (attempt.remaining.saturating_sub(attempt.received) as f64 / rate).ceil() as u64
        });
        json!({"active":true,"bytes":self.completed+written,"totalBytes":self.total_bytes,
            "eta":eta,"name":item.name,"converting":converting,"imported":self.copied.len(),
            "total":self.total,"failed":self.failures.len(),"skipped":self.skipped.len()})
    }

    pub fn summary(&self, end: End, items: &[Item]) -> Value {
        let failures: Vec<_> = self
            .failures
            .iter()
            .map(|&(i, code)| json!({"name":items[i].name, "code":code}))
            .collect();
        let imported = self.copied.len();
        debug_assert_eq!(
            self.total,
            imported + failures.len() + self.queue.len() + self.skipped.len()
        );
        json!({"active":false,"end":end,"ticket":self.options.ticket,
            "copiedIds":self.copied.iter().chain(&self.skipped).collect::<Vec<_>>(),
            "imported":imported,"bytes":self.completed,"totalBytes":self.total_bytes,
            "photos":imported-self.videos,"videos":self.videos,"converted":self.converted,
            "verified":imported,"total":self.total,"failed":failures.len(),"failures":failures,
            "remaining":self.queue.len(),"skipped":self.skipped.len(),"elapsedMs":self.elapsed.as_millis()})
    }
}

struct Attempt {
    started: Instant,
    received: u64,
    remaining: u64,
}

#[cfg(test)]
mod tests;
