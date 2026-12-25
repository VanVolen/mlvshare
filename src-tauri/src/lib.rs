//! The windows, tray and commands around mlvshare-core.
mod keys;
mod update;

use mlvshare_core::auth::Login;
use mlvshare_core::config::{parse_number, Config, Recent, Settings};
use mlvshare_core::discovery::{self, Found};
use mlvshare_core::host::{Approval, Host, HostEvent, SessionInfo};
use mlvshare_core::node::Node;
use mlvshare_core::proto::{ToHost, ToViewer};
use mlvshare_core::viewer::{self, Session};
use parking_lot::Mutex;
use serde::Serialize;
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::Arc;
use std::time::Duration;
use tauri::menu::{Menu, MenuItem};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri::{AppHandle, DragDropEvent, Emitter, Manager, PhysicalPosition, State, WebviewUrl, WebviewWindow, WebviewWindowBuilder, WindowEvent};
use tauri_plugin_autostart::ManagerExt;

const KEYRING: &str = "MLV Share";

struct View {
    session: Arc<Session>,
    address: String,
}

struct App {
    config: Arc<Mutex<Config>>,
    host: Arc<Host>,
    node: tokio::sync::Mutex<Option<Node>>,
    /// Why the network is down, if it is.
    trouble: Mutex<Option<String>>,
    views: Mutex<HashMap<String, View>>,
    next: AtomicU32,
    connecting: Mutex<Option<tokio::sync::oneshot::Sender<()>>>,
    /// The newer version on GitHub, if there is one.
    update: Mutex<Option<String>>,
}

type Res<T> = Result<T, String>;
fn text(e: impl std::fmt::Display) -> String {
    e.to_string()
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Snapshot {
    address: String,
    password: String,
    has_unattended: bool,
    settings: Settings,
    sessions: Vec<SessionInfo>,
    approval: Option<Approval>,
    recents: Vec<Recent>,
    online: bool,
    trouble: Option<String>,
    autostart: bool,
    elevated: bool,
    version: String,
    update: Option<String>,
}

fn changed(app: &AppHandle) {
    let _ = app.emit("changed", ());
}

#[tauri::command]
async fn snapshot(app: AppHandle, st: State<'_, App>) -> Res<Snapshot> {
    let online = match st.node.try_lock() {
        Ok(n) => n.as_ref().is_some_and(|n| n.net.online()),
        Err(_) => false,
    };
    let c = st.config.lock().clone();
    Ok(Snapshot {
        has_unattended: c.has_unattended(),
        address: c.address,
        password: st.host.password(),
        settings: c.settings,
        sessions: st.host.sessions(),
        approval: st.host.approval(),
        recents: c.recents,
        online,
        trouble: st.trouble.lock().clone(),
        autostart: app.autolaunch().is_enabled().unwrap_or(false),
        elevated: unsafe { windows::Win32::UI::Shell::IsUserAnAdmin() }.as_bool(),
        version: app.package_info().version.to_string(),
        update: st.update.lock().clone(),
    })
}

async fn restart_node(st: &App) {
    let mut n = st.node.lock().await;
    if let Some(old) = n.take() {
        old.stop().await;
    }
    match Node::start(&st.host).await {
        Ok(new) => {
            *n = Some(new);
            *st.trouble.lock() = None;
        }
        Err(e) => *st.trouble.lock() = Some(format!("{e:#}")),
    }
}

#[tauri::command]
async fn save_settings(app: AppHandle, st: State<'_, App>, settings: Settings) -> Res<()> {
    let network = {
        let mut c = st.config.lock();
        let mut s = settings;
        s.device_name = s.device_name.chars().filter(|c| !c.is_control()).take(48).collect();
        if s.device_name.trim().is_empty() {
            s.device_name = Settings::default().device_name;
        }
        let key = |s: &Settings| (s.hosting, s.internet, s.discoverable, s.open_router_port, s.relay_url.clone(), s.device_name.clone());
        let network = key(&c.settings) != key(&s);
        c.settings = s;
        c.save().map_err(text)?;
        network
    };
    if network {
        restart_node(&st).await;
    }
    changed(&app);
    Ok(())
}

#[tauri::command]
fn set_autostart(app: AppHandle, on: bool) -> Res<()> {
    let a = app.autolaunch();
    if on { a.enable() } else { a.disable() }.map_err(text)?;
    changed(&app);
    Ok(())
}

#[tauri::command]
async fn new_password(st: State<'_, App>) -> Res<()> {
    st.host.new_password().map_err(text)
}

#[tauri::command]
async fn set_unattended(app: AppHandle, st: State<'_, App>, password: Option<String>) -> Res<()> {
    if password.as_ref().is_some_and(|p| p.trim().chars().count() < 10) {
        return Err("Use at least 10 characters.".into());
    }
    st.config.lock().set_unattended(password.as_deref()).map_err(text)?;
    changed(&app);
    Ok(())
}

#[tauri::command]
async fn scan(st: State<'_, App>) -> Res<Vec<Found>> {
    let mine = st.config.lock().address.clone();
    let mut l = discovery::scan(Duration::from_millis(700), None).await.map_err(text)?;
    l.retain(|f| f.beacon.address != mine);
    l.sort_by_key(|f| f.beacon.name.to_lowercase());
    Ok(l)
}

fn normal(address: &str) -> String {
    parse_number(address).unwrap_or_else(|| address.trim().to_lowercase())
}

fn saved(address: &str) -> Option<String> {
    keyring::Entry::new(KEYRING, address).ok()?.get_password().ok()
}

#[tauri::command]
async fn has_saved_password(address: String) -> bool {
    saved(&normal(&address)).is_some()
}

#[tauri::command]
fn forget(app: AppHandle, st: State<'_, App>, address: String) -> Res<()> {
    if let Ok(e) = keyring::Entry::new(KEYRING, &address) {
        let _ = e.delete_credential();
    }
    let mut c = st.config.lock();
    c.recents.retain(|r| r.address != address);
    c.save().map_err(text)?;
    drop(c);
    changed(&app);
    Ok(())
}

/// `password`: None with `ask` false uses the saved one.
#[tauri::command]
async fn connect(app: AppHandle, st: State<'_, App>, address: String, password: Option<String>, ask: bool, remember: bool) -> Res<()> {
    let address = normal(&address);
    let login = match (&password, ask) {
        (_, true) => Login::Ask,
        (Some(p), _) => Login::Password(p.clone()),
        (None, _) => Login::Password(saved(&address).ok_or("There is no saved password for this PC.")?),
    };
    let (name, known) = {
        let c = st.config.lock();
        (c.settings.device_name.clone(), c.recents.iter().find(|r| r.address == address).map(|r| r.key.clone()))
    };
    let net = st.node.lock().await.as_ref().map(|n| n.net.clone()).ok_or("The network is not ready yet.")?;
    let (stop, stopped) = tokio::sync::oneshot::channel();
    *st.connecting.lock() = Some(stop);
    let a2 = app.clone();
    let session = tokio::select! {
        s = viewer::connect(&net, &address, &login, &name, known.as_deref(), move |code| { let _ = a2.emit("code", code); }) => s.map_err(|e| format!("{e:#}"))?,
        _ = stopped => return Err("cancelled".into()),
    };
    let ToViewer::Info { name: remote, .. } = &session.info else { return Err("unexpected reply".into()) };
    let remote: String = remote.chars().filter(|c| !c.is_control()).take(48).collect();
    if let (true, Some(p)) = (remember, &password) {
        if let Err(e) = keyring::Entry::new(KEYRING, &address).and_then(|k| k.set_password(p)) {
            tracing::warn!("password not saved: {e}");
        }
    }
    let _ = st.config.lock().remember(&address, &remote, &session.key);
    changed(&app);

    let label = format!("session-{}", st.next.fetch_add(1, Ordering::Relaxed));
    st.views.lock().insert(label.clone(), View { session: session.clone(), address });
    let made = window(&app, &label, &format!("{remote} - MLV Share")).inner_size(1280.0, 780.0).min_inner_size(640.0, 400.0).center().build();
    if let Err(e) = made {
        st.views.lock().remove(&label);
        session.close();
        return Err(text(e));
    }
    Ok(())
}

#[tauri::command]
fn cancel_connect(st: State<'_, App>) {
    if let Some(s) = st.connecting.lock().take() {
        let _ = s.send(());
    }
}

#[derive(Serialize)]
struct Bridge {
    url: String,
    address: String,
}

#[tauri::command]
async fn session_open(w: WebviewWindow, st: State<'_, App>) -> Res<Bridge> {
    let (s, address) = st.views.lock().get(w.label()).map(|v| (v.session.clone(), v.address.clone())).ok_or("This session has ended.")?;
    Ok(Bridge { url: s.bridge().await.map_err(text)?, address })
}

/// Whether the keyboard belongs to the other PC while this window is in
/// front: not in view-only mode, nor once the session has ended.
#[tauri::command]
fn session_grab(w: WebviewWindow, st: State<'_, App>, on: bool) {
    if let Some(v) = st.views.lock().get(w.label()) {
        if let Ok(h) = w.hwnd() {
            keys::set(h.0 as isize, &v.session, on && matches!(v.session.info, ToViewer::Info { control: true, .. }));
        }
    }
}

#[tauri::command]
fn kick(st: State<'_, App>, id: Option<u64>) {
    st.host.kick(id);
}

#[tauri::command]
fn answer(st: State<'_, App>, id: u64, accept: bool, control: bool) {
    st.host.answer(id, accept.then_some(control));
}

#[tauri::command]
fn open_received() -> Res<()> {
    let dir = mlvshare_core::files::inbox();
    std::fs::create_dir_all(&dir).map_err(text)?;
    std::process::Command::new("explorer.exe").arg(dir).spawn().map_err(text)?;
    Ok(())
}

/// Windows blocks remote input to programs running as administrator unless
/// MLV Share does too.
#[tauri::command]
fn restart_elevated(app: AppHandle) -> Res<()> {
    use windows::core::{w, HSTRING};
    let exe = std::env::current_exe().map_err(text)?;
    let r = unsafe {
        windows::Win32::UI::Shell::ShellExecuteW(None, w!("runas"), &HSTRING::from(exe.as_os_str()), w!("--restarted"), None, windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL)
    };
    if r.0 as usize <= 32 {
        return Err("Windows did not start it as administrator.".into());
    }
    app.exit(0);
    Ok(())
}

fn window<'a>(app: &'a AppHandle, label: &str, title: &str) -> WebviewWindowBuilder<'a, tauri::Wry, AppHandle> {
    WebviewWindowBuilder::new(app, label, WebviewUrl::App("index.html".into())).title(title).decorations(false).shadow(true)
}

fn show_main(app: &AppHandle) {
    // The main window shows the same notice itself.
    if let Some(w) = app.get_webview_window("update") {
        let _ = w.destroy();
    }
    if let Some(w) = app.get_webview_window("main") {
        let _ = w.unminimize();
        let _ = w.show();
        let _ = w.set_focus();
        return;
    }
    if let Err(e) = window(app, "main", "MLV Share").inner_size(1080.0, 720.0).min_inner_size(860.0, 580.0).center().build() {
        tracing::error!("main window: {e}");
    }
}

/// Small windows that must be seen even when the main one is closed: the
/// question whether to let someone in, and the note that someone is here.
fn side_windows(app: &AppHandle) {
    let app = app.clone();
    std::thread::spawn(move || {
        static ONE: Mutex<()> = Mutex::new(());
        let _g = ONE.lock();
        let st = app.state::<App>();
        let want = [("approve", st.host.approval().is_some(), 400.0, 290.0), ("hostbar", !st.host.sessions().is_empty(), 340.0, 52.0)];
        for (label, on, w, h) in want {
            match (on, app.get_webview_window(label)) {
                (true, None) => {
                    let title = if label == "approve" { "Connection request" } else { "Someone is connected" };
                    let b = window(&app, label, title).inner_size(w, h).resizable(false).always_on_top(true).skip_taskbar(label == "hostbar").focused(label == "approve");
                    let Ok(win) = b.build() else { continue };
                    if let Ok(Some(m)) = win.primary_monitor() {
                        let (a, s) = (m.work_area(), m.scale_factor());
                        // Top centre: the corner belongs to notifications.
                        let x = a.position.x + (a.size.width as i32 - (w * s) as i32) / 2;
                        let y = a.position.y;
                        if label == "hostbar" {
                            let _ = win.set_position(PhysicalPosition::new(x, y));
                        } else {
                            let _ = win.center();
                        }
                    }
                }
                (false, Some(win)) => {
                    let _ = win.destroy();
                }
                _ => {}
            }
        }
    });
}

fn on_window(w: &tauri::Window, e: &WindowEvent) {
    let st = w.state::<App>();
    match (w.label(), e) {
        // Keep running so this PC stays reachable; quit from the tray.
        ("main", WindowEvent::CloseRequested { api, .. }) => {
            api.prevent_close();
            let _ = w.hide();
        }
        ("approve", WindowEvent::CloseRequested { .. }) => {
            if let Some(a) = st.host.approval() {
                st.host.answer(a.id, None);
            }
        }
        ("hostbar", WindowEvent::CloseRequested { api, .. }) => api.prevent_close(),
        (l, e) if l.starts_with("session-") => {
            let hwnd = w.hwnd().map(|h| h.0 as isize).unwrap_or(0);
            if let WindowEvent::Destroyed = e {
                let gone = st.views.lock().remove(l);
                if let Some(v) = gone {
                    keys::set(hwnd, &v.session, false);
                    v.session.close();
                }
                return;
            }
            let views = st.views.lock();
            let Some(v) = views.get(l) else { return };
            match e {
                WindowEvent::Focused(false) => {
                    keys::blur(hwnd);
                    v.session.send(ToHost::ReleaseAll);
                }
                WindowEvent::DragDrop(DragDropEvent::Drop { paths, .. }) => {
                    if matches!(v.session.info, ToViewer::Info { files: true, .. }) {
                        v.session.send_files(paths.clone());
                    }
                }
                _ => {}
            }
        }
        _ => {}
    }
}

pub fn run() {
    if std::env::args().any(|a| a == "--restarted") {
        // Let the previous copy finish closing.
        std::thread::sleep(Duration::from_millis(1500));
    }
    tracing_subscriber::fmt()
        .with_env_filter(tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| "mlvshare=info,mlvshare_core=info,warn".into()))
        .init();
    // A separate data folder runs a separate copy, for testing on one PC.
    let own_data = std::env::var_os("MLVSHARE_DATA").map(PathBuf::from);
    // After an update the app shows itself, even if it had started hidden.
    let hidden = std::env::args().any(|a| a == "--hidden") && !std::env::args().any(|a| a == update::SHOW);

    // Raw keyboard input for the focused window, on by default, would keep the
    // hook in keys.rs from being called. Nothing here uses it.
    let mut b = tauri::Builder::default().device_event_filter(tauri::DeviceEventFilter::Always);
    if own_data.is_none() {
        b = b.plugin(tauri_plugin_single_instance::init(|app, _, _| show_main(app)));
    }
    b.plugin(tauri_plugin_autostart::init(tauri_plugin_autostart::MacosLauncher::LaunchAgent, Some(vec!["--hidden"])))
        .plugin(tauri_plugin_updater::Builder::new().build())
        .setup(move |app| {
            let dir = match own_data {
                Some(d) => d,
                None => app.path().app_config_dir()?,
            };
            let config = Arc::new(Mutex::new(Config::load(&dir)?));
            let h = app.handle().clone();
            let host = Host::new(config.clone(), move |e| {
                match &e {
                    HostEvent::Sessions | HostEvent::Approval => side_windows(&h),
                    HostEvent::Notice(n) => {
                        let _ = h.emit("notice", n);
                    }
                    HostEvent::PasswordChanged => {}
                }
                changed(&h);
            })?;
            app.manage(App {
                config,
                host,
                node: Default::default(),
                trouble: Default::default(),
                views: Default::default(),
                next: AtomicU32::new(1),
                connecting: Default::default(),
                update: Default::default(),
            });
            update::watch(app.handle().clone());

            let h = app.handle().clone();
            tauri::async_runtime::spawn(async move {
                restart_node(&h.state::<App>()).await;
                changed(&h);
                // The relay connection comes and goes with the network.
                let mut was = None;
                loop {
                    tokio::time::sleep(Duration::from_secs(1)).await;
                    let st = h.state::<App>();
                    let now = st.node.lock().await.as_ref().map(|n| n.net.online());
                    if now != was {
                        was = now;
                        changed(&h);
                    }
                }
            });

            let open = MenuItem::with_id(app, "open", "Open MLV Share", true, None::<&str>)?;
            let quit = MenuItem::with_id(app, "quit", "Quit (nobody can connect)", true, None::<&str>)?;
            TrayIconBuilder::with_id("tray")
                .icon(app.default_window_icon().expect("icon").clone())
                .tooltip("MLV Share")
                .menu(&Menu::with_items(app, &[&open, &quit])?)
                .show_menu_on_left_click(false)
                .on_menu_event(|app, e| match e.id().as_ref() {
                    "open" => show_main(app),
                    "quit" => app.exit(0),
                    _ => {}
                })
                .on_tray_icon_event(|t, e| {
                    if let TrayIconEvent::Click { button: MouseButton::Left, button_state: MouseButtonState::Up, .. } = e {
                        show_main(t.app_handle());
                    }
                })
                .build(app)?;
            if !hidden {
                show_main(app.handle());
            }
            Ok(())
        })
        .on_window_event(on_window)
        .invoke_handler(tauri::generate_handler![
            snapshot, save_settings, set_autostart, new_password, set_unattended, scan, has_saved_password, forget, connect, cancel_connect,
            session_open, session_grab, kick, answer, open_received, restart_elevated,
            update::check_update, update::install_update
        ])
        .build(tauri::generate_context!())
        .expect("start MLV Share")
        .run(|_, e| {
            // Closing the last session window must not end the app.
            if let tauri::RunEvent::ExitRequested { api, code: None, .. } = e {
                api.prevent_exit();
            }
        });
}
