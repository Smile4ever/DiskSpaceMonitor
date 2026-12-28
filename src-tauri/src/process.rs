//! Runs another program without a window, with a time limit and a way to cancel.
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::time::{Duration, Instant};

pub struct Output {
    pub success: bool,
    pub text: String,
    pub errors: String,
}

fn collect(mut from: impl Read + Send + 'static) -> std::thread::JoinHandle<String> {
    std::thread::spawn(move || {
        let mut bytes = Vec::new();
        let _ = from.read_to_end(&mut bytes);
        String::from_utf8_lossy(&bytes).into_owned()
    })
}

/// Without a console window on Windows.
pub fn hide(command: &mut Command) {
    #[cfg(windows)]
    {
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        std::os::windows::process::CommandExt::creation_flags(command, CREATE_NO_WINDOW);
    }
    #[cfg(not(windows))]
    let _ = command;
}

/// Lets Windows stop a program when the app stops, however that happens. Otherwise it could go on for minutes,
/// and an update could not replace it.
pub fn tie(child: &std::process::Child) {
    #[cfg(windows)]
    {
        use std::os::windows::io::AsRawHandle;
        use std::sync::OnceLock;
        use windows::Win32::Foundation::HANDLE;
        use windows::Win32::System::JobObjects::{
            AssignProcessToJobObject, CreateJobObjectW, JobObjectExtendedLimitInformation, SetInformationJobObject,
            JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
        };
        // Closed by Windows when the app is gone.
        static JOB: OnceLock<Option<isize>> = OnceLock::new();
        let job = JOB.get_or_init(|| {
            let mut limits = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
            limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
            let size = std::mem::size_of_val(&limits) as u32;
            // SAFETY: the limits outlive the call, and are passed with their size.
            unsafe {
                let job = CreateJobObjectW(None, None).ok()?;
                SetInformationJobObject(job, JobObjectExtendedLimitInformation, (&raw const limits).cast(), size).ok()?;
                Some(job.0 as isize)
            }
        });
        if let Some(job) = job {
            // SAFETY: both handles are open.
            let _ = unsafe { AssignProcessToJobObject(HANDLE(*job as _), HANDLE(child.as_raw_handle())) };
        }
    }
    #[cfg(not(windows))]
    let _ = child;
}

pub fn run(command: &mut Command, input: String, limit: Duration, cancel: &AtomicBool) -> Result<Output, String> {
    command.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped());
    hide(command);
    let name = command.get_program().to_string_lossy().into_owned();
    let mut child = command.spawn().map_err(|e| format!("{name} could not start: {e}"))?;
    tie(&child);
    let mut stdin = child.stdin.take().expect("piped");
    std::thread::spawn(move || stdin.write_all(input.as_bytes()));
    let text = collect(child.stdout.take().expect("piped"));
    let errors = collect(child.stderr.take().expect("piped"));
    let start = Instant::now();
    let status = loop {
        if let Some(status) = child.try_wait().map_err(|e| e.to_string())? {
            break status;
        }
        let stop = if cancel.load(Relaxed) {
            Some("Cancelled.")
        } else if start.elapsed() > limit {
            Some("This took too long.")
        } else {
            None
        };
        if let Some(reason) = stop {
            let _ = child.kill();
            let _ = child.wait();
            return Err(reason.into());
        }
        std::thread::sleep(Duration::from_millis(100));
    };
    Ok(Output { success: status.success(), text: text.join().unwrap_or_default(), errors: errors.join().unwrap_or_default() })
}

/// Looks in `first`, then in the PATH. A program started from the desktop does not
/// always get the PATH of a terminal, hence the usual folders at the end.
pub fn find(names: &[&str], first: Vec<PathBuf>) -> Option<PathBuf> {
    let mut folders = first;
    folders.extend(std::env::var_os("PATH").iter().flat_map(std::env::split_paths));
    folders.extend(["/opt/homebrew/bin", "/usr/local/bin"].map(PathBuf::from));
    folders
        .iter()
        .filter(|f: &&PathBuf| f.is_absolute())
        .flat_map(|f| names.iter().map(move |n| Path::join(f, n)))
        .find(|p| p.is_file())
}
