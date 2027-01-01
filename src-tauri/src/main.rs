#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]
mod convert;
mod library;
mod phone;
mod session;

use serde_json::Value;
use session::{Desktop, Request};
use std::path::PathBuf;
use std::sync::atomic::Ordering;
use tauri::{Manager, State};

type Reply = Result<Value, String>;

#[tauri::command]
fn screen(state: State<Desktop>) -> Value {
    state.view.lock().unwrap().clone()
}
#[tauri::command]
async fn gallery(state: State<'_, Desktop>) -> Reply {
    state.request(Request::Gallery).await
}
#[tauri::command]
async fn preview(ticket: u64, id: String, state: State<'_, Desktop>) -> Reply {
    state.request(Request::Preview(ticket, id)).await
}
#[tauri::command]
async fn rescan(state: State<'_, Desktop>) -> Reply {
    state.request(Request::Scan).await
}
#[tauri::command]
async fn choose_destination(state: State<'_, Desktop>) -> Reply {
    if let Some(dir) = rfd::AsyncFileDialog::new().pick_folder().await {
        return state.request(Request::Folder(dir.path().into())).await;
    }
    Ok(Value::Null)
}
#[tauri::command]
async fn use_suggested_destination(state: State<'_, Desktop>) -> Reply {
    let path = state.view.lock().unwrap()["suggested"]
        .as_str()
        .map(PathBuf::from)
        .ok_or("Missing destination")?;
    state.request(Request::Folder(path)).await
}
#[tauri::command]
fn reveal_destination(state: State<Desktop>) -> Result<(), String> {
    let path = state.view.lock().unwrap()["folder"]["path"]
        .as_str()
        .map(PathBuf::from)
        .ok_or("Missing destination")?;
    if !path.is_dir() {
        return Err("Folder unavailable".into());
    }
    std::process::Command::new("explorer.exe")
        .arg(path)
        .spawn()
        .map_err(|e| e.to_string())?;
    Ok(())
}
#[tauri::command]
async fn set_layout(layout: String, state: State<'_, Desktop>) -> Reply {
    state.request(Request::Layout(layout)).await
}
#[tauri::command]
async fn start_import(selection: library::Selection, state: State<'_, Desktop>) -> Reply {
    state.request(Request::Import(selection)).await
}
#[tauri::command]
fn cancel_import(state: State<Desktop>) {
    state.stop.store(true, Ordering::Relaxed);
}
#[tauri::command]
fn install_language() -> &'static str {
    let user = winreg::RegKey::predef(winreg::enums::HKEY_CURRENT_USER);
    let lang = user
        .open_subkey(r"Software\Lamma")
        .and_then(|k| k.get_value::<String, _>("Language"));
    if lang.as_deref().ok() == Some("1033") {
        "en"
    } else {
        "ar"
    }
}
#[tauri::command]
async fn lamma_update() -> Result<Option<String>, String> {
    let client = reqwest::Client::builder()
        .user_agent("Lamma")
        .timeout(std::time::Duration::from_secs(10))
        .build()
        .map_err(|e| e.to_string())?;
    let response = client
        .get("https://api.github.com/repos/basam999/Lamma/releases/latest")
        .send()
        .await
        .map_err(|e| e.to_string())?;
    if response.status() == 404 {
        return Err("unpublished".into());
    }
    let body: Value = response
        .error_for_status()
        .map_err(|e| e.to_string())?
        .json()
        .await
        .map_err(|e| e.to_string())?;
    let tag = body["tag_name"].as_str().ok_or("Missing release tag")?;
    let version = semver::Version::parse(tag.trim_start_matches('v')).map_err(|e| e.to_string())?;
    Ok(
        (version > semver::Version::parse(env!("CARGO_PKG_VERSION")).unwrap())
            .then(|| tag.to_string()),
    )
}

fn main() {
    tauri::Builder::default()
        .setup(|app| {
            let dest = app.path().picture_dir()?.join("Lamma");
            let config = app.path().app_config_dir()?.join("preferences.json");
            let desktop = session::launch(app.handle().clone(), dest, config);
            app.manage(desktop);
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            screen,
            preview,
            gallery,
            rescan,
            choose_destination,
            use_suggested_destination,
            reveal_destination,
            set_layout,
            start_import,
            cancel_import,
            install_language,
            lamma_update
        ])
        .run(tauri::generate_context!())
        .expect("Unable to open Lamma");
}
