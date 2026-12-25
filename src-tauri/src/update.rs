//! Signed updates from GitHub Releases. Address and public key are in
//! tauri.conf.json; see docs/UPDATES.md.
use crate::{changed, window, App, Res};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;
use tauri::{AppHandle, Manager, PhysicalPosition};
use tauri_plugin_updater::{Error, Update, UpdaterExt};

/// Passed on by the installer to the app it starts afterwards.
pub const SHOW: &str = "--show";
const FIRST: Duration = Duration::from_secs(5);
const RETRY: Duration = Duration::from_secs(5 * 60);
const EVERY: Duration = Duration::from_secs(6 * 60 * 60);

async fn find(app: &AppHandle) -> Res<Option<Update>> {
    let fail = |e: Error| {
        tracing::info!("update check: {e}");
        match e {
            Error::ReleaseNotFound => "No published version was found on GitHub.".to_string(),
            e => format!("Could not check for updates: {e}"),
        }
    };
    let updater = app.updater_builder().installer_arg(SHOW).build().map_err(fail)?;
    let found = tokio::time::timeout(Duration::from_secs(30), updater.check()).await.map_err(|_| "GitHub did not answer.")?.map_err(fail)?;
    *app.state::<App>().update.lock() = found.as_ref().map(|u| u.version.clone());
    changed(app);
    Ok(found)
}

/// Checks shortly after start and then every few hours. Announces each version
/// once per start; being offline is not worth a message.
pub fn watch(app: AppHandle) {
    tauri::async_runtime::spawn(async move {
        let mut announced = None;
        let mut wait = FIRST;
        loop {
            tokio::time::sleep(wait).await;
            wait = match find(&app).await {
                Ok(found) => {
                    let version = found.map(|u| u.version);
                    if version.is_some() && version != announced {
                        announced = version;
                        notice(&app);
                    }
                    EVERY
                }
                Err(_) => RETRY,
            };
        }
    });
}

/// The main window shows the update itself. In the tray, a small window does.
fn notice(app: &AppHandle) {
    let seen = app.get_webview_window("main").is_some_and(|w| w.is_visible().unwrap_or(false));
    if seen || app.get_webview_window("update").is_some() {
        return;
    }
    let app = app.clone();
    // Building a window from an async task can deadlock on Windows.
    std::thread::spawn(move || {
        let (w, h) = (400.0, 220.0);
        let b = window(&app, "update", "MLV Share update").inner_size(w, h).resizable(false).always_on_top(true).focused(false).visible(false);
        let Ok(win) = b.build() else { return };
        if let Ok(Some(m)) = win.primary_monitor() {
            let (a, s) = (m.work_area(), m.scale_factor());
            let x = a.position.x + a.size.width as i32 - ((w + 16.0) * s) as i32;
            let y = a.position.y + a.size.height as i32 - ((h + 16.0) * s) as i32;
            let _ = win.set_position(PhysicalPosition::new(x, y));
        }
        let _ = win.show();
    });
}

#[tauri::command]
pub async fn check_update(app: AppHandle) -> Res<Option<String>> {
    Ok(find(&app).await?.map(|u| u.version))
}

/// Starts the installer, which closes and restarts the app. Returns only if
/// that did not happen.
#[tauri::command]
pub async fn install_update(app: AppHandle) -> Res<()> {
    static BUSY: AtomicBool = AtomicBool::new(false);
    if BUSY.swap(true, Ordering::SeqCst) {
        return Err("The update is already being installed.".into());
    }
    let r = async {
        let u = find(&app).await?.ok_or("You already have the latest version.")?;
        u.download_and_install(|_, _| {}, || {}).await.map_err(|e| match e {
            // Access denied is what Windows reports when its question is refused.
            Error::Io(e) if e.raw_os_error() == Some(5) => "Windows did not get administrator approval, so nothing was changed.".to_string(),
            Error::Minisign(_) => "The download is not signed by Studio MLV, so it was not installed.".to_string(),
            e => format!("Could not install the update: {e}"),
        })
    }
    .await;
    BUSY.store(false, Ordering::SeqCst);
    r
}
