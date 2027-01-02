use serde::Serialize;
use std::time::{Duration, Instant};
use tauri::{AppHandle, Emitter, Runtime, State};
use tauri_plugin_updater::{Error, Update, Updater, UpdaterExt};
use tokio::sync::{Mutex, MutexGuard};

#[derive(Default)]
pub struct Operations {
    // Held from the moment an import is requested through the last disk write.
    transfer_or_install: Mutex<()>,
    pending: Mutex<Option<Update>>,
}

impl Operations {
    pub fn reserve(&self) -> Result<MutexGuard<'_, ()>, &'static str> {
        self.transfer_or_install.try_lock().map_err(|_| "busy")
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Offer {
    version: String,
    notes: Option<String>,
    notes_ar: Option<String>,
    bytes: Option<u64>,
}

fn updater<R: Runtime>(app: &AppHandle<R>) -> Result<Updater, Error> {
    app.updater_builder()
        .timeout(Duration::from_secs(15))
        .configure_client(|client| client.https_only(true))
        .version_comparator(|current, release| {
            release.version.pre.is_empty() && release.version.cmp_precedence(&current).is_gt()
        })
        .build()
}

fn offer(update: &Update) -> Result<Offer, &'static str> {
    let expected = format!(
        "https://github.com/basam999/Lamma/releases/download/v{}/Lamma-Setup.exe",
        update.version
    );
    if update.download_url.as_str() != expected || update.signature.trim().is_empty() {
        return Err("invalid");
    }
    Ok(Offer {
        version: update.version.clone(),
        notes: update.body.clone(),
        notes_ar: update.raw_json["notes_ar"].as_str().map(str::to_owned),
        bytes: update.raw_json["size"].as_u64(),
    })
}

#[tauri::command]
pub async fn lamma_update(
    app: AppHandle,
    operations: State<'_, Operations>,
) -> Result<Option<Offer>, &'static str> {
    let mut slot = operations.pending.try_lock().map_err(|_| "busy")?;
    *slot = None;
    let service = updater(&app).map_err(|_| "invalid")?;
    let Some(update) = service.check().await.map_err(|err| match err {
        Error::ReleaseNotFound => "unavailable",
        Error::Serialization(_) | Error::TargetNotFound(_) | Error::TargetsNotFound(_) => "invalid",
        _ => "network",
    })?
    else {
        return Ok(None);
    };
    let details = offer(&update)?;
    *slot = Some(update);
    Ok(Some(details))
}

#[derive(Clone, Serialize)]
struct Progress {
    received: u64,
    total: Option<u64>,
    stage: &'static str,
}

fn signature_error(err: Error) -> &'static str {
    match err {
        Error::Minisign(_)
        | Error::Base64(_)
        | Error::SignatureUtf8(_)
        | Error::SignedVersionMismatch { .. }
        | Error::MissingSignedVersion => "signature",
        _ => "download",
    }
}

#[tauri::command]
pub async fn install_update(
    app: AppHandle,
    version: String,
    operations: State<'_, Operations>,
) -> Result<(), &'static str> {
    let _operation = operations.reserve()?;
    let mut slot = operations.pending.try_lock().map_err(|_| "busy")?;
    // The renderer can only confirm the offer from this session. It cannot provide a URL or binary.
    let mut update = slot
        .take()
        .filter(|item| item.version == version)
        .ok_or("expired")?;
    update.timeout = Some(Duration::from_secs(300));
    let mut received = 0u64;
    let mut last_report = Instant::now();
    let data = update
        .download(
            |length, total| {
                received += length as u64;
                if last_report.elapsed() >= Duration::from_millis(100) || Some(received) == total {
                    let _ = app.emit(
                        "update-progress",
                        Progress {
                            received,
                            total,
                            stage: "download",
                        },
                    );
                    last_report = Instant::now();
                }
            },
            || {
                let _ = app.emit(
                    "update-progress",
                    Progress {
                        received: 0,
                        total: None,
                        stage: "verify",
                    },
                );
            },
        )
        .await
        .map_err(signature_error)?;
    let _ = app.emit(
        "update-progress",
        Progress {
            received,
            total: Some(received),
            stage: "install",
        },
    );
    // Tauri verifies the signature again before handing the installer to Windows.
    update.install(data).map_err(|_| "install")
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Value, json};
    use tauri::test::{mock_builder, mock_context, noop_assets};

    fn client(version: &str) -> Updater {
        let config: Value = serde_json::from_str(include_str!("../tauri.conf.json")).unwrap();
        let mut context = mock_context(noop_assets());
        context.package_info_mut().version = version.parse().unwrap();
        context
            .config_mut()
            .plugins
            .0
            .insert("updater".into(), config["plugins"]["updater"].clone());
        let app = mock_builder()
            .plugin(tauri_plugin_updater::Builder::new().build())
            .build(context)
            .unwrap();
        updater(app.handle()).unwrap()
    }

    fn release(version: &str) -> Value {
        json!({
            "version": version,
            "notes": "A test release",
            "notes_ar": "تحديث تجريبي",
            "platforms":{"windows-x86_64":{
                "url":format!("https://github.com/basam999/Lamma/releases/download/v{version}/Lamma-Setup.exe"),
                "signature":"test"
            }}
        })
    }

    #[test]
    fn only_newer_stable_builds_are_offered() {
        let client = client("1.2.3");
        for version in ["1.2.3", "1.2.2", "1.2.4-beta.1", "1.2.3+build.2"] {
            assert!(client.restore_update(release(version)).unwrap().is_none());
        }
        let update = client.restore_update(release("1.2.4")).unwrap().unwrap();
        let details = offer(&update).unwrap();
        assert_eq!(details.version, "1.2.4");
        assert_eq!(details.notes_ar.as_deref(), Some("تحديث تجريبي"));
    }

    #[test]
    fn rejects_other_projects_and_missing_signatures() {
        let client = client("1.0.0");
        let mut manifest = release("1.0.1");
        manifest["platforms"]["windows-x86_64"]["url"] =
            json!("https://github.com/other/example/releases/download/v1.0.1/Lamma-Setup.exe");
        let update = client.restore_update(manifest).unwrap().unwrap();
        assert!(offer(&update).is_err());
        let mut manifest = release("1.0.1");
        manifest["platforms"]["windows-x86_64"]["signature"] = json!("");
        assert!(offer(&client.restore_update(manifest).unwrap().unwrap()).is_err());
    }

    #[test]
    fn transfer_excludes_install_until_complete() {
        let operations = Operations::default();
        let import = operations.reserve().unwrap();
        assert!(operations.reserve().is_err());
        drop(import);
        assert!(operations.reserve().is_ok());
    }

    #[test]
    #[ignore = "Run by the release script on the actual signed Windows installer"]
    fn signed_package() {
        // Both cargo test and the release verifier run from the crate directory.
        let dir = std::path::Path::new("../release");
        let mut manifest: Value =
            serde_json::from_slice(&std::fs::read(dir.join("latest.json")).unwrap()).unwrap();
        let mut bytes = std::fs::read(dir.join("Lamma-Setup.exe")).unwrap();
        assert_eq!(manifest["version"], env!("CARGO_PKG_VERSION"));
        assert_eq!(manifest["size"], bytes.len() as u64);
        assert_eq!(
            manifest["platforms"]["windows-x86_64"]["signature"],
            std::fs::read_to_string(dir.join("Lamma-Setup.exe.sig"))
                .unwrap()
                .trim()
        );
        let old = client("0.1.0");
        let update = old.restore_update(manifest.clone()).unwrap().unwrap();
        offer(&update).unwrap();
        update.verify(&bytes).unwrap();
        bytes[0] ^= 1;
        assert!(update.verify(&bytes).is_err());
        bytes[0] ^= 1;
        manifest["version"] = json!("999.0.0");
        assert!(matches!(
            old.restore_update(manifest)
                .unwrap()
                .unwrap()
                .verify(&bytes),
            Err(Error::SignedVersionMismatch { .. })
        ));
    }
}
