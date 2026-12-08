//! Runs a sidecar without a shell, streams its output line by line,
//! cancels it cooperatively.
//!
//! - Arguments are passed as a vector (`Command::args`): never through a
//!   shell, so URLs or paths cannot inject commands.
//! - Windows: `CREATE_NO_WINDOW` (no console flashing in the GUI app) and a
//!   Job Object with `KILL_ON_JOB_CLOSE`, so cancelling (or the app exiting)
//!   kills the whole tree (PyInstaller `yt-dlp.exe` re-spawns itself and
//!   starts ffmpeg / Deno).
//! - Unix: the sidecar leads its own process group, killed as a whole.

use std::ffi::{OsStr, OsString};
use std::io::{BufRead, BufReader, Read};
use std::path::Path;
use std::process::{Child, Command, ExitStatus, Stdio};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::thread;
use std::time::Duration;

use ta_models::download::CancelToken;

use crate::error::MediaError;

/// Which pipe a line came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Stream {
    Stdout,
    Stderr,
}

const TAIL_LINES: usize = 20;

/// Outcome of a finished process.
#[derive(Debug)]
pub(crate) struct Finished {
    pub status: ExitStatus,
    /// Last stderr lines, for error messages.
    pub stderr_tail: Vec<String>,
}

impl Finished {
    /// `Ok` on exit code 0, otherwise [`MediaError::ProcessFailed`].
    pub fn check(self, program: &Path) -> Result<Self, MediaError> {
        if self.status.success() {
            Ok(self)
        } else {
            Err(MediaError::ProcessFailed {
                program: program_name(program),
                code: self.status.code(),
                stderr_tail: self.stderr_tail.join("\n"),
            })
        }
    }
}

pub(crate) fn program_name(program: &Path) -> String {
    program
        .file_name()
        .unwrap_or(program.as_os_str())
        .to_string_lossy()
        .into_owned()
}

/// Runs `program args...`, calling `on_line` for every stdout / stderr line
/// (split on `\n` and `\r`, lossy UTF-8) on the calling thread.
pub(crate) fn run(
    program: &Path,
    args: &[OsString],
    envs: &[(OsString, OsString)],
    cancel: &CancelToken,
    on_line: &mut dyn FnMut(Stream, &str),
) -> Result<Finished, MediaError> {
    if cancel.is_cancelled() {
        return Err(MediaError::Cancelled);
    }
    let mut cmd = Command::new(program);
    cmd.args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    cmd.envs(envs.iter().map(|(k, v)| (k, v)));
    tree::prepare(&mut cmd);
    let mut child = spawn(&mut cmd).map_err(|source| MediaError::Spawn {
        program: program_name(program),
        source,
    })?;
    let tree = tree::attach(&child);

    let (tx, rx) = mpsc::channel::<(Stream, String)>();
    if let Some(out) = child.stdout.take() {
        pump(out, Stream::Stdout, tx.clone());
    }
    if let Some(err) = child.stderr.take() {
        pump(err, Stream::Stderr, tx.clone());
    }
    drop(tx);

    let mut tail: Vec<String> = Vec::new();
    loop {
        match rx.recv_timeout(Duration::from_millis(50)) {
            Ok((stream, line)) => {
                if stream == Stream::Stderr && !line.trim().is_empty() {
                    if tail.len() == TAIL_LINES {
                        tail.remove(0);
                    }
                    tail.push(line.clone());
                }
                on_line(stream, &line);
                if cancel.is_cancelled() {
                    return Err(kill(&mut child, &tree));
                }
            }
            Err(RecvTimeoutError::Timeout) => {
                if cancel.is_cancelled() {
                    return Err(kill(&mut child, &tree));
                }
            }
            Err(RecvTimeoutError::Disconnected) => break,
        }
    }
    let status = child.wait().map_err(|source| MediaError::Spawn {
        program: program_name(program),
        source,
    })?;
    if cancel.is_cancelled() {
        return Err(MediaError::Cancelled);
    }
    Ok(Finished {
        status,
        stderr_tail: tail,
    })
}

/// Runs a short command and returns its stdout (e.g. `--version`).
pub(crate) fn capture(program: &Path, args: &[&str]) -> Result<String, MediaError> {
    let args: Vec<OsString> = args.iter().map(OsString::from).collect();
    let mut out = String::new();
    run(program, &args, &[], &CancelToken::new(), &mut |s, l| {
        if s == Stream::Stdout {
            out.push_str(l);
            out.push('\n');
        }
    })?
    .check(program)?;
    Ok(out)
}

/// `Command::spawn`, retried briefly on `ETXTBSY` (Linux): an executable
/// just written (sidecar install) can still be open in a child another thread
/// is forking at the same moment.
fn spawn(cmd: &mut Command) -> std::io::Result<Child> {
    let mut tries = 0;
    loop {
        match cmd.spawn() {
            Err(e) if is_text_busy(&e) && tries < 10 => {
                tries += 1;
                thread::sleep(Duration::from_millis(20));
            }
            other => return other,
        }
    }
}

#[cfg(unix)]
fn is_text_busy(e: &std::io::Error) -> bool {
    e.raw_os_error() == Some(libc::ETXTBSY)
}

#[cfg(not(unix))]
fn is_text_busy(_: &std::io::Error) -> bool {
    false
}

fn kill(child: &mut Child, tree: &tree::Tree) -> MediaError {
    tree.kill(child);
    let _ = child.kill();
    let _ = child.wait();
    MediaError::Cancelled
}

fn pump(stream: impl Read + Send + 'static, which: Stream, tx: mpsc::Sender<(Stream, String)>) {
    thread::spawn(move || {
        let mut reader = BufReader::new(stream);
        let mut buf = Vec::new();
        loop {
            buf.clear();
            match reader.read_until(b'\n', &mut buf) {
                Ok(0) | Err(_) => break,
                Ok(_) => {
                    for part in buf.split(|b| *b == b'\n' || *b == b'\r') {
                        if part.is_empty() {
                            continue;
                        }
                        let line = String::from_utf8_lossy(part).into_owned();
                        if tx.send((which, line)).is_err() {
                            return;
                        }
                    }
                }
            }
        }
    });
}

/// `OsString` arguments from mixed string / path pieces.
pub(crate) fn args<I, S>(items: I) -> Vec<OsString>
where
    I: IntoIterator<Item = S>,
    S: AsRef<OsStr>,
{
    items.into_iter().map(|s| s.as_ref().to_owned()).collect()
}

#[cfg(windows)]
mod tree {
    use std::os::windows::io::AsRawHandle;
    use std::os::windows::process::CommandExt;
    use std::process::{Child, Command};

    use windows_sys::Win32::Foundation::{CloseHandle, HANDLE};
    use windows_sys::Win32::System::JobObjects::{
        AssignProcessToJobObject, CreateJobObjectW, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
        JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JobObjectExtendedLimitInformation,
        SetInformationJobObject, TerminateJobObject,
    };

    const CREATE_NO_WINDOW: u32 = 0x0800_0000;

    pub fn prepare(cmd: &mut Command) {
        cmd.creation_flags(CREATE_NO_WINDOW);
    }

    /// Job Object holding the sidecar and its children.
    pub struct Tree(Option<HANDLE>);

    // SAFETY: a job handle is a kernel handle usable from any thread.
    unsafe impl Send for Tree {}

    pub fn attach(child: &Child) -> Tree {
        // SAFETY: null security attributes and name are allowed.
        let job = unsafe { CreateJobObjectW(std::ptr::null(), std::ptr::null()) };
        if job.is_null() {
            return Tree(None);
        }
        // SAFETY: plain-old-data struct, all-zero is a valid value.
        let mut info: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = unsafe { std::mem::zeroed() };
        info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
        // SAFETY: `info` lives for the call and the size matches its type;
        // both handles are valid (the child handle is owned by `child`).
        let ok = unsafe {
            SetInformationJobObject(
                job,
                JobObjectExtendedLimitInformation,
                std::ptr::from_ref(&info).cast(),
                std::mem::size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
            ) != 0
                && AssignProcessToJobObject(job, child.as_raw_handle() as HANDLE) != 0
        };
        if !ok {
            // SAFETY: closing the handle we just created.
            unsafe {
                CloseHandle(job);
            }
            return Tree(None);
        }
        Tree(Some(job))
    }

    impl Tree {
        pub fn kill(&self, _child: &mut Child) {
            if let Some(job) = self.0 {
                // SAFETY: `job` is a valid job handle owned by `self`.
                unsafe {
                    TerminateJobObject(job, 1);
                }
            }
        }
    }

    impl Drop for Tree {
        fn drop(&mut self) {
            if let Some(job) = self.0.take() {
                // SAFETY: closed once; KILL_ON_JOB_CLOSE ends any survivor.
                unsafe {
                    CloseHandle(job);
                }
            }
        }
    }
}

#[cfg(unix)]
mod tree {
    use std::os::unix::process::CommandExt;
    use std::process::{Child, Command};

    pub fn prepare(cmd: &mut Command) {
        // New process group led by the sidecar.
        cmd.process_group(0);
    }

    pub struct Tree;

    pub fn attach(_child: &Child) -> Tree {
        Tree
    }

    impl Tree {
        pub fn kill(&self, child: &mut Child) {
            if matches!(child.try_wait(), Ok(None))
                && let Ok(pid) = i32::try_from(child.id())
            {
                // SAFETY: plain syscall; the child is not reaped yet, so its
                // pid (= process group id) cannot have been reused.
                unsafe {
                    libc::kill(-pid, libc::SIGKILL);
                }
            }
        }
    }
}

#[cfg(not(any(unix, windows)))]
mod tree {
    use std::process::{Child, Command};

    pub fn prepare(_cmd: &mut Command) {}

    pub struct Tree;

    pub fn attach(_child: &Child) -> Tree {
        Tree
    }

    impl Tree {
        pub fn kill(&self, _child: &mut Child) {}
    }
}
