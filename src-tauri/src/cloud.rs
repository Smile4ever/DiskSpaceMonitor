//! The free space of cloud storage, asked through rclone.
use crate::monitor::{Disk, Kind, Settings};
use crate::process;
use serde::{Deserialize, Serialize};
use std::fs;
use std::hash::{BuildHasher, RandomState};
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::{mpsc, Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

const GB: f64 = 1024.0 * 1024.0 * 1024.0;
pub const NO_LIMIT: &str = "This account has no fixed limit.";

pub struct Service {
    pub id: &'static str,
    pub name: &'static str,
    /// Ask for no more than reading, where the service has such a choice.
    options: &'static [&'static str],
    /// rclone has no shared access any more: this app needs a key, see `google_key`.
    own_key: bool,
    /// In the others the app only reads, also where the service has no smaller permission.
    pub can_delete: bool,
    /// Storage with keys or a password instead of a sign-in; see `connect_storage`.
    pub storage: bool,
}

/// With only this permission Google shows no warning and needs no review of the app. It gives the free
/// space, but no list of files. For that the user can choose the one in `SERVICES`, and gets the warning.
const SPACE_ONLY: &str = "drive.file";

/// The key of this app, given when building. Google does not regard it as secret in a desktop app.
fn google_key() -> Option<(&'static str, &'static str)> {
    let (id, secret) = (option_env!("DSM_GOOGLE_ID").unwrap_or(""), option_env!("DSM_GOOGLE_SECRET").unwrap_or(""));
    (!id.is_empty() && !secret.is_empty()).then_some((id, secret))
}

impl Service {
    /// Without a key in the app, the user has to make one.
    pub fn asks_key(&self) -> bool {
        self.own_key && google_key().is_none()
    }
}

/// The only one without a sign-in in the browser; see `connect_mega`.
pub const MEGA: &str = "mega";
const REFUSED: &str = "MEGA does not accept this. Check the mail address, the password and the code.";

/// The id is also the type in rclone.
pub const SERVICES: [Service; 10] = [
    Service { id: "dropbox", name: "Dropbox", options: &[], own_key: false, can_delete: true, storage: false },
    Service {
        id: "drive",
        name: "Google Drive",
        options: &["scope=drive.metadata.readonly"],
        own_key: true,
        can_delete: false,
        storage: false,
    },
    Service {
        id: "onedrive",
        name: "OneDrive",
        options: &["access_scopes=Files.Read Files.Read.All Sites.Read.All offline_access"],
        own_key: false,
        can_delete: false,
        storage: false,
    },
    Service { id: "box", name: "Box", options: &[], own_key: false, can_delete: false, storage: false },
    Service { id: "pcloud", name: "pCloud", options: &[], own_key: false, can_delete: false, storage: false },
    Service { id: "yandex", name: "Yandex Disk", options: &[], own_key: false, can_delete: false, storage: false },
    Service { id: MEGA, name: "MEGA", options: &[], own_key: false, can_delete: false, storage: false },
    Service { id: "s3", name: "S3", options: &[], own_key: false, can_delete: true, storage: true },
    Service { id: "azureblob", name: "Azure Blob", options: &[], own_key: false, can_delete: true, storage: true },
    Service { id: "webdav", name: "WebDAV", options: &[], own_key: false, can_delete: true, storage: true },
];

pub fn service(id: &str) -> Result<&'static Service, String> {
    SERVICES.iter().find(|s| s.id == id).ok_or_else(|| "Unknown service.".into())
}

/// What the window shows for one account, or for a service without accounts.
#[derive(Clone, Debug, Default, Serialize)]
pub struct Cloud {
    /// The name in rclone; the service itself when nothing is connected.
    pub id: String,
    pub service: String,
    pub name: String,
    pub account: Option<String>,
    pub own_key: bool,
    pub connected: bool,
    /// Whether the app may see which files there are.
    pub lists: bool,
    /// It may not, but the files are in a folder on this computer.
    pub local: bool,
    /// Storage with keys or a password: there is no website, and the app may delete.
    pub storage: bool,
    /// There is no limit, so no room to watch.
    pub endless: bool,
    pub space: Option<Disk>,
    pub error: Option<String>,
    /// The error is about the access itself: only connecting again helps.
    pub refused: bool,
}

#[derive(Deserialize)]
struct About {
    total: Option<f64>,
    used: Option<f64>,
    free: Option<f64>,
}

fn parse(text: &str, name: &str) -> Result<Disk, String> {
    let about: About = serde_json::from_str(text).map_err(|_| "rclone gave no usable answer.")?;
    let total = about.total.filter(|t| *t > 0.0).ok_or(NO_LIMIT)?;
    let free = about.free.or(about.used.map(|u| total - u)).ok_or("The service does not say how much is free.")?;
    Ok(Disk { id: name.into(), label: String::new(), kind: Kind::Cloud, free: free.max(0.0) / GB, total: total / GB })
}

/// The limits in GB that belong to a percentage of this account or drive.
pub fn limits(space: &Disk, percent: f64) -> Settings {
    let warn = space.total * percent / 100.0;
    Settings { warn, critical: warn / 3.0, drop: 0.0, ..Settings::default() }
}

pub struct Rclone {
    program: PathBuf,
    config: PathBuf,
}

/// A file of our own, so that other settings of rclone stay as they are.
fn config(folder: &Path) -> PathBuf {
    folder.join("rclone.conf")
}

/// The setting of our own in the file of rclone, see `Account::root`.
const ROOT: &str = "dsm_folder";

/// One signed-in account.
#[derive(Clone)]
pub struct Account {
    pub remote: String,
    pub service: &'static Service,
    /// Usually the mail address. Kept in the description of rclone.
    pub user: Option<String>,
    /// Whether the app may see which files there are.
    pub lists: bool,
    /// Only for storage: the bucket or container, and maybe a folder in it. rclone does not use this.
    pub root: String,
    /// For MEGA the session.
    token: String,
    /// Only pCloud: it has one address for Europe and one for the rest. rclone keeps it at the sign-in.
    host: Option<String>,
    /// False for a OneDrive of which the drive is not known yet; see `complete`.
    ready: bool,
}

impl Account {
    pub fn incomplete(&self) -> bool {
        self.user.is_none() || !self.ready
    }

    /// How rclone calls something in this account.
    fn path(&self, path: &str) -> String {
        let inside = [self.root.as_str(), path.trim_matches('/')].into_iter().filter(|p| !p.is_empty());
        format!("{}:{}", self.remote, inside.collect::<Vec<_>>().join("/"))
    }

    /// The name in the history and in warnings.
    pub fn title(&self) -> String {
        format!("{} {}", self.service.name, self.user.as_deref().unwrap_or(&self.remote))
    }
}

fn read(text: &str) -> Vec<Account> {
    let mut result = Vec::new();
    for section in text.split("\n[").map(|s| s.trim_start_matches('[')) {
        let Some((remote, rest)) = section.split_once(']') else { continue };
        let value = |key: &str| {
            rest.lines().filter_map(|l| l.split_once('=')).find(|(k, _)| k.trim() == key).map(|(_, v)| v.trim().to_string())
        };
        let Some(service) = value("type").and_then(|t| SERVICES.iter().find(|s| s.id == t)) else { continue };
        let user = value("description").filter(|u| !u.is_empty());
        let ready = service.id != "onedrive" || value("drive_id").is_some_and(|d| !d.is_empty());
        result.push(Account {
            remote: remote.into(),
            service,
            user,
            lists: value("scope").as_deref() != Some(SPACE_ONLY),
            root: value(ROOT).unwrap_or_default(),
            token: value("token").or_else(|| value("session_id")).unwrap_or_default(),
            host: value("hostname").filter(|h| !h.is_empty()),
            ready,
        });
    }
    result
}

/// The settings for rclone, and how the user knows this storage.
fn storage(
    id: &str,
    values: &[(String, String)],
    inside: &str,
) -> Result<(serde_json::Map<String, serde_json::Value>, String), String> {
    let value = |key: &str| values.iter().find(|(k, _)| k == key).map(|(_, v)| v.trim()).unwrap_or_default();
    let inside = inside.trim().replace('\\', "/").trim_matches('/').to_string();
    let server = |url: &str| url.split("://").last().unwrap_or(url).trim_end_matches('/').to_string();
    let mut options: Vec<(&str, String)> = Vec::new();
    let from = match id {
        "webdav" => {
            let url = value("url");
            if !url.starts_with("https://") && !url.starts_with("http://") {
                return Err("The address starts with https:// or http://.".into());
            }
            options.extend([("url", url.into()), ("vendor", "other".into()), ("user", value("user").into())]);
            options.push(("pass", value("pass").into()));
            server(url)
        }
        "s3" => {
            let endpoint = value("endpoint");
            let provider = if endpoint.is_empty() { "AWS" } else { "Other" };
            options.extend([("provider", provider.into()), ("endpoint", endpoint.into())]);
            for key in ["region", "access_key_id", "secret_access_key", "session_token"] {
                options.push((key, value(key).into()));
            }
            if endpoint.is_empty() {
                "Amazon S3".into()
            } else {
                server(endpoint)
            }
        }
        "azureblob" => {
            let (account, secret) = (value("account"), value("secret"));
            if account.is_empty() {
                return Err("Fill in the name of the account.".into());
            }
            if secret.contains("sig=") {
                // A shared access signature: with the address in front of it, or only the end.
                let whole = secret.starts_with("https://");
                let base = format!("https://{account}.blob.core.windows.net/{}", inside.split('/').next().unwrap_or(""));
                options
                    .push(("sas_url", if whole { secret.into() } else { format!("{base}?{}", secret.trim_start_matches('?')) }));
            } else {
                options.extend([("account", account.into()), ("key", secret.into())]);
            }
            account.into()
        }
        _ => return Err("Unknown service.".into()),
    };
    let title = if inside.is_empty() { from } else { format!("{from}/{inside}") };
    options.extend([(ROOT, inside), ("description", title.clone())]);
    // It goes into a file with one setting per line.
    if options.iter().any(|(_, v)| v.contains(char::is_control)) {
        return Err("A field has a character that cannot be used.".into());
    }
    Ok((options.into_iter().filter(|(_, v)| !v.is_empty()).map(|(k, v)| (k.into(), v.into())).collect(), title))
}

pub fn accounts(folder: &Path) -> Vec<Account> {
    read(&fs::read_to_string(config(folder)).unwrap_or_default())
}

/// Every account, and every service that has none yet, before anything was asked.
pub fn overview(folder: &Path) -> Vec<Cloud> {
    let accounts = accounts(folder);
    let mut result = Vec::new();
    for service in &SERVICES {
        let empty = Cloud {
            id: service.id.into(),
            service: service.id.into(),
            name: service.name.into(),
            own_key: service.asks_key(),
            storage: service.storage,
            ..Cloud::default()
        };
        let own: Vec<_> = accounts.iter().filter(|a| a.service.id == service.id).collect();
        if own.is_empty() {
            result.push(empty);
            continue;
        }
        for a in own {
            result.push(Cloud {
                id: a.remote.clone(),
                account: a.user.clone(),
                connected: true,
                lists: a.lists,
                ..empty.clone()
            });
        }
    }
    result
}

fn free_name(service: &Service, accounts: &[Account]) -> String {
    let taken = |name: &String| accounts.iter().any(|a| a.remote == *name);
    let names = std::iter::once(service.id.to_string()).chain((2..).map(|n| format!("{}-{n}", service.id)));
    names.into_iter().find(|n| !taken(n)).expect("endless")
}

/// A path with slashes, also on Windows.
pub fn slashes(path: &Path) -> String {
    path.to_string_lossy().replace('\\', "/")
}

fn bearer(account: &Account) -> Result<String, String> {
    let token: serde_json::Value = serde_json::from_str(&account.token).map_err(|_| "There is no access stored.")?;
    let kind = if account.service.id == "yandex" { "OAuth" } else { "Bearer" };
    Ok(format!("{kind} {}", token["access_token"].as_str().unwrap_or_default()))
}

/// Asks Dropbox directly: much quicker than rclone, which opens every folder.
pub fn dropbox(account: &Account, what: &str, question: &serde_json::Value) -> Result<serde_json::Value, String> {
    let timeout = Some(Duration::from_secs(60));
    let agent: ureq::Agent = ureq::Agent::config_builder().timeout_global(timeout).http_status_as_error(false).build().into();
    let bearer = bearer(account)?;
    for attempt in 1.. {
        let answer =
            agent.post(format!("https://api.dropboxapi.com/2/{what}")).header("Authorization", &bearer).send_json(question);
        let mut answer = answer.map_err(|e| format!("Dropbox does not answer: {e}"))?;
        let status = answer.status().as_u16();
        // Too many questions at once.
        if status == 429 && attempt < 4 {
            let wait = answer.headers().get("Retry-After").and_then(|w| w.to_str().ok()?.parse().ok()).unwrap_or(5);
            std::thread::sleep(Duration::from_secs(std::cmp::min(wait, 30)));
            continue;
        }
        let text = answer.body_mut().read_to_string().map_err(|e| format!("Dropbox does not answer: {e}"))?;
        let value: serde_json::Value = serde_json::from_str(&text).unwrap_or_default();
        if status == 200 {
            return Ok(value);
        }
        let reason = value["error_summary"].as_str().unwrap_or(&text);
        return Err(format!("Dropbox: {}", reason.chars().take(200).collect::<String>()));
    }
    unreachable!("the last attempt returns")
}

/// Asks the service itself: rclone cannot tell this for all of them.
fn ask(account: &Account) -> Result<serde_json::Value, String> {
    let bearer = bearer(account)?;
    let agent: ureq::Agent = ureq::Agent::config_builder().timeout_global(Some(Duration::from_secs(20))).build().into();
    let get = |url: &str| agent.get(url).header("Authorization", &bearer).call();
    let answer = match account.service.id {
        "dropbox" => {
            agent.post("https://api.dropboxapi.com/2/users/get_current_account").header("Authorization", &bearer).send_empty()
        }
        "drive" => get("https://www.googleapis.com/drive/v3/about?fields=user(emailAddress,displayName)"),
        "box" => get("https://api.box.com/2.0/users/me?fields=login,name"),
        "pcloud" => get(&format!("https://{}/userinfo", account.host.as_deref().unwrap_or("api.pcloud.com"))),
        "yandex" => get("https://cloud-api.yandex.net/v1/disk?fields=user"),
        _ => get("https://graph.microsoft.com/v1.0/me/drive?$select=id,driveType,owner"),
    };
    let mut answer = answer.map_err(|e| format!("{} does not answer: {e}", account.service.name))?;
    answer.body_mut().read_json().map_err(|e| e.to_string())
}

/// Where each service puts the mail address, and otherwise the name.
const USER: [&str; 8] = [
    "/email",
    "/user/emailAddress",
    "/owner/user/email",
    "/login",
    "/user/login",
    "/name/display_name",
    "/user/displayName",
    "/owner/user/displayName",
];

fn find_user(answer: &serde_json::Value) -> Option<String> {
    let user = USER.iter().find_map(|p| answer.pointer(p)?.as_str().filter(|u| !u.trim().is_empty()))?;
    // It goes into a file with one setting per line.
    Some(user.replace(char::is_control, " ").trim().to_string())
}

/// Ends the program when it is no longer needed, also after an error.
struct Stop(Child);
impl Drop for Stop {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn reason(errors: &str) -> String {
    // The last line has the cause; the ones before it are progress.
    let line = errors.lines().rev().find(|l| !l.trim().is_empty()).unwrap_or("unknown error");
    format!("rclone: {}", line.chars().take(300).collect::<String>())
}

/// Whether the service does not accept the stored access any more. Not for every error about a token:
/// rclone also says that one may have expired when there is no internet.
pub fn refused(error: &str) -> bool {
    ["invalid_grant", "invalid_access_token", "expired_access_token", "empty token", "401 Unauthorized"]
        .iter()
        .any(|r| error.contains(r))
}

fn only_locked(errors: &str) -> bool {
    let mut lines = errors.lines().filter(|l| l.contains(" ERROR ")).peekable();
    lines.peek().is_some()
        && lines.all(|l| l.contains("error listing") && (l.contains("invalidResourceId") || l.contains("accessDenied")))
}

fn ask_rclone(port: u16, password: &str, question: &serde_json::Value) -> Result<(), String> {
    use base64::Engine;
    let login = format!("Basic {}", base64::engine::general_purpose::STANDARD.encode(format!("app:{password}")));
    // It needs a moment to start.
    let ready = (0..100).any(|_| {
        std::thread::sleep(Duration::from_millis(100));
        TcpStream::connect(("127.0.0.1", port)).is_ok()
    });
    if !ready {
        return Err("rclone could not start.".into());
    }
    let agent: ureq::Agent = ureq::Agent::config_builder().http_status_as_error(false).proxy(None).build().into();
    let url = format!("http://127.0.0.1:{port}/config/create");
    let mut answer = agent.post(url).header("Authorization", &login).send_json(question).map_err(|e| format!("rclone: {e}"))?;
    if answer.status().is_success() {
        return Ok(());
    }
    let value: serde_json::Value = answer.body_mut().read_json().unwrap_or_default();
    let reason = value["error"].as_str().unwrap_or("the sign-in failed");
    Err(format!("rclone: {}", reason.chars().take(300).collect::<String>()))
}

/// The address in the browser at the end of every sign-in; the services know rclone by it.
const LAST_PAGE: &str = "127.0.0.1:53682";

/// Shows the last page of a sign-in again. rclone shows it once and then closes at once, so a browser
/// that loads it twice, as Firefox does, would say that it cannot connect although all went well.
struct LastPage {
    stop: Arc<AtomicBool>,
    thread: Option<std::thread::JoinHandle<()>>,
}

/// Of the last sign-in. It must give way to the next one.
static LAST: Mutex<Option<LastPage>> = Mutex::new(None);

impl LastPage {
    /// Waits until rclone has the address and lets go of it, and then answers for a while.
    fn start(address: &'static str) -> Self {
        let stop = Arc::new(AtomicBool::new(false));
        let stopped = stop.clone();
        let thread = std::thread::spawn(move || {
            let go = || !stopped.load(Relaxed);
            let pause = || std::thread::sleep(Duration::from_millis(10));
            let target = address.parse().expect("an address");
            while go() && TcpStream::connect_timeout(&target, Duration::from_millis(100)).is_err() {
                pause();
            }
            let mut listener = None;
            while go() && listener.is_none() {
                pause();
                listener = TcpListener::bind(address).ok();
            }
            let Some(listener) = listener.filter(|l| l.set_nonblocking(true).is_ok()) else { return };
            let start = Instant::now();
            while go() && start.elapsed() < Duration::from_secs(120) {
                match listener.accept() {
                    Ok((stream, _)) => {
                        let _ = Self::answer(stream);
                    }
                    Err(_) => pause(),
                }
            }
        });
        Self { stop, thread: Some(thread) }
    }

    fn answer(mut stream: TcpStream) -> std::io::Result<()> {
        stream.set_nonblocking(false)?;
        stream.set_read_timeout(Some(Duration::from_secs(1)))?;
        stream.set_write_timeout(Some(Duration::from_secs(1)))?;
        if !stream.read(&mut [0; 8192]).is_ok_and(|n| n > 0) {
            return Ok(());
        }
        // It cannot know whether the sign-in worked, so it does not say so.
        let page =
            "<!doctype html><meta charset=utf-8><meta name=color-scheme content='light dark'><title>Disk Space Monitor</title>\
            <body style='font:16px system-ui;max-width:32em;margin:15vh auto;padding:0 1em'><h1>Back to Disk Space Monitor</h1>\
            <p>You can close this page. The app shows whether the account is connected.</p>";
        let length = page.len();
        write!(stream, "HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nContent-Length: {length}\r\nCache-Control: no-store\r\nConnection: close\r\n\r\n{page}")
    }
}
impl Drop for LastPage {
    fn drop(&mut self) {
        self.stop.store(true, Relaxed);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

impl Rclone {
    /// It comes with the app and is next to it, under a name of its own.
    pub fn find(folder: &Path) -> Option<Self> {
        let app = std::env::current_exe().ok()?;
        let name = format!("disk-space-monitor-rclone{}", std::env::consts::EXE_SUFFIX);
        // The tests run from a folder somewhere below it.
        let depth = if cfg!(test) { usize::MAX } else { 1 };
        let program = app.ancestors().skip(1).take(depth).map(|f| f.join(&name)).find(|p| p.is_file())?;
        Some(Self { program, config: config(folder) })
    }

    fn run(&self, args: &[&str], limit: u64, cancel: &AtomicBool) -> Result<String, String> {
        self.output(args, limit, cancel).and_then(|o| if o.success { Ok(o.text) } else { Err(reason(&o.errors)) })
    }

    fn output(&self, args: &[&str], limit: u64, cancel: &AtomicBool) -> Result<process::Output, String> {
        process::run(&mut self.command(args), String::new(), Duration::from_secs(limit), cancel)
    }

    fn command(&self, args: &[&str]) -> Command {
        let mut command = Command::new(&self.program);
        command.args(args).arg("--config").arg(&self.config).args(["--ask-password=false", "--retries", "1"]);
        command
    }

    /// Opens the browser for the sign-in and waits for it. Returns the name of the new account.
    pub fn connect(
        &self,
        folder: &Path,
        service: &Service,
        key: Option<(&str, &str)>,
        files: bool,
        cancel: &AtomicBool,
    ) -> Result<String, String> {
        let before = accounts(folder);
        let remote = free_name(service, &before);
        let mut options: serde_json::Map<String, serde_json::Value> =
            service.options.iter().filter_map(|o| o.split_once('=')).map(|(k, v)| (k.into(), v.into())).collect();
        let built_in = google_key().filter(|_| service.own_key);
        if built_in.is_some() && !files {
            options.insert("scope".into(), SPACE_ONLY.into());
        }
        if let Some((id, secret)) = built_in.or(key) {
            options.insert("client_id".into(), id.into());
            options.insert("client_secret".into(), secret.into());
        }
        options.insert("config_is_local".into(), "true".into());
        let signed_in = self.sign_in(&remote, service.id, options.into(), cancel);
        let result = signed_in.and_then(|()| {
            if accounts(folder).iter().any(|a| a.remote == remote && a.token.is_empty()) {
                return Err("The sign-in was not finished.".into());
            }
            let user = self.complete(folder, &remote)?;
            if let Some(u) = user.filter(|u| before.iter().any(|a| a.service.id == service.id && a.user.as_ref() == Some(u))) {
                return Err(format!(
                    "{u} is already connected. Your browser is still signed in with that account: sign out there first."
                ));
            }
            match self.space(&remote, "") {
                // An account without a limit is connected all the same.
                Err(e) if e != NO_LIMIT => Err(e),
                _ => Ok(()),
            }
        });
        if let Err(e) = result {
            let _ = self.disconnect(&remote);
            return Err(e);
        }
        Ok(remote)
    }

    /// Signs in to MEGA with a password. rclone gets it only this once, outside its settings file, and
    /// goes on with the session it keeps there. Returns the name of the new account.
    pub fn connect_mega(
        &self,
        folder: &Path,
        (user, password, code): (&str, &str, &str),
        cancel: &AtomicBool,
    ) -> Result<String, String> {
        // The address goes into a file with one setting per line.
        if user.is_empty() || password.is_empty() || user.contains(char::is_control) {
            return Err(REFUSED.into());
        }
        let before = accounts(folder);
        let service = service(MEGA)?;
        if before.iter().any(|a| a.service.id == MEGA && a.user.as_ref().is_some_and(|u| u.eq_ignore_ascii_case(user))) {
            return Err(format!("{user} is already connected."));
        }
        // rclone wants it in this form. Not as an argument: other programs can see those.
        let mut command = Command::new(&self.program);
        command.args(["obscure", "-"]);
        let hidden = process::run(&mut command, password.into(), Duration::from_secs(20), cancel)?;
        if !hidden.success {
            return Err(reason(&hidden.errors));
        }
        let remote = free_name(service, &before);
        let (login, description) = (format!("user={user}"), format!("description={user}"));
        self.run(&["config", "create", &remote, MEGA, &login, &description, "--non-interactive"], 20, cancel)?;
        let mut command = self.command(&["about", &format!("{remote}:"), "--json"]);
        command.env("RCLONE_MEGA_PASS", hidden.text.trim()).env("RCLONE_MEGA_2FA", code);
        let result = process::run(&mut command, String::new(), Duration::from_secs(120), cancel).and_then(|o| {
            if !o.success {
                let refused = o.errors.contains("couldn't login") && ["not found", "factor"].iter().any(|r| o.errors.contains(r));
                return Err(if refused { REFUSED.into() } else { reason(&o.errors) });
            }
            if accounts(folder).iter().any(|a| a.remote == remote && a.token.is_empty()) {
                return Err("The sign-in was not finished.".into());
            }
            match parse(&o.text, "") {
                Err(e) if e != NO_LIMIT => Err(e),
                _ => Ok(()),
            }
        });
        if let Err(e) = result {
            let _ = self.disconnect(&remote);
            return Err(e);
        }
        Ok(remote)
    }

    /// Storage of which the user has the keys: S3, Azure Blob or WebDAV. `values` are the settings of rclone;
    /// `inside` is the bucket or container, and maybe a folder in it. Returns the name of the new account.
    pub fn connect_storage(
        &self,
        folder: &Path,
        service: &Service,
        values: &[(String, String)],
        inside: &str,
        cancel: &AtomicBool,
    ) -> Result<String, String> {
        let (options, title) = storage(service.id, values, inside)?;
        let before = accounts(folder);
        if before.iter().any(|a| a.service.id == service.id && a.user.as_ref() == Some(&title)) {
            return Err(format!("{title} is already connected."));
        }
        let remote = free_name(service, &before);
        let result = self.create(&remote, service.id, options.into(), cancel).and_then(|()| {
            let account = accounts(folder).into_iter().find(|a| a.remote == remote).ok_or("Unknown account.")?;
            // The first level only, to see whether the keys and the address are right.
            self.run(&["lsf", &account.path(""), "--max-depth", "1", "--contimeout", "15s"], 90, cancel).map(|_| ())
        });
        if let Err(e) = result {
            let _ = self.disconnect(&remote);
            let refused =
                ["401", "403", "Unauthorized", "Forbidden", "AuthenticationFailed", "InvalidAccessKey", "SignatureDoes"];
            return Err(if refused.iter().any(|r| e.contains(r)) {
                "The server does not accept these keys, or not for this folder.".into()
            } else {
                e
            });
        }
        Ok(remote)
    }

    /// Deletes a file, or a folder with everything in it. Only for storage.
    pub fn delete(&self, account: &Account, path: &str, folder: bool) -> Result<(), String> {
        if !account.service.storage || path.trim_matches('/').is_empty() {
            return Err("protected".into());
        }
        let what = if folder { "purge" } else { "deletefile" };
        self.run(&[what, &account.path(path)], 900, &AtomicBool::new(false)).map(|_| ())
    }

    /// Stops after the sign-in, without choosing a drive: a OneDrive account can have hidden
    /// ones, and rclone would take the first, fail and try again without end. `complete` does that.
    fn sign_in(&self, remote: &str, kind: &str, parameters: serde_json::Value, cancel: &AtomicBool) -> Result<(), String> {
        // Frees the address, if the last sign-in was just now.
        LAST.lock().unwrap_or_else(PoisonError::into_inner).take();
        let last_page = LastPage::start(LAST_PAGE);
        self.create(remote, kind, parameters, cancel)?;
        *LAST.lock().unwrap_or_else(PoisonError::into_inner) = Some(last_page);
        Ok(())
    }

    /// Not with arguments: other programs on this computer can see those.
    fn create(&self, remote: &str, kind: &str, parameters: serde_json::Value, cancel: &AtomicBool) -> Result<(), String> {
        let port = TcpListener::bind("127.0.0.1:0").and_then(|l| l.local_addr()).map_err(|e| e.to_string())?.port();
        // Only for us: other programs on this computer do not know the password.
        let password: String = (0..4).map(|i| format!("{:016x}", RandomState::new().hash_one(i))).collect();
        let mut command = Command::new(&self.program);
        command
            .args(["rcd", "--rc-addr", &format!("127.0.0.1:{port}"), "--ask-password=false", "--config"])
            .arg(&self.config)
            .env("RCLONE_RC_USER", "app")
            .env("RCLONE_RC_PASS", &password)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        process::hide(&mut command);
        let server = Stop(command.spawn().map_err(|e| format!("rclone could not start: {e}"))?);
        process::tie(&server.0);

        let question = serde_json::json!({
            "name": remote, "type": kind, "parameters": parameters, "opt": { "nonInteractive": true, "obscure": true }
        });
        let (send, receive) = mpsc::channel();
        std::thread::spawn(move || {
            let _ = send.send(ask_rclone(port, &password, &question));
        });
        let start = Instant::now();
        loop {
            match receive.recv_timeout(Duration::from_millis(200)) {
                Ok(result) => return result,
                Err(mpsc::RecvTimeoutError::Disconnected) => return Err("rclone gave no answer.".into()),
                Err(mpsc::RecvTimeoutError::Timeout) if cancel.load(Relaxed) => return Err("Cancelled.".into()),
                Err(mpsc::RecvTimeoutError::Timeout) if start.elapsed() > Duration::from_secs(300) => {
                    return Err("The sign-in took too long.".into());
                }
                Err(mpsc::RecvTimeoutError::Timeout) => {}
            }
        }
    }

    /// Finds out whose account this is, and for OneDrive which drive, and remembers it.
    pub fn complete(&self, folder: &Path, remote: &str) -> Result<Option<String>, String> {
        let Some(account) = accounts(folder).into_iter().find(|a| a.remote == remote) else { return Ok(None) };
        let answer = match ask(&account) {
            Ok(answer) => answer,
            // Only the name is missing: that can wait.
            Err(_) if account.ready => return Ok(None),
            Err(e) => return Err(e),
        };
        let user = find_user(&answer);
        let mut settings: Vec<String> = user.iter().map(|u| format!("description={u}")).collect();
        if !account.ready {
            let (Some(id), Some(kind)) = (answer["id"].as_str(), answer["driveType"].as_str()) else {
                return Err("This account has no OneDrive.".into());
            };
            settings.extend([format!("drive_id={id}"), format!("drive_type={kind}")]);
        }
        let mut args = vec!["config", "update", remote];
        args.extend(settings.iter().map(String::as_str));
        // Without these rclone would ask to sign in, and to choose a drive.
        args.extend(["config_refresh_token=false", "--non-interactive"]);
        self.run(&args, 20, &AtomicBool::new(false))?;
        Ok(user)
    }

    pub fn disconnect(&self, remote: &str) -> Result<(), String> {
        self.run(&["config", "delete", remote], 20, &AtomicBool::new(false)).map(|_| ())
    }

    /// Every file: a line of JSON for each. A folder that is locked, such as the Personal Vault
    /// of OneDrive, is left out; any other error means that the list is not complete.
    pub fn list(&self, account: &Account, cancel: &AtomicBool) -> Result<String, String> {
        let path = account.path("");
        let output = self.output(&["lsjson", &path, "-R", "--files-only", "--no-mimetype", "--fast-list"], 900, cancel)?;
        if output.success || only_locked(&output.errors) {
            return Ok(output.text);
        }
        Err(reason(&output.errors))
    }

    pub fn space(&self, remote: &str, title: &str) -> Result<Disk, String> {
        let path = format!("{remote}:");
        // By itself rclone waits a minute for one connection: then there would be no time for a second attempt.
        let args = ["about", &path, "--json", "--contimeout", "10s", "--timeout", "20s", "--low-level-retries", "3"];
        let output = self.output(&args, 60, &AtomicBool::new(false))?;
        if output.success {
            return parse(&output.text, title);
        }
        // S3 and Azure only count what is stored.
        Err(if output.errors.contains("support about") { NO_LIMIT.into() } else { reason(&output.errors) })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_space() {
        let disk = parse(r#"{"total":16106127360,"used":1073741824,"free":15032385536}"#, "Google Drive").unwrap();
        assert_eq!((disk.total, disk.free), (15.0, 14.0));
        assert_eq!(parse(r#"{"total":2147483648,"used":1073741824}"#, "Dropbox").unwrap().free, 1.0);
        assert_eq!(parse(r#"{"total":1073741824,"used":2147483648}"#, "Dropbox").unwrap().free, 0.0);
        assert!(parse(r#"{"used":5}"#, "Google Drive").is_err());
        assert!(parse("oops", "Dropbox").is_err());
        assert_eq!(limits(&disk, 10.0).warn, 1.5);
        assert!(limits(&disk, 10.0).validate().is_ok());
    }

    #[test]
    fn knows_when_access_is_refused() {
        assert!(refused("rclone: couldn't fetch token: invalid_grant: maybe token expired?"));
        assert!(refused("rclone: Failed to about: expired_access_token/"));
        assert!(!refused("This took too long."));
        assert!(!refused("rclone: couldn't fetch token - maybe it has expired?: dial tcp: i/o timeout"));
    }

    #[test]
    fn reads_the_accounts() {
        let text = "[dropbox]\ntype = dropbox\ntoken = {\"access_token\":\"a=b\"}\ndescription = a@example.org\n\n[other]\ntype = local\n\n[dropbox-2]\ntype = dropbox\n\n[onedrive]\ntype = onedrive\ndescription = b\n\n[drive]\ntype = drive\nscope = drive.file\ndescription = c\n";
        let accounts = read(text);
        assert_eq!(
            accounts.iter().map(Account::title).collect::<Vec<_>>(),
            ["Dropbox a@example.org", "Dropbox dropbox-2", "OneDrive b", "Google Drive c"]
        );
        assert_eq!(accounts.iter().map(Account::incomplete).collect::<Vec<_>>(), [false, true, true, false]);
        assert_eq!(accounts.iter().map(|a| a.lists).collect::<Vec<_>>(), [true, true, true, false]);
        assert_eq!(accounts[0].token, "{\"access_token\":\"a=b\"}");
        assert_eq!(free_name(&SERVICES[0], &accounts), "dropbox-3");
        assert_eq!(free_name(&SERVICES[1], &accounts), "drive-2");
        assert!(read("").is_empty());
        let europe = read("[pcloud]\ntype = pcloud\nhostname = eapi.pcloud.com\ntoken = {\"access_token\":\"a\"}\n\n[yandex]\ntype = yandex\ntoken = {\"access_token\":\"b\"}\n");
        assert_eq!(europe[0].host.as_deref(), Some("eapi.pcloud.com"));
        assert_eq!(europe.iter().map(|a| bearer(a).unwrap()).collect::<Vec<_>>(), ["Bearer a", "OAuth b"]);
    }

    #[test]
    fn makes_storage() {
        let own = |v: &[(&str, &str)]| v.iter().map(|(a, b)| (a.to_string(), b.to_string())).collect::<Vec<_>>();
        let (o, title) =
            storage("s3", &own(&[("endpoint", "https://s3.example.org/"), ("access_key_id", "a")]), "/photos/2020/").unwrap();
        assert_eq!(
            (title.as_str(), o["provider"].as_str(), o[ROOT].as_str()),
            ("s3.example.org/photos/2020", Some("Other"), Some("photos/2020"))
        );
        assert!(!o.contains_key("session_token"));
        let (o, _) = storage("azureblob", &own(&[("account", "me"), ("secret", "?sv=1&sig=x")]), "box").unwrap();
        assert_eq!(o["sas_url"], "https://me.blob.core.windows.net/box?sv=1&sig=x");
        assert!(storage("webdav", &own(&[("url", "ftp://x")]), "").is_err());
        assert!(storage("s3", &own(&[("region", "a\nb = c")]), "").is_err());
        let account = read("[s3]\ntype = s3\ndsm_folder = photos/2020\ndescription = x\n").remove(0);
        assert_eq!((account.path(""), account.path("/a/b")), ("s3:photos/2020".into(), "s3:photos/2020/a/b".into()));
    }

    /// Two servers of rclone itself, on this computer only.
    #[test]
    #[ignore = "needs rclone"]
    fn uses_storage() {
        let base = std::env::temp_dir().join(format!("disk-space-monitor-storage-{}", std::process::id()));
        let (own, files) = (base.join("own"), base.join("files"));
        fs::create_dir_all(&own).unwrap();
        let rclone = Rclone::find(&own).expect("rclone");
        let cancel = AtomicBool::new(false);
        for (id, start) in
            [("webdav", vec!["--user", "me", "--pass", "mysecretkey"]), ("s3", vec!["--auth-key", "myaccess,mysecretkey"])]
        {
            fs::create_dir_all(files.join("box/in side")).unwrap();
            fs::write(files.join("box/a.txt"), "12345").unwrap();
            fs::write(files.join("box/in side/b &.txt"), "123").unwrap();
            fs::write(files.join("other.txt"), "1").unwrap();
            let port = TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
            let address = format!("127.0.0.1:{port}");
            let mut server = Command::new(&rclone.program);
            server.args(["serve", id]).arg(&files).args(["--addr", &address]).args(start);
            process::hide(server.stdout(Stdio::null()).stderr(Stdio::null()));
            let _server = Stop(server.spawn().unwrap());
            for _ in 0..100 {
                if TcpStream::connect(&address).is_ok() {
                    break;
                }
                std::thread::sleep(Duration::from_millis(100));
            }
            let url = format!("http://{address}");
            let values = |password: &str| {
                let v = match id {
                    "s3" => [("endpoint", url.as_str()), ("access_key_id", "myaccess"), ("secret_access_key", password)],
                    _ => [("url", url.as_str()), ("user", "me"), ("pass", password)],
                };
                v.map(|(a, b)| (a.to_string(), b.to_string()))
            };
            let service = service(id).unwrap();
            assert!(rclone.connect_storage(&own, service, &values("wrong"), "box", &cancel).is_err(), "{id}");
            assert!(accounts(&own).iter().all(|a| a.service.id != id), "{id}: a wrong password leaves nothing");
            let remote = rclone.connect_storage(&own, service, &values("mysecretkey"), "box", &cancel).unwrap();
            let account = accounts(&own).into_iter().find(|a| a.remote == remote).unwrap();
            assert_eq!(account.title(), format!("{} {address}/box", service.name));
            assert!(rclone.connect_storage(&own, service, &values("mysecretkey"), "box", &cancel).is_err(), "{id} twice");
            println!("{id}: {:?}", rclone.space(&remote, "x").map(|d| d.total));
            let list = || rclone.list(&account, &cancel).unwrap();
            assert!(list().contains("\"in side/b ") && !list().contains("other.txt"), "{id}: {}", list());
            rclone.delete(&account, "/a.txt", false).unwrap();
            rclone.delete(&account, "/in side", true).unwrap();
            assert!(!list().contains("txt"), "{id}: {}", list());
            assert!(rclone.delete(&account, "/", true).is_err());
            assert!(files.join("other.txt").exists());
            rclone.disconnect(&remote).unwrap();
        }
        fs::remove_dir_all(base).unwrap();
    }

    #[test]
    fn tells_a_locked_folder_from_a_failure() {
        let locked = "2026/12/28 00:16:07 ERROR : Vault: error listing: couldn't list files: invalidRequest: invalidResourceId: x\n2026/12/28 00:16:10 NOTICE: Failed to lsjson with 2 errors";
        assert!(only_locked(locked));
        assert!(!only_locked(&format!("{locked}\n2026/12/28 00:16:11 ERROR : A: error listing: connection reset")));
        assert!(!only_locked("2026/12/28 00:16:10 CRITICAL: Failed to create file system"));
    }

    #[test]
    fn shows_the_last_page_again() {
        const ADDRESS: &str = "127.0.0.1:53683";
        let rclone = TcpListener::bind(ADDRESS).unwrap();
        let page = LastPage::start(ADDRESS);
        // It noticed that the address is in use; now rclone is done.
        rclone.accept().unwrap();
        drop(rclone);
        for _ in 0..2 {
            // Until the page has taken over the address, Linux and macOS refuse at once; Windows tries again by itself.
            let start = Instant::now();
            let mut browser = loop {
                match TcpStream::connect_timeout(&ADDRESS.parse().unwrap(), Duration::from_secs(5)) {
                    Ok(stream) => break stream,
                    Err(e) => assert!(start.elapsed() < Duration::from_secs(5), "{e}"),
                }
                std::thread::sleep(Duration::from_millis(10));
            };
            browser.write_all(b"GET /?code=x HTTP/1.1\r\n\r\n").unwrap();
            let mut text = String::new();
            browser.read_to_string(&mut text).unwrap();
            assert!(text.starts_with("HTTP/1.1 200") && text.contains("close this page"));
        }
        // The next sign-in gets the address.
        drop(page);
        TcpListener::bind(ADDRESS).unwrap();
    }

    /// Asks MEGA itself, with an account that does not exist: cargo test -- --ignored
    #[test]
    #[ignore = "asks MEGA over the internet"]
    fn mega_refuses_an_unknown_account() {
        let folder = std::env::temp_dir().join(format!("disk-space-monitor-mega-{}", std::process::id()));
        fs::create_dir_all(&folder).unwrap();
        let rclone = Rclone::find(&folder).unwrap();
        let login = ("nobody@example.org", "no password", "");
        assert_eq!(rclone.connect_mega(&folder, login, &AtomicBool::new(false)).unwrap_err(), REFUSED);
        assert!(accounts(&folder).is_empty());
        fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn reads_a_mega_session() {
        let text = "[mega]\ntype = mega\nuser = a@example.org\ndescription = a@example.org\nsession_id = s\nmaster_key = k\n";
        let accounts = read(text);
        assert_eq!((accounts[0].title().as_str(), accounts[0].token.as_str()), ("MEGA a@example.org", "s"));
        assert!(!accounts[0].incomplete());
    }

    #[test]
    fn finds_the_user() {
        let find = |text| find_user(&serde_json::from_str(text).unwrap());
        let dropbox = r#"{"name":{"display_name":"A"},"email":"a@example.org"}"#;
        assert_eq!(find(dropbox).as_deref(), Some("a@example.org"));
        let onedrive = r#"{"id":"1","owner":{"user":{"email":"","displayName":"A\nB"}}}"#;
        assert_eq!(find(onedrive).as_deref(), Some("A B"));
        assert_eq!(find(r#"{"type":"user","name":"A","login":"a@example.org"}"#).as_deref(), Some("a@example.org"));
        assert_eq!(find(r#"{"result":0,"email":"a@example.org","quota":1}"#).as_deref(), Some("a@example.org"));
        assert_eq!(find(r#"{"user":{"login":"a","display_name":"B"}}"#).as_deref(), Some("a"));
        assert_eq!(find("{}"), None);
    }

    /// Uses rclone with this computer's own disk: cargo test -- --ignored
    #[test]
    #[ignore = "reads the disk of this computer"]
    fn asks_rclone() {
        let folder = std::env::temp_dir().join(format!("disk-space-monitor-cloud-{}", std::process::id()));
        fs::create_dir_all(&folder).unwrap();
        let rclone = Rclone::find(&folder).unwrap();
        let local = Service { id: "local", name: "Test", options: &[], own_key: false, can_delete: false, storage: false };
        let remote = rclone.connect(&folder, &local, None, false, &AtomicBool::new(false)).unwrap();
        assert_eq!(remote, "local");
        assert!(rclone.space(&remote, "Test").unwrap().total > 1.0);
        rclone.disconnect(&remote).unwrap();
        assert!(rclone.space(&remote, "Test").unwrap_err().starts_with("rclone: "));
        // With its port taken, rclone stops before it opens the browser.
        let _taken = TcpListener::bind("127.0.0.1:53682").unwrap();
        for service in SERVICES.iter().filter(|s| s.id != MEGA) {
            let error = rclone
                .connect(&folder, service, service.own_key.then_some(("id", "secret")), false, &AtomicBool::new(false))
                .unwrap_err();
            assert!(error.contains("53682"), "{error}");
            assert!(accounts(&folder).is_empty());
        }
        fs::remove_dir_all(folder).unwrap();
    }
}
