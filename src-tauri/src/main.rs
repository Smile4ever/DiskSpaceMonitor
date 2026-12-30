#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod claude;
mod clean;
mod cloud;
mod disks;
mod explore;
#[cfg(windows)]
mod explorer_menu;
#[cfg(windows)]
mod fat;
mod files;
mod filter;
mod icon;
mod index;
mod language;
mod local;
#[cfg(windows)]
mod lost;
mod map;
mod monitor;
#[cfg(windows)]
mod ntfs;
#[cfg(windows)]
mod phones;
mod process;
mod rights;
mod saved;
mod scan;
#[cfg(windows)]
mod shadows;
mod shell;
mod store;
mod tidy;
mod trash;
mod twins;
mod update;
#[cfg(windows)]
mod vhd;
#[cfg(windows)]
mod wsl;

use cloud::{Cloud, Rclone};
use jiff::{civil::DateTime, SignedDuration, ZonedDateTime};
use language::t;
use monitor::{Disk, Kind, Level, Monitor, Settings};
use serde::Serialize;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::{Mutex, MutexGuard};
use std::time::Duration;
use store::{Point, Store};
use tauri::image::Image;
use tauri::menu::{Menu, MenuItem, PredefinedMenuItem};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri::{AppHandle, Emitter, Manager, RunEvent, WebviewUrl, WebviewWindowBuilder, Wry};
use tauri_plugin_autostart::{MacosLauncher, ManagerExt};
use tauri_plugin_clipboard_manager::ClipboardExt;
use tauri_plugin_notification::NotificationExt;

const TRAY: &str = "main";
/// With this argument, which the login start uses, only the tray icon appears.
const TRAY_ONLY: &str = "--tray";

struct State {
    store: Store,
    settings: Settings,
    monitor: Monitor,
    disks: Vec<Disk>,
    last_log: Option<DateTime>,
    networks: Vec<Disk>,
    clouds: Vec<Cloud>,
    /// For everything with a limit in percent.
    cloud_monitor: Monitor,
    /// The number of a newer version.
    update: Option<String>,
    /// The app was never started before on this computer.
    first: bool,
}

struct App {
    state: Mutex<State>,
    /// Another one after another language is chosen.
    summary: Mutex<Option<MenuItem<Wry>>>,
    folder: PathBuf,
    /// Stops waiting for the sign-in in the browser.
    cancel_connect: AtomicBool,
    connecting: AtomicBool,
}

impl App {
    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }
}

/// Without the cloud.
fn all_disks(app: &AppHandle) -> Vec<Disk> {
    let shared = app.state::<App>();
    let state = shared.state();
    state.disks.iter().chain(&state.networks).cloned().collect()
}

fn check(app: &AppHandle) {
    let shared = app.state::<App>();
    let all = disks::list();
    // A full USB stick is no reason for a warning, and comes and goes.
    let disks: Vec<Disk> = all.iter().filter(|d| d.kind == Kind::Fixed).cloned().collect();
    let now = ZonedDateTime::now().datetime();
    let (alerts, level) = {
        let mut guard = shared.state();
        let state = &mut *guard;
        state.disks = all;
        if state.last_log.is_none_or(|t| now.duration_since(t) >= SignedDuration::from_mins(15)) && !disks.is_empty() {
            match state.store.append(now, &disks) {
                Ok(()) => state.last_log = Some(now),
                Err(e) => eprintln!("history not saved: {e}"),
            }
        }
        let level = disks.iter().map(|d| state.settings.level(d.free)).max().unwrap_or(Level::Fine);
        (state.monitor.check(now, &disks, &state.settings), level)
    };

    // The lock is free again: these calls may wait for the main thread.
    let lines: Vec<String> = disks
        .iter()
        .map(|d| t("{0} {1} of {2} GB free", &[&d.id, &language::number(d.free, 1), &language::number(d.total, 0)]))
        .collect();
    if let (Some(tray), Some(least)) = (app.tray_by_id(TRAY), disks.iter().map(|d| d.free).reduce(f64::min)) {
        let size = icon::SIZE as u32;
        let _ = tray.set_icon(Some(Image::new_owned(icon::draw(least, level), size, size)));
        let _ = tray.set_tooltip(Some(lines.join("\n")));
        let summary = shared.summary.lock().unwrap_or_else(|e| e.into_inner()).clone();
        if let Some(summary) = summary {
            let _ = summary.set_text(lines.join("  |  "));
        }
    }
    let _ = app.emit("updated", ());
    notify(app, &t(if level == Level::Critical { "Disk almost full" } else { "Disk space warning" }, &[]), &alerts);
}

fn notify(app: &AppHandle, title: &str, alerts: &[String]) {
    if alerts.is_empty() {
        return;
    }
    if let Err(e) = app.notification().builder().title(title).body(alerts.join("\n")).show() {
        eprintln!("notification not shown: {e}");
    }
}

/// Warns about storage with a limit in percent.
fn watch(app: &AppHandle, spaces: &[Disk], title: &str) {
    let shared = app.state::<App>();
    let now = ZonedDateTime::now().datetime();
    let alerts = {
        let mut guard = shared.state();
        let state = &mut *guard;
        if let Err(e) = state.store.append(now, spaces) {
            eprintln!("history not saved: {e}");
        }
        let percent = state.settings.cloud;
        let mut alerts = Vec::new();
        for space in spaces {
            alerts.extend(state.cloud_monitor.check(now, std::slice::from_ref(space), &cloud::limits(space, percent)));
        }
        alerts
    };
    let _ = app.emit("updated", ());
    notify(app, title, &alerts);
}

/// Can take long, hence apart from the other disks.
fn check_networks(app: &AppHandle, log: bool) {
    let networks = disks::networks();
    app.state::<App>().state().networks = networks.clone();
    if log {
        // A phone comes and goes: nothing to keep or to warn about.
        let networks: Vec<Disk> = networks.into_iter().filter(|d| d.kind == Kind::Network).collect();
        watch(app, &networks, &t("Network drive almost full", &[]));
    } else {
        let _ = app.emit("updated", ());
    }
}

/// Asks every connected account, or only this one, for its free space. Slow: it goes over the internet.
fn check_clouds(app: &AppHandle, only: Option<&str>) {
    let asked = |remote: &str| only.is_none_or(|o| o == remote);
    let shared = app.state::<App>();
    let rclone = Rclone::find(&shared.folder);
    if let Some(rclone) = &rclone {
        for account in cloud::accounts(&shared.folder).iter().filter(|a| a.incomplete() && asked(&a.remote)) {
            if let Err(e) = rclone.complete(&shared.folder, &account.remote) {
                eprintln!("account not complete: {e}");
            }
        }
    }
    let accounts = cloud::accounts(&shared.folder);
    let mut clouds = cloud::overview(&shared.folder);
    for cloud in clouds.iter_mut().filter(|c| c.connected && asked(&c.id)) {
        let account = accounts.iter().find(|a| a.remote == cloud.id);
        let title = account.map(cloud::Account::title).unwrap_or_default();
        match rclone.as_ref().map(|r| r.space(&cloud.id, &title)) {
            None => cloud.error = Some("rclone is missing. Install this app again.".into()),
            Some(Ok(space)) => cloud.space = Some(space),
            // No error: then there is only no room to watch.
            Some(Err(e)) if e == cloud::NO_LIMIT => cloud.endless = true,
            Some(Err(e)) => {
                cloud.refused = cloud::refused(&e);
                cloud.error = Some(e);
            }
        }
        // Last, because right after the start the disks are not known yet.
        cloud.local = !cloud.lists && account.is_some_and(|a| clean::synced_folder(app, a).is_some());
    }
    // Without what was not asked, or it would be in the history again.
    let spaces: Vec<Disk> = clouds.iter().filter_map(|c| c.space.clone()).collect();
    {
        let mut state = shared.state();
        for cloud in &mut clouds {
            let Some(known) = state.clouds.iter().find(|c| c.id == cloud.id) else { continue };
            if !asked(&cloud.id) {
                *cloud = known.clone();
            } else if cloud.error.is_some() && !cloud.refused {
                // One failed check is no reason to hide what is known.
                cloud.space = known.space.clone();
                cloud.endless = known.endless;
            }
        }
        state.clouds = clouds;
    }
    watch(app, &spaces, &t("Cloud storage almost full", &[]));
}

/// Creating a window inside an event handler can block on Windows, hence the thread.
fn show_window(app: &AppHandle) {
    let app = app.clone();
    std::thread::spawn(move || {
        if let Some(window) = app.get_webview_window("main") {
            let _ = window.unminimize();
            let _ = window.show();
            let _ = window.set_focus();
            return;
        }
        // Never larger than the screen, with some room for the title bar.
        let room = app.primary_monitor().ok().flatten().map_or((1200.0, 800.0), |m| {
            let size = m.work_area().size.to_logical::<f64>(m.scale_factor());
            (size.width - 16.0, size.height - 48.0)
        });
        let mut window = WebviewWindowBuilder::new(&app, "main", WebviewUrl::default());
        if let Some(folder) = clean::portable() {
            window = window.data_directory(folder);
        }
        let window = window
            .title("Disk Space Monitor")
            .inner_size(room.0.min(1200.0), room.1.min(800.0))
            .min_inner_size(room.0.min(680.0), room.1.min(460.0))
            .center()
            .build();
        if let Err(e) = window {
            eprintln!("window not opened: {e}");
        }
    });
}

#[derive(Serialize)]
struct Status {
    disks: Vec<Disk>,
    settings: Settings,
    autostart: bool,
    clouds: Vec<Cloud>,
    version: String,
    update: Option<String>,
    first: bool,
}

#[tauri::command(async)]
fn status(app: AppHandle) -> Status {
    let autostart = app.autolaunch().is_enabled().unwrap_or(false);
    let shared = app.state::<App>();
    let state = shared.state();
    Status {
        clouds: state.clouds.clone(),
        disks: state.disks.iter().chain(&state.networks).cloned().collect(),
        settings: state.settings.clone(),
        autostart,
        version: app.package_info().version.to_string(),
        update: state.update.clone(),
        first: state.first,
    }
}

#[tauri::command(async)]
fn history(app: AppHandle, disk: String, days: u16) -> Result<Vec<Point>, String> {
    let from = ZonedDateTime::now().datetime() - SignedDuration::from_hours(24 * i64::from(days));
    app.state::<App>().state().store.history(&disk, from).map_err(|e| format!("The history cannot be read: {e}"))
}

#[tauri::command(async)]
fn save_settings(app: AppHandle, settings: Settings) -> Result<(), String> {
    settings.validate()?;
    let another = app.state::<App>().state().settings.language != settings.language;
    if another {
        language::choose(settings.language.as_deref());
    }
    let filtered = {
        let shared = app.state::<App>();
        let mut state = shared.state();
        state.store.save_settings(&settings).map_err(|e| format!("Not saved: {e}"))?;
        let filtered = state.settings.filter != settings.filter;
        state.settings = settings;
        filtered
    };
    if filtered {
        clean::forget_disks(&app);
    }
    if another {
        let menu = tray_menu(&app).map_err(|e| e.to_string())?;
        if let Some(tray) = app.tray_by_id(TRAY) {
            tray.set_menu(Some(menu)).map_err(|e| e.to_string())?;
        }
    }
    check(&app);
    Ok(())
}

#[tauri::command]
fn language() -> &'static str {
    language::code()
}

#[tauri::command(async)]
fn set_autostart(app: AppHandle, on: bool) -> Result<bool, String> {
    let auto = app.autolaunch();
    if on { auto.enable() } else { auto.disable() }.map_err(|e| e.to_string())?;
    auto.is_enabled().map_err(|e| e.to_string())
}

#[tauri::command(async)]
fn open_storage_settings() -> Result<(), String> {
    #[cfg(target_os = "linux")]
    {
        // The disk usage program of GNOME, or else the file manager.
        if std::process::Command::new("baobab").spawn().is_ok() {
            return Ok(());
        }
        tauri_plugin_opener::open_path("/", None::<&str>).map_err(|e| e.to_string())
    }
    #[cfg(not(target_os = "linux"))]
    {
        let url = if cfg!(windows) { "ms-settings:storagesense" } else { "x-apple.systempreferences:com.apple.settings.Storage" };
        tauri_plugin_opener::open_url(url, None::<&str>).map_err(|e| e.to_string())
    }
}

#[tauri::command]
async fn connect_cloud(
    app: AppHandle,
    id: String,
    key: Option<(String, String)>,
    login: Option<(String, String, String)>,
    files: bool,
) -> Result<String, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let service = cloud::service(&id)?;
        let shared = app.state::<App>();
        let rclone = Rclone::find(&shared.folder).ok_or("rclone is missing. Install this app again.")?;
        let key = key.as_ref().map(|(id, secret)| (id.trim(), secret.trim()));
        if service.asks_key() && key.is_none_or(|(id, secret)| id.is_empty() || secret.is_empty()) {
            return Err(format!("{} needs a client ID and secret of your own.", service.name));
        }
        if shared.connecting.swap(true, Relaxed) {
            return Err("Another sign-in is still open.".into());
        }
        shared.cancel_connect.store(false, Relaxed);
        let result = if service.id == cloud::MEGA {
            let (user, password, code) = login.unwrap_or_default();
            rclone.connect_mega(&shared.folder, (user.trim(), &password, code.trim()), &shared.cancel_connect)
        } else {
            rclone.connect(&shared.folder, service, key.filter(|_| service.asks_key()), files, &shared.cancel_connect)
        };
        shared.connecting.store(false, Relaxed);
        let remote = result?;
        check_clouds(&app, None);
        // The window need not wait for this.
        let handle = app.clone();
        std::thread::spawn(move || clean::prepare_clouds(&handle));
        Ok(remote)
    })
    .await
    .map_err(|e| e.to_string())?
}

/// Storage with keys or a password: S3, Azure Blob or WebDAV.
#[tauri::command]
async fn connect_storage(app: AppHandle, id: String, values: Vec<(String, String)>, inside: String) -> Result<String, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let service = cloud::service(&id)?;
        let shared = app.state::<App>();
        let rclone = Rclone::find(&shared.folder).ok_or("rclone is missing. Install this app again.")?;
        if shared.connecting.swap(true, Relaxed) {
            return Err("Another sign-in is still open.".into());
        }
        shared.cancel_connect.store(false, Relaxed);
        let result = rclone.connect_storage(&shared.folder, service, &values, &inside, &shared.cancel_connect);
        shared.connecting.store(false, Relaxed);
        let remote = result?;
        check_clouds(&app, None);
        let handle = app.clone();
        std::thread::spawn(move || clean::prepare_clouds(&handle));
        Ok(remote)
    })
    .await
    .map_err(|e| e.to_string())?
}

/// Between the regular checks, when the user asks for it: one account, or all of them.
#[tauri::command]
async fn check_now(app: AppHandle, id: Option<String>) -> Result<(), String> {
    /// One after the other.
    static TURN: Mutex<()> = Mutex::new(());
    tauri::async_runtime::spawn_blocking(move || {
        let _turn = clean::lock(&TURN);
        check_clouds(&app, id.as_deref());
    })
    .await
    .map_err(|e| e.to_string())
}

/// The window itself may not always do this outside a click.
#[tauri::command(async)]
fn copy(app: AppHandle, text: String) -> Result<(), String> {
    app.clipboard().write_text(text).map_err(|e| e.to_string())
}

#[tauri::command]
fn cancel_connect(app: AppHandle) {
    app.state::<App>().cancel_connect.store(true, Relaxed);
}

#[tauri::command]
async fn disconnect_cloud(app: AppHandle, id: String) -> Result<(), String> {
    tauri::async_runtime::spawn_blocking(move || {
        let folder = app.state::<App>().folder.clone();
        if !cloud::accounts(&folder).iter().any(|a| a.remote == id) {
            return Err("This account is not connected any more.".into());
        }
        Rclone::find(&folder).ok_or("rclone is missing. Install this app again.")?.disconnect(&id)?;
        clean::forget_cloud(&app, &id);
        check_clouds(&app, None);
        Ok(())
    })
    .await
    .map_err(|e| e.to_string())?
}

/// Only these pages, so that the window cannot open just anything.
#[tauri::command(async)]
fn open_help(page: String) -> Result<(), String> {
    let url = match page.as_str() {
        "changes" => "https://github.com/Smile4ever/DiskSpaceMonitor/releases",
        "key" => "https://rclone.org/drive/#making-your-own-client-id",
        _ => return Err("Unknown page.".into()),
    };
    tauri_plugin_opener::open_url(url, None::<&str>).map_err(|e| e.to_string())
}

fn tray_menu(app: &AppHandle) -> tauri::Result<Menu<Wry>> {
    let item = |id: &str, text: &str, on: bool| MenuItem::with_id(app, id, t(text, &[]), on, None::<&str>);
    let summary = item("summary", "Checking", false)?;
    let menu = Menu::with_items(
        app,
        &[
            &summary,
            &PredefinedMenuItem::separator(app)?,
            &item("open", "Open", true)?,
            &item("clean", "Open storage settings", true)?,
            &PredefinedMenuItem::separator(app)?,
            &item("exit", "Exit", true)?,
        ],
    )?;
    *app.state::<App>().summary.lock().unwrap_or_else(|e| e.into_inner()) = Some(summary);
    Ok(menu)
}

fn setup(app: &mut tauri::App) -> Result<(), Box<dyn std::error::Error>> {
    #[cfg(target_os = "macos")]
    app.set_activation_policy(tauri::ActivationPolicy::Accessory);

    let folder = clean::own_folder(app.handle())?;
    let store = Store::new(&folder)?;
    let saved = store.settings();
    let first = saved.is_none();
    let settings = saved.unwrap_or_default();
    if first {
        store.save_settings(&settings)?;
        // A development build must not start at login, and neither must one on a stick.
        if !cfg!(debug_assertions) && clean::portable().is_none() {
            if let Err(e) = app.autolaunch().enable() {
                eprintln!("start at login not set: {e}");
            }
        }
    }

    // Not at login, not for a folder that was asked for, and not when this is the second start already.
    let plain = std::env::args().len() == 1;
    if settings.elevate && plain && !shell::elevated() && shell::elevate().is_ok() {
        std::process::exit(0);
    }

    language::choose(settings.language.as_deref());
    app.manage(App {
        state: Mutex::new(State {
            store,
            settings,
            monitor: Monitor::default(),
            disks: disks::list(),
            last_log: None,
            networks: Vec::new(),
            clouds: cloud::overview(&folder),
            cloud_monitor: Monitor::default(),
            update: None,
            first,
        }),
        summary: Mutex::new(None),
        folder,
        cancel_connect: AtomicBool::new(false),
        connecting: AtomicBool::new(false),
    });
    let menu = tray_menu(app.handle())?;
    let size = icon::SIZE as u32;
    TrayIconBuilder::with_id(TRAY)
        .icon(Image::new_owned(icon::draw(0.0, Level::Fine), size, size))
        .menu(&menu)
        .show_menu_on_left_click(false)
        .on_menu_event(|app, event| match event.id().as_ref() {
            "open" => show_window(app),
            "clean" => {
                if let Err(e) = open_storage_settings() {
                    eprintln!("{e}");
                }
            }
            "exit" => app.exit(0),
            _ => {}
        })
        .on_tray_icon_event(|tray, event| {
            if let TrayIconEvent::Click { button: MouseButton::Left, button_state: MouseButtonState::Up, .. } = event {
                show_window(tray.app_handle());
            }
        })
        .build(app)?;

    let handle = app.handle().clone();
    std::thread::spawn(move || loop {
        check(&handle);
        clean::rest(&handle);
        // Every minute, or as soon as something is plugged in or taken out.
        let before = disks::signature();
        for _ in 0..30 {
            std::thread::sleep(Duration::from_secs(2));
            if disks::signature() != before {
                clean::forget_loose(&handle);
                break;
            }
        }
    });
    let handle = app.handle().clone();
    std::thread::spawn(move || {
        let mut last_log: Option<std::time::Instant> = None;
        loop {
            let log = last_log.is_none_or(|t| t.elapsed() >= Duration::from_secs(15 * 60));
            if log {
                last_log = Some(std::time::Instant::now());
            }
            check_networks(&handle, log);
            std::thread::sleep(Duration::from_secs(60));
        }
    });
    let handle = app.handle().clone();
    std::thread::spawn(move || {
        // Not during the rush right after login.
        std::thread::sleep(Duration::from_secs(60));
        clean::prepare(&handle);
    });
    let handle = app.handle().clone();
    std::thread::spawn(move || {
        // Sooner again when a list is missing, such as without internet right after login. Not
        // without end: an account can stay out of order.
        let mut early = 3;
        loop {
            check_clouds(&handle, None);
            let soon = !clean::prepare_clouds(&handle) && early > 0;
            early = if soon { early - 1 } else { early };
            let start = std::time::Instant::now();
            // Looks at the setting each time, so that a change counts at once.
            loop {
                std::thread::sleep(Duration::from_secs(20));
                let minutes = if soon { 5.0 } else { handle.state::<App>().state().settings.cloud_minutes };
                if start.elapsed().as_secs_f64() >= minutes * 60.0 {
                    break;
                }
            }
        }
    });
    let handle = app.handle().clone();
    std::thread::spawn(move || loop {
        std::thread::sleep(Duration::from_secs(2 * 60));
        update::look(&handle);
        std::thread::sleep(Duration::from_secs(24 * 60 * 60));
    });
    ask_for(app.handle(), &std::env::args().collect::<Vec<_>>());
    if !std::env::args().any(|a| a == TRAY_ONLY) {
        show_window(app.handle());
    }
    Ok(())
}

/// Remembers the folder that the app was started with, for the window.
fn ask_for(app: &AppHandle, arguments: &[String]) -> bool {
    let Some(folder) = arguments.iter().skip_while(|a| *a != shell::OPEN).nth(1) else { return false };
    // Without the dot at the end that the menu of File Explorer needs.
    *clean::lock(&app.state::<explore::Explore>().asked) = Some(PathBuf::from(folder).components().collect());
    true
}

/// For scripts: measures a folder and saves what is in it, without a window. `-` instead of a file is the output of
/// the app, as CSV; `-.json` as JSON.
fn save_list(what: &str, folder: &std::path::Path, file: &std::path::Path) -> Result<(), String> {
    let folder = std::path::absolute(folder).map_err(|e| e.to_string())?;
    if !folder.is_dir() {
        return Err("This folder is gone.".into());
    }
    let pool = scan::pool(std::thread::available_parallelism().map_or(2, |n| n.get()))?;
    let tree = pool.install(|| scan::read_disk(&folder, &filter::Filter::default(), &scan::Progress::default()));
    let as_json = file.extension().is_some_and(|e| e.eq_ignore_ascii_case("json"));
    let full = |path: &[String]| path.iter().fold(folder.clone(), |p, n| p.join(n)).to_string_lossy().into_owned();
    let text = match what {
        shell::SAVE_TWINS => {
            let groups = pool.install(|| twins::find(&folder, twins::candidates(&tree, &[], 1), &scan::Progress::default()))?;
            let mut rows = vec![["Name", "Size", "Fingerprint", "Group"].map(String::from).to_vec()];
            for (i, group) in groups.iter().enumerate() {
                let size = (group.size * scan::GB).round().to_string();
                rows.extend(group.files.iter().map(|f| vec![full(f), size.clone(), group.hash.clone(), (i + 1).to_string()]));
            }
            saved::table_text(&rows, as_json)
        }
        shell::SAVE_RIGHTS => {
            let mut folders: Vec<Vec<String>> = vec![Vec::new()];
            tree.each(&mut Vec::new(), &mut |above, name, folder, _| {
                if folder.is_some() {
                    folders.push(above.iter().copied().chain([name]).map(Into::into).collect());
                }
            });
            let mut rows = vec![["Name", "Account", "Access", "Rights", "Inherited"].map(String::from).to_vec()];
            for path in &folders {
                // What comes from above is only told once, at the top.
                for r in rights::of(full(path).as_ref()).unwrap_or_default().iter().filter(|r| path.is_empty() || !r.inherited) {
                    let access = if r.allows { "Allowed" } else { "Forbidden" };
                    let inherited = if r.inherited { "Yes" } else { "No" };
                    rows.push(vec![full(path), r.account.clone(), access.into(), format!("0x{:08X}", r.mask), inherited.into()]);
                }
            }
            saved::table_text(&rows, as_json)
        }
        _ => saved::write(&tree, &folder.to_string_lossy(), std::path::MAIN_SEPARATOR, as_json),
    };
    if matches!(file.to_str(), Some("-" | "-.json")) {
        use std::io::Write;
        let mut out = std::io::stdout().lock();
        // Another program does not need the mark for spreadsheets.
        return out
            .write_all(text.trim_start_matches('\u{feff}').as_bytes())
            .and_then(|()| out.flush())
            .map_err(|e| format!("Not saved: {e}"));
    }
    std::fs::write(file, text).map_err(|e| format!("Not saved: {e}"))
}

/// Whether the menu of File Explorer has this app.
#[tauri::command(async)]
fn in_menu() -> bool {
    shell::in_menu()
}

#[tauri::command(async)]
fn set_in_menu(on: bool) -> Result<bool, String> {
    shell::set_in_menu(on, &t("Show what takes up space", &[]))?;
    Ok(shell::in_menu())
}

fn main() {
    let arguments: Vec<String> = std::env::args().collect();
    if let [_, after, process, ..] = &arguments[..] {
        // Started again as administrator: first the other one must be gone.
        if after == shell::AFTER {
            process.parse().map(shell::wait_for).unwrap_or(());
        }
    }
    if shell::elevated() {
        shell::read_everything();
    }
    if let [_, save, folder, file] = &arguments[..] {
        if [shell::SAVE, shell::SAVE_TWINS, shell::SAVE_RIGHTS].contains(&save.as_str()) {
            shell::console();
            std::process::exit(match save_list(save, folder.as_ref(), file.as_ref()) {
                Ok(()) => 0,
                Err(e) => {
                    eprintln!("{e}");
                    1
                }
            });
        }
    }
    tauri::Builder::default()
        // This one must come first: it ends a second start and opens the window of the first.
        .plugin(tauri_plugin_single_instance::init(|app, arguments, _| {
            if ask_for(app, &arguments) {
                let _ = app.emit("asked", ());
            }
            show_window(app)
        }))
        .plugin(tauri_plugin_notification::init())
        .plugin(tauri_plugin_clipboard_manager::init())
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_updater::Builder::new().build())
        .plugin(tauri_plugin_autostart::init(MacosLauncher::LaunchAgent, Some(vec![TRAY_ONLY])))
        .manage(clean::Clean::default())
        .manage(explore::Explore::default())
        .invoke_handler(tauri::generate_handler![
            status,
            language,
            update::install_update,
            history,
            save_settings,
            set_autostart,
            open_storage_settings,
            connect_cloud,
            connect_storage,
            cancel_connect,
            check_now,
            copy,
            disconnect_cloud,
            open_help,
            explore::browse,
            explore::pause,
            explore::reread,
            explore::types,
            explore::draw,
            explore::point,
            explore::locate,
            explore::largest,
            explore::search,
            explore::duplicates,
            explore::cancel_work,
            explore::names,
            explore::ages,
            explore::permissions,
            explore::shadows,
            explore::remove_shadows,
            explore::make_shadow,
            explore::find_lost,
            explore::lost,
            explore::save_lost_to,
            explore::save_lost,
            explore::save_table,
            explore::tidy,
            explore::asked,
            in_menu,
            set_in_menu,
            explore::events,
            explore::looks,
            explore::owners,
            explore::properties,
            explore::explorer_menu,
            explore::prompt,
            explore::run_command,
            explore::remove,
            explore::move_items,
            explore::compress,
            explore::link,
            explore::recycle_bin,
            explore::empty_recycle_bin,
            explore::synced,
            explore::protected,
            explore::tool,
            explore::is_elevated,
            explore::elevate,
            explore::pick_folder,
            explore::save_list,
            explore::load_list,
            clean::cancel_browse,
            clean::reveal_folder,
            clean::chat,
            clean::cancel_chat,
            clean::analyse,
            clean::cancel_analysis,
            clean::move_to_trash,
            clean::reveal,
            clean::has_local,
            clean::open_file,
            clean::reveal_local
        ])
        .setup(setup)
        .build(tauri::generate_context!())
        .expect("Disk Space Monitor could not start")
        .run(|_, event| {
            // Closing the window leaves the monitor running; only Exit gives a code.
            if let RunEvent::ExitRequested { code: None, api, .. } = event {
                api.prevent_exit();
            }
        });
}
