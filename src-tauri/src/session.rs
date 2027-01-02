use crate::{
    convert::Format,
    library::{self, Library, Selection},
    phone::{self, Item},
};
use anyhow::{Context, Result, bail, ensure};
use base64::{Engine, engine::general_purpose::STANDARD};
use idevice::{afc::AfcClient, usbmuxd::UsbmuxdDevice};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::path::PathBuf;
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, Ordering},
};
use std::time::{Duration, Instant};
use tauri::{AppHandle, Emitter};
use tokio::sync::{mpsc, oneshot};
use tokio::time::timeout;

pub enum Request {
    Scan,
    ReturnToGallery,
    Gallery,
    Folder(PathBuf),
    Layout(String),
    Import(Selection),
    Preview(u64, String),
}

type Response = std::result::Result<Value, String>;
pub struct Message {
    action: Request,
    reply: oneshot::Sender<Response>,
}

pub struct Desktop {
    pub view: Arc<Mutex<Value>>,
    pub stop: Arc<AtomicBool>,
    sender: mpsc::Sender<Message>,
}

impl Desktop {
    pub async fn request(&self, action: Request) -> Response {
        let (reply, receiver) = oneshot::channel();
        self.sender
            .send(Message { action, reply })
            .await
            .map_err(|e| e.to_string())?;
        receiver.await.map_err(|e| e.to_string())?
    }
}

#[derive(Default, Serialize, Deserialize)]
struct Preferences {
    folder: Option<PathBuf>,
    layout: String,
}

pub fn launch(app: AppHandle, suggested: PathBuf, config: PathBuf) -> Desktop {
    let (sender, mut requests) = mpsc::channel::<Message>(80);
    let view = Arc::new(Mutex::new(
        json!({"phone":null,"scan":null,"transfer":null,"suggested":suggested,"folder":null}),
    ));
    let stop = Arc::new(AtomicBool::new(false));
    let state = Desktop {
        view: view.clone(),
        stop: stop.clone(),
        sender,
    };
    std::thread::Builder::new()
        .name("Lamma USB".into())
        .stack_size(12 * 1024 * 1024)
        .spawn(move || {
            let mut prefs = std::fs::read(&config)
                .ok()
                .and_then(|b| serde_json::from_slice::<Preferences>(&b).ok())
                .unwrap_or_default();
            if !matches!(prefs.layout.as_str(), "plain" | "dates" | "months") {
                prefs.layout = "plain".into()
            }
            prefs.folder = prefs.folder.filter(|p| p.is_dir());
            let mut worker = Worker {
                app,
                config,
                view,
                stop,
                prefs,
                device: None,
                items: vec![],
                previews: None,
                ticket: 0,
            };
            let runtime = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .unwrap();
            runtime.block_on(async move {
                worker.folder_ui();
                let mut next = Instant::now();
                loop {
                    if Instant::now() >= next {
                        worker.poll().await;
                        next = Instant::now() + Duration::from_secs(2);
                    }
                    match timeout(
                        next.saturating_duration_since(Instant::now()),
                        requests.recv(),
                    )
                    .await
                    {
                        Ok(Some(Message { action, reply })) => {
                            if reply.is_closed() {
                                continue;
                            }
                            let result = worker
                                .handle(action)
                                .await
                                .map_err(|err| format!("{err:#}"));
                            let _ = reply.send(result);
                        }
                        Ok(None) => break,
                        Err(_) => continue,
                    }
                }
            });
        })
        .expect("USB thread");
    state
}

struct Worker {
    app: AppHandle,
    config: PathBuf,
    view: Arc<Mutex<Value>>,
    stop: Arc<AtomicBool>,
    prefs: Preferences,
    device: Option<UsbmuxdDevice>,
    items: Vec<Item>,
    previews: Option<AfcClient>,
    ticket: u64,
}

impl Worker {
    fn notify(&self, fields: Value) {
        let mut view = self.view.lock().unwrap();
        let previous = view.clone();
        for (k, v) in fields.as_object().unwrap() {
            view[k] = v.clone()
        }
        if previous != *view {
            let _ = self.app.emit("screen", &*view);
        }
    }

    fn folder_ui(&self) {
        let folder=self.prefs.folder.as_ref().map(|path|json!({
            "path":path,"free":fs4::available_space(path).unwrap_or(u64::MAX),"layout":self.prefs.layout
        }));
        self.notify(json!({"folder":folder}));
    }

    fn remember(&self) -> Result<()> {
        std::fs::create_dir_all(self.config.parent().unwrap())?;
        std::fs::write(&self.config, serde_json::to_vec(&self.prefs)?)?;
        Ok(())
    }

    fn clear(&mut self) {
        self.device = None;
        self.previews = None;
        self.items.clear();
        self.ticket += 1;
    }

    async fn poll(&mut self) {
        let device = match timeout(Duration::from_secs(4), phone::detect()).await {
            Ok(Ok(Some(d))) => d,
            outcome => {
                self.clear();
                let error = match outcome {
                    Ok(Ok(None)) => None,
                    Ok(Err(err)) => Some(err.to_string()),
                    _ => Some("USB service timeout".into()),
                };
                self.notify(json!({"phone":null,"scan":null,"serviceError":error}));
                return;
            }
        };
        if self
            .device
            .as_ref()
            .is_some_and(|d| d.udid == device.udid && d.device_id == device.device_id)
        {
            return;
        }
        self.clear();
        let Ok(Ok(mut afc)) = timeout(Duration::from_secs(8), phone::connect(&device)).await else {
            self.notify(json!({"phone":{"state":"waiting","need":{"need":"trust"}},"scan":null,"serviceError":null}));
            return;
        };
        let name = timeout(Duration::from_secs(3), phone::name(&device))
            .await
            .ok()
            .flatten()
            .unwrap_or("iPhone".into());
        self.notify(json!({"phone":{"state":"ready","name":name},"serviceError":null,"scan":null}));
        let result = phone::scan(&mut afc, |seen, phase| {
            self.notify(json!({"scan":{"seen":seen,"ready":false,"phase":phase}}));
        })
        .await;
        self.device = Some(device.clone());
        match result {
            Ok(mut index) => {
                if let Some(path) = &self.prefs.folder
                    && library::refresh(path, &device.udid, &mut index.items).is_err()
                {
                    self.prefs.folder = None;
                    self.folder_ui();
                }
                self.items = index.items;
                self.previews = Some(afc);
                self.notify(
                    json!({"scan":{"ready":true,"ticket":self.ticket,"seen":self.items.len(),
                    "metadata":index.metadata,"missed":index.missed}}),
                );
            }
            Err(err) => {
                self.notify(json!({"scan":{"ready":false,"failure":err.to_string()}}));
            }
        }
    }

    async fn handle(&mut self, action: Request) -> Result<Value> {
        match action {
            Request::Gallery => return Ok(json!({"ticket":self.ticket,"items":self.items})),
            Request::ReturnToGallery => {
                // Dismiss only the result. The USB watcher owns scan invalidation.
                self.notify(json!({"transfer":null}));
            }
            Request::Scan => {
                self.clear();
                self.notify(json!({"transfer":null,"scan":null}));
                self.poll().await;
            }
            Request::Folder(folder) => {
                ensure!(folder.is_absolute(), "Use an absolute path");
                std::fs::create_dir_all(&folder)?;
                let dev = self.device.as_ref().context("Reconnect your iPhone")?;
                library::refresh(&folder, &dev.udid, &mut self.items)?;
                self.prefs.folder = Some(folder);
                self.remember()?;
                self.folder_ui();
            }
            Request::Layout(layout) => {
                ensure!(
                    matches!(layout.as_str(), "dates" | "plain" | "months"),
                    "Invalid layout"
                );
                self.prefs.layout = layout;
                self.remember()?;
                self.folder_ui();
            }
            Request::Import(selection) => {
                self.start(selection).await?;
            }
            Request::Preview(ticket, id) => {
                ensure!(ticket == self.ticket, "Expired");
                let Some(item) = self.items.iter().find(|i| i.id == id) else {
                    bail!("Missing photo")
                };
                if self.previews.is_none() {
                    let dev = self.device.as_ref().context("Disconnected")?;
                    self.previews =
                        Some(timeout(Duration::from_secs(6), phone::connect(dev)).await??);
                }
                let afc = self.previews.as_mut().unwrap();
                return match timeout(Duration::from_secs(4), phone::thumbnail(afc, item)).await {
                    Ok(Ok(bytes)) => Ok(json!(STANDARD.encode(bytes))),
                    Ok(Err(_)) => Ok(Value::Null),
                    Err(_) => {
                        self.previews = None;
                        Ok(Value::Null)
                    }
                };
            }
        }
        Ok(Value::Null)
    }

    async fn start(&mut self, options: Selection) -> Result<()> {
        ensure!(options.ticket == self.ticket, "Scan again");
        let device = self.device.as_ref().context("Reconnect your iPhone")?;
        let root = self.prefs.folder.as_ref().context("Choose a destination")?;
        let library = Library::open(root)?;
        library::refresh(root, &device.udid, &mut self.items)?;
        let files: Vec<_> = self
            .items
            .iter()
            .enumerate()
            .filter_map(|(i, item)| (options.ids.contains(&item.id) && !item.copied).then_some(i))
            .collect();
        ensure!(
            !files.is_empty() && files.len() == options.ids.len(),
            "Selection changed. Scan again."
        );
        let total: u64 = files.iter().map(|&i| self.items[i].bytes).sum();
        ensure!(
            fs4::available_space(root).unwrap_or(u64::MAX) >= total,
            "Insufficient space"
        );
        let mut afc = timeout(Duration::from_secs(8), phone::connect(device)).await??;
        self.stop.store(false, Ordering::Relaxed);
        let mut progress = Progress::new(total);
        let mut end = "done";
        let mut reason = None;
        for index in files {
            let item = &self.items[index];
            if self.stop.load(Ordering::Relaxed) {
                end = "stopped";
                break;
            }
            progress.report(self, item, false);
            let result: Result<()> = async {
                let mut stage = library.stage(item, &self.prefs.layout)?;
                let info =
                    timeout(Duration::from_secs(10), afc.get_file_info(&*item.path)).await??;
                ensure!(
                    info.size as u64 == item.bytes
                        && info.modified.and_utc().timestamp_nanos_opt() == Some(item.modified),
                    "File changed, scan again"
                );
                phone::download(&mut afc, &item.path, item.bytes, |chunk| {
                    ensure!(!self.stop.load(Ordering::Relaxed), "Cancelled");
                    stage.append(chunk)?;
                    progress.received += chunk.len() as u64;
                    if progress.last_update.elapsed() >= Duration::from_millis(180) {
                        progress.report(self, item, false);
                    }
                    Ok(())
                })
                .await?;
                progress.report(
                    self,
                    item,
                    Format::from_name(&item.name, options.jpg, options.mp4).is_some(),
                );
                let output = stage.finish(item.bytes, &options, &self.stop)?;
                library.record(&device.udid, item, &output)?;
                Ok(())
            }
            .await;
            if let Err(err) = result {
                if self.stop.load(Ordering::Relaxed) {
                    end = "stopped";
                } else {
                    end = "failed";
                    reason = Some(format!("{} — {err:#}", item.name));
                }
                break;
            }
            progress.record(&mut self.items[index]);
        }
        self.folder_ui();
        self.notify(json!({"transfer":{"active":false,"end":end,"reason":reason,
            "ticket":self.ticket,"copiedIds":progress.copied_ids,
            "imported":progress.copied_ids.len(),"bytes":progress.completed,"totalBytes":total}}));
        Ok(())
    }
}

struct Progress {
    start: Instant,
    last_update: Instant,
    total: u64,
    received: u64,
    completed: u64,
    copied_ids: Vec<String>,
}
impl Progress {
    fn new(total: u64) -> Self {
        Self {
            start: Instant::now(),
            last_update: Instant::now(),
            total,
            received: 0,
            completed: 0,
            copied_ids: Vec::new(),
        }
    }
    fn record(&mut self, item: &mut Item) {
        // Only a verified file with a committed library record is a completed copy.
        item.copied = true;
        self.completed += item.bytes;
        self.copied_ids.push(item.id.clone());
    }
    fn report(&mut self, worker: &Worker, file: &Item, converting: bool) {
        self.last_update = Instant::now();
        let eta = (self.received > 0 && !converting).then(|| {
            let rate = self.received as f64 / self.start.elapsed().as_secs_f64();
            ((self.total - self.received) as f64 / rate).ceil() as u64
        });
        worker.notify(
            json!({"transfer":{"active":true,"bytes":self.received,"totalBytes":self.total,
            "eta":eta,"name":file.name,"converting":converting,"imported":self.copied_ids.len()}}),
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn partial_import_marks_only_committed_items_in_the_cached_gallery() {
        let mut original = Item {
            id: "6".into(),
            name: "A.HEIC".into(),
            kind: "photos",
            path: "/DCIM/A.HEIC".into(),
            modified: 0,
            bytes: 24,
            taken: "2026-03-10T09:30".into(),
            copied: false,
            favorite: true,
        };
        let mut unfinished = original.clone();
        unfinished.id = "3".into();
        let mut progress = Progress::new(48);
        progress.record(&mut original);
        assert!(original.copied);
        assert!(!unfinished.copied);
        assert_eq!(progress.completed, 24);
        assert_eq!(progress.copied_ids, ["6"]);
    }
}
