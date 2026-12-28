//! Looks for a new version. It is only installed when the user asks for it.
use tauri::{AppHandle, Emitter, Manager};
use tauri_plugin_updater::UpdaterExt;

/// Without internet, or without a release, this is tried again later.
pub fn look(app: &AppHandle) {
    let found = tauri::async_runtime::block_on(async { app.updater()?.check().await });
    match found {
        Ok(found) => {
            app.state::<crate::App>().state().update = found.map(|u| u.version);
            let _ = app.emit("updated", ());
        }
        Err(e) => eprintln!("no answer about a new version: {e}"),
    }
}

#[tauri::command]
pub async fn install_update(app: AppHandle) -> Result<(), String> {
    if crate::clean::portable().is_some() {
        // The installer would put it elsewhere.
        let page = "https://github.com/Smile4ever/DiskSpaceMonitor/releases/latest";
        return tauri_plugin_opener::open_url(page, None::<&str>).map_err(|e| e.to_string());
    }
    let updater = app.updater().map_err(|e| e.to_string())?;
    let found = updater.check().await.map_err(|e| format!("The new version cannot be downloaded: {e}"))?;
    let update = found.ok_or("This is the newest version.")?;
    update.download_and_install(|_, _| {}, || {}).await.map_err(|e| format!("The new version was not installed: {e}"))?;
    app.restart()
}
