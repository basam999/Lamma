use crate::{
    library::{self, Library, Selection},
    phone::{self, Item},
    transfer::{Batch, End, UsbSource},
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
    Resume,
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
                pending: None,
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
    // A paused batch owns this scan until the user resumes or leaves its results.
    pending: Option<Batch>,
}

impl Worker {
    fn notify(&self, fields: Value) {
        Self::publish(&self.app, &self.view, fields);
    }

    fn publish(app: &AppHandle, view: &Mutex<Value>, fields: Value) {
        let Value::Object(fields) = fields else {
            return;
        };
        let mut view = view.lock().unwrap();
        let mut changed = false;
        // Do not clone the full file report on every USB poll.
        for (key, value) in fields {
            if view.get(&key) != Some(&value) {
                view[key] = value;
                changed = true;
            }
        }
        if changed {
            let _ = app.emit("screen", &*view);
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
        self.pending = None;
        self.device = None;
        self.previews = None;
        self.items.clear();
        self.ticket += 1;
    }

    async fn poll(&mut self) {
        if self.pending.is_some() {
            self.poll_pending().await;
            return;
        }
        let device = match timeout(Duration::from_secs(4), phone::detect(None)).await {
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
                self.pending = None;
                if self.device.is_none() {
                    self.clear();
                    self.notify(json!({"transfer":null,"resume":null,"scan":null,"phone":null}));
                } else {
                    self.notify(json!({"transfer":null,"resume":null}));
                }
            }
            Request::Scan => {
                self.clear();
                self.notify(json!({"transfer":null,"resume":null,"scan":null}));
                self.poll().await;
            }
            Request::Folder(folder) => {
                ensure!(self.pending.is_none(), "Finish the current transfer first");
                ensure!(folder.is_absolute(), "Use an absolute path");
                std::fs::create_dir_all(&folder)?;
                let dev = self.device.as_ref().context("Reconnect your iPhone")?;
                library::refresh(&folder, &dev.udid, &mut self.items)?;
                self.prefs.folder = Some(folder);
                self.remember()?;
                self.folder_ui();
            }
            Request::Layout(layout) => {
                ensure!(self.pending.is_none(), "Finish the current transfer first");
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
            Request::Resume => {
                self.resume().await?;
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

    // Retain the original scan while the cable is out. USB device IDs can
    // change on reconnect, so only the phone's stable identity is authoritative.
    async fn poll_pending(&mut self) {
        let Some(batch) = &self.pending else { return };
        let found = timeout(Duration::from_secs(4), phone::detect(Some(&batch.phone))).await;
        let Ok(Ok(Some(device))) = found else {
            self.disconnected("missing");
            return;
        };
        if device.udid != batch.phone {
            self.disconnected("other");
            return;
        }
        if self
            .device
            .as_ref()
            .is_some_and(|d| d.udid == device.udid && d.device_id == device.device_id)
        {
            return;
        }
        let Ok(Ok(afc)) = timeout(Duration::from_secs(8), phone::connect(&device)).await else {
            self.disconnected("locked");
            return;
        };
        let name = timeout(Duration::from_secs(3), phone::name(&device))
            .await
            .ok()
            .flatten()
            .unwrap_or_else(|| "iPhone".into());
        self.device = Some(device);
        self.previews = Some(afc);
        self.notify(
            json!({"phone":{"state":"ready","name":name},"resume":"ready","serviceError":null}),
        );
    }

    fn disconnected(&mut self, status: &str) {
        self.previews = None;
        self.device = None;
        self.notify(json!({"phone":null,"resume":status}));
    }

    async fn start(&mut self, options: Selection) -> Result<()> {
        ensure!(self.pending.is_none(), "Finish the current transfer first");
        ensure!(options.ticket == self.ticket, "Scan again");
        let device = self.device.as_ref().context("Reconnect your iPhone")?;
        let root = self.prefs.folder.as_ref().context("Choose a destination")?;
        let batch = Batch::new(&device.udid, root, &self.prefs.layout, options, &self.items)?;
        self.execute(batch).await;
        Ok(())
    }

    async fn resume(&mut self) -> Result<()> {
        self.poll_pending().await;
        let Some(device) = &self.device else {
            return Ok(());
        };
        let root = self.prefs.folder.as_ref().context("Choose a destination")?;
        let Some(batch) = self.pending.take() else {
            return Ok(());
        };
        if !batch.matches(&device.udid, self.ticket, root) {
            self.pending = Some(batch);
            bail!("Transfer no longer matches the original selection");
        }
        self.execute(batch).await;
        Ok(())
    }

    async fn execute(&mut self, mut batch: Batch) {
        self.stop.store(false, Ordering::Relaxed);
        let end = self.copy_batch(&mut batch).await;
        let result = batch.summary(end, &self.items);
        self.folder_ui();
        if end == End::Unplugged {
            self.device = None;
            self.previews = None;
        }
        let resume = match end {
            End::Done => None,
            End::Unplugged => Some("missing"),
            _ => Some("ready"),
        };
        if end != End::Done {
            self.pending = Some(batch);
        }
        let mut update = json!({"transfer":result,"resume":resume});
        if end == End::Unplugged {
            update["phone"] = Value::Null;
        }
        self.notify(update);
    }

    async fn copy_batch(&mut self, batch: &mut Batch) -> End {
        let Some(device) = &self.device else {
            return End::Unplugged;
        };
        let Ok(library) = Library::open(&batch.root) else {
            return End::Destination;
        };
        if library::refresh(&batch.root, &batch.phone, &mut self.items).is_err() {
            return End::Destination;
        }
        let Some(mut usb) = UsbSource::open(device).await else {
            return End::Unplugged;
        };
        let (app, view) = (&self.app, &self.view);
        batch
            .run(
                &mut usb,
                &library,
                &mut self.items,
                &self.stop,
                |progress| {
                    Self::publish(app, view, json!({"transfer":progress,"resume":null}));
                },
            )
            .await
    }
}
