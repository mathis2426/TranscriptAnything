//! llama-server sidecar (ADR-006): command line from a placement plan
//! (doc 07), random loopback port, start, wait for `/health`, clean stop.
//!
//! The child is killed when [`LlamaServer`] is dropped. If the app crashes:
//! - Windows: the child belongs to a Job Object with
//!   `JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE`, so the OS kills it when our last
//!   handle closes (process exit, crash included);
//! - Linux: `PR_SET_PDEATHSIG(SIGKILL)`, set from a keeper thread that lives
//!   as long as the server (the signal follows the spawning *thread*);
//! - macOS: no OS mechanism is wired yet; a crash may leave an orphan
//!   llama-server (it only listens on 127.0.0.1 and requires the API key).

use std::collections::VecDeque;
use std::ffi::OsString;
use std::io::{BufRead, BufReader, Read};
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitStatus, Stdio};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use ta_core::{Error, Result};

use crate::client::{ClientConfig, Health, OpenAiCompatClient, check_health, health_agent};

/// Where the model weights live (doc 07, §1 and §4).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Placement {
    /// Every layer in VRAM.
    Gpu,
    /// The first `gpu_layers` layers in VRAM, the rest in RAM (`-ngl N`).
    Hybrid { gpu_layers: u32 },
    /// Everything in RAM, CPU inference.
    Cpu,
    /// CPU inference with weights memory-mapped from the SSD and paged in on
    /// demand, for models larger than the RAM. Deferred jobs only.
    CpuMmap,
}

impl Placement {
    /// Parses `gpu`, `hybrid:N`, `cpu` or `mmap` (CLI and lab syntax).
    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "gpu" => Some(Placement::Gpu),
            "cpu" => Some(Placement::Cpu),
            "mmap" | "cpu-mmap" => Some(Placement::CpuMmap),
            _ => s
                .strip_prefix("hybrid:")
                .and_then(|n| n.parse().ok())
                .map(|gpu_layers| Placement::Hybrid { gpu_layers }),
        }
    }
}

/// Mixture-of-Experts offload: expert weights in RAM, the rest per
/// [`Placement`] (typically `Gpu`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum MoeOffload {
    #[default]
    None,
    /// All expert weights in RAM (`--cpu-moe`).
    AllExperts,
    /// Expert weights of the first N layers in RAM (`--n-cpu-moe N`).
    FirstLayers(u32),
}

/// Model loading mode override.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum LoadMode {
    /// llama.cpp default (memory-mapped).
    #[default]
    Auto,
    /// Read the file into memory (`-lm none` / `--no-mmap`).
    NoMmap,
    /// Lock weights in RAM (`-lm mlock` / `--mlock`).
    Mlock,
}

/// Command-line dialect of the llama-server binary. Recent builds replaced
/// `--no-mmap`/`--mlock` with `--load-mode`; [`ServerCli::detect`] reads
/// `--help` to pick the right one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ServerCli {
    /// `-lm/--load-mode` is available (else legacy `--no-mmap`/`--mlock`).
    pub load_mode_flag: bool,
    /// `--no-webui` is available.
    pub no_webui_flag: bool,
}

impl ServerCli {
    pub const MODERN: ServerCli = ServerCli {
        load_mode_flag: true,
        no_webui_flag: true,
    };
    pub const LEGACY: ServerCli = ServerCli {
        load_mode_flag: false,
        no_webui_flag: false,
    };

    /// Derives the dialect from `llama-server --help` output.
    pub fn from_help(help: &str) -> Self {
        ServerCli {
            load_mode_flag: help.contains("--load-mode"),
            no_webui_flag: help.contains("--no-webui"),
        }
    }

    /// Runs `<binary> --help` (local process, no network).
    pub fn detect(binary: &Path) -> Result<Self> {
        let mut cmd = Command::new(binary);
        cmd.arg("--help").stdin(Stdio::null());
        hide_console(&mut cmd);
        let out = cmd.output().map_err(|e| {
            Error::ModelUnavailable(format!("cannot run {}: {e}", binary.display()))
        })?;
        let mut help = String::from_utf8_lossy(&out.stdout).into_owned();
        help.push_str(&String::from_utf8_lossy(&out.stderr));
        Ok(Self::from_help(&help))
    }
}

/// Everything needed to start llama-server. Paths come from `ta-models`.
#[derive(Debug, Clone)]
pub struct LlamaServerConfig {
    pub binary: PathBuf,
    pub model: PathBuf,
    pub placement: Placement,
    pub moe: MoeOffload,
    pub load_mode: LoadMode,
    /// Context size in tokens (`-c`).
    pub ctx_size: u32,
    /// Server slots (`-np`). 1 keeps the whole context for one request.
    pub parallel: u32,
    /// CPU threads (`-t`); `None` lets llama.cpp decide.
    pub threads: Option<u32>,
    /// Fixed port; `None` picks a free random port on 127.0.0.1.
    pub port: Option<u16>,
    /// Bearer key required by the server (`--api-key`). Defaults to a random
    /// key so other local programs and web pages cannot use the server.
    pub api_key: Option<String>,
    /// Model name reported by `/v1/models` (`--alias`).
    pub alias: String,
    /// Maximum time for the model to load.
    pub startup_timeout: Duration,
    /// Dialect of the binary; `None` runs [`ServerCli::detect`].
    pub cli: Option<ServerCli>,
    /// Extra arguments appended verbatim (e.g. `--flash-attn on`).
    pub extra_args: Vec<OsString>,
}

impl LlamaServerConfig {
    pub fn new(
        binary: impl Into<PathBuf>,
        model: impl Into<PathBuf>,
        placement: Placement,
    ) -> Self {
        Self {
            binary: binary.into(),
            model: model.into(),
            placement,
            moe: MoeOffload::None,
            load_mode: LoadMode::Auto,
            ctx_size: 8192,
            parallel: 1,
            threads: None,
            port: None,
            api_key: Some(random_key()),
            alias: "local".into(),
            startup_timeout: Duration::from_secs(180),
            cli: None,
            extra_args: Vec::new(),
        }
    }
}

/// Builds the llama-server arguments (pure function).
pub fn build_args(cfg: &LlamaServerConfig, port: u16, cli: ServerCli) -> Vec<OsString> {
    let mut a: Vec<OsString> = Vec::new();
    let mut push = |items: &[&str]| a.extend(items.iter().map(OsString::from));
    push(&["--host", "127.0.0.1", "--port", &port.to_string()]);
    push(&["-c", &cfg.ctx_size.to_string()]);
    push(&["-np", &cfg.parallel.max(1).to_string()]);
    push(&["--alias", &cfg.alias]);

    let ngl = match cfg.placement {
        // 999 = "all layers", understood by old and new builds.
        Placement::Gpu => 999,
        Placement::Hybrid { gpu_layers } => gpu_layers,
        Placement::Cpu | Placement::CpuMmap => 0,
    };
    push(&["-ngl", &ngl.to_string()]);

    match cfg.moe {
        MoeOffload::None => {}
        MoeOffload::AllExperts => push(&["--cpu-moe"]),
        MoeOffload::FirstLayers(n) => push(&["--n-cpu-moe", &n.to_string()]),
    }

    // CpuMmap needs mmap whatever the override says.
    let load = if cfg.placement == Placement::CpuMmap {
        LoadMode::Auto
    } else {
        cfg.load_mode
    };
    match (load, cli.load_mode_flag) {
        (LoadMode::Auto, true) if cfg.placement == Placement::CpuMmap => {
            push(&["--load-mode", "mmap"])
        }
        (LoadMode::Auto, _) => {}
        (LoadMode::NoMmap, true) => push(&["--load-mode", "none"]),
        (LoadMode::NoMmap, false) => push(&["--no-mmap"]),
        (LoadMode::Mlock, true) => push(&["--load-mode", "mlock"]),
        (LoadMode::Mlock, false) => push(&["--mlock"]),
    }

    if let Some(t) = cfg.threads {
        push(&["-t", &t.to_string()]);
    }
    if let Some(key) = &cfg.api_key {
        push(&["--api-key", key]);
    }
    if cli.no_webui_flag {
        push(&["--no-webui"]);
    }
    a.push("-m".into());
    a.push(cfg.model.clone().into_os_string());
    a.extend(cfg.extra_args.iter().cloned());
    a
}

const LOG_LINES: usize = 300;

type LogRing = Arc<Mutex<VecDeque<String>>>;

/// A running llama-server child process.
pub struct LlamaServer {
    child: Option<Child>,
    port: u16,
    api_key: Option<String>,
    alias: String,
    log: LogRing,
    _guard: guard::KillOnExit,
    startup: Duration,
}

impl std::fmt::Debug for LlamaServer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("LlamaServer")
            .field("port", &self.port)
            .field("pid", &self.pid())
            .finish_non_exhaustive()
    }
}

impl LlamaServer {
    /// Starts llama-server and waits until `/health` answers 200.
    pub fn start(cfg: &LlamaServerConfig) -> Result<Self> {
        if !cfg.binary.is_file() {
            return Err(Error::ModelUnavailable(format!(
                "llama-server binary not found: {}",
                cfg.binary.display()
            )));
        }
        if !cfg.model.is_file() {
            return Err(Error::ModelUnavailable(format!(
                "model file not found: {}",
                cfg.model.display()
            )));
        }
        let cli = match cfg.cli {
            Some(cli) => cli,
            None => ServerCli::detect(&cfg.binary)?,
        };
        // A random port can be taken between our probe and the server's
        // bind: retry with a new one when the log says so.
        let attempts = if cfg.port.is_some() { 1 } else { 3 };
        let mut last_err = None;
        for _ in 0..attempts {
            let port = match cfg.port {
                Some(p) => p,
                None => free_port()?,
            };
            match Self::start_on(cfg, cli, port) {
                Ok(server) => return Ok(server),
                Err(StartError::PortTaken(e)) => last_err = Some(e),
                Err(StartError::Fatal(e)) => return Err(e),
            }
        }
        Err(last_err
            .unwrap_or_else(|| Error::ModelUnavailable("llama-server did not start".into())))
    }

    fn start_on(
        cfg: &LlamaServerConfig,
        cli: ServerCli,
        port: u16,
    ) -> std::result::Result<Self, StartError> {
        let started = Instant::now();
        let mut cmd = Command::new(&cfg.binary);
        cmd.args(build_args(cfg, port, cli))
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        hide_console(&mut cmd);
        let (mut child, guard) = guard::spawn(cmd).map_err(|e| {
            StartError::Fatal(Error::ModelUnavailable(format!(
                "cannot start {}: {e}",
                cfg.binary.display()
            )))
        })?;

        let log: LogRing = Arc::default();
        if let Some(out) = child.stdout.take() {
            drain(out, log.clone());
        }
        if let Some(err) = child.stderr.take() {
            drain(err, log.clone());
        }
        if let Some(warning) = guard.warning() {
            push_log(&log, warning);
        }

        let mut server = LlamaServer {
            child: Some(child),
            port,
            api_key: cfg.api_key.clone(),
            alias: cfg.alias.clone(),
            log,
            _guard: guard,
            startup: Duration::ZERO,
        };
        match server.wait_ready(cfg.startup_timeout) {
            Ok(()) => {
                server.startup = started.elapsed();
                Ok(server)
            }
            Err(e) => {
                let tail = server.log_tail(15).join("\n");
                let port_taken = tail.to_lowercase().contains("bind");
                server.kill();
                let err = Error::ModelUnavailable(format!("{e}\n--- llama-server log ---\n{tail}"));
                Err(if port_taken {
                    StartError::PortTaken(err)
                } else {
                    StartError::Fatal(err)
                })
            }
        }
    }

    fn wait_ready(&mut self, timeout: Duration) -> std::result::Result<(), String> {
        let agent = health_agent();
        let origin = format!("http://127.0.0.1:{}", self.port);
        let deadline = Instant::now() + timeout;
        let mut delay = Duration::from_millis(50);
        loop {
            if let Some(status) = self.try_wait() {
                // Give the log readers a moment to collect the last lines.
                thread::sleep(Duration::from_millis(100));
                return Err(format!("llama-server exited during startup ({status})"));
            }
            if let Ok(Health::Ready) = check_health(&agent, &origin) {
                return Ok(());
            }
            if Instant::now() >= deadline {
                return Err(format!(
                    "llama-server not ready after {:.0} s",
                    timeout.as_secs_f64()
                ));
            }
            thread::sleep(delay);
            delay = (delay * 2).min(Duration::from_millis(250));
        }
    }

    pub fn port(&self) -> u16 {
        self.port
    }

    pub fn pid(&self) -> Option<u32> {
        self.child.as_ref().map(Child::id)
    }

    /// `http://127.0.0.1:<port>/v1`.
    pub fn base_url(&self) -> String {
        format!("http://127.0.0.1:{}/v1", self.port)
    }

    /// Time from spawn to the first healthy `/health`.
    pub fn startup_time(&self) -> Duration {
        self.startup
    }

    /// A client bound to this server (loopback policy, API key set).
    pub fn client(&self) -> Result<OpenAiCompatClient> {
        let mut config = ClientConfig::new(self.base_url(), self.alias.clone());
        config.api_key = self.api_key.clone();
        OpenAiCompatClient::new(config)
    }

    /// Whether the process is still alive.
    pub fn is_running(&mut self) -> bool {
        self.child.is_some() && self.try_wait().is_none()
    }

    fn try_wait(&mut self) -> Option<ExitStatus> {
        self.child
            .as_mut()
            .and_then(|c| c.try_wait().ok().flatten())
    }

    /// Last `n` lines of the server output (load errors, OOM, ...).
    pub fn log_tail(&self, n: usize) -> Vec<String> {
        let log = self.log.lock().unwrap_or_else(|e| e.into_inner());
        log.iter()
            .skip(log.len().saturating_sub(n))
            .cloned()
            .collect()
    }

    /// Stops the server: SIGTERM then SIGKILL after `grace` on Unix,
    /// TerminateProcess on Windows. Idempotent.
    pub fn shutdown(&mut self, grace: Duration) {
        let Some(mut child) = self.child.take() else {
            return;
        };
        if matches!(child.try_wait(), Ok(Some(_))) {
            return;
        }
        #[cfg(unix)]
        {
            if let Ok(pid) = libc::pid_t::try_from(child.id()) {
                // SAFETY: plain syscall on the pid of a child we own and have
                // not reaped yet, so the pid cannot have been reused.
                unsafe {
                    libc::kill(pid, libc::SIGTERM);
                }
                let deadline = Instant::now() + grace;
                while Instant::now() < deadline {
                    if matches!(child.try_wait(), Ok(Some(_))) {
                        return;
                    }
                    thread::sleep(Duration::from_millis(20));
                }
            }
        }
        #[cfg(not(unix))]
        let _ = grace;
        let _ = child.kill();
        let _ = child.wait();
    }

    fn kill(&mut self) {
        if let Some(mut child) = self.child.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

impl Drop for LlamaServer {
    fn drop(&mut self) {
        self.shutdown(Duration::from_secs(2));
    }
}

enum StartError {
    PortTaken(Error),
    Fatal(Error),
}

/// A free TCP port on 127.0.0.1 (released immediately).
pub fn free_port() -> Result<u16> {
    let listener = TcpListener::bind(("127.0.0.1", 0))?;
    Ok(listener.local_addr()?.port())
}

fn push_log(log: &LogRing, line: String) {
    let mut log = log.lock().unwrap_or_else(|e| e.into_inner());
    if log.len() == LOG_LINES {
        log.pop_front();
    }
    log.push_back(line);
}

fn drain(stream: impl Read + Send + 'static, log: LogRing) {
    thread::spawn(move || {
        for line in BufReader::new(stream).lines() {
            match line {
                Ok(line) => push_log(&log, line),
                Err(_) => break,
            }
        }
    });
}

/// Random hex key from the std SipHash keys (seeded by the OS RNG). Enough
/// to keep other local programs off the server; not a cryptographic secret.
fn random_key() -> String {
    use std::collections::hash_map::RandomState;
    use std::hash::{BuildHasher, Hasher};
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or_default();
    (0..2u64)
        .map(|i| {
            let mut h = RandomState::new().build_hasher();
            h.write_u64(i);
            h.write_u128(nanos);
            h.write_u32(std::process::id());
            format!("{:016x}", h.finish())
        })
        .collect()
}

/// No console window for the sidecar in a GUI app on Windows.
fn hide_console(cmd: &mut Command) {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    #[cfg(not(windows))]
    let _ = cmd;
}

#[cfg(windows)]
mod guard {
    //! Job Object with KILL_ON_JOB_CLOSE: closing our handle (normally or
    //! because the app crashed) kills llama-server.

    use std::os::windows::io::AsRawHandle;
    use std::process::{Child, Command};

    use windows_sys::Win32::Foundation::{CloseHandle, HANDLE};
    use windows_sys::Win32::System::JobObjects::{
        AssignProcessToJobObject, CreateJobObjectW, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
        JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JobObjectExtendedLimitInformation,
        SetInformationJobObject,
    };

    pub struct KillOnExit {
        job: Option<HANDLE>,
        warning: Option<String>,
    }

    // SAFETY: a job handle is a kernel handle usable from any thread.
    unsafe impl Send for KillOnExit {}
    // SAFETY: the handle is only read (closed once, in Drop).
    unsafe impl Sync for KillOnExit {}

    impl KillOnExit {
        pub fn warning(&self) -> Option<String> {
            self.warning.clone()
        }
    }

    impl Drop for KillOnExit {
        fn drop(&mut self) {
            if let Some(job) = self.job.take() {
                // SAFETY: `job` is a handle we created and close only once.
                unsafe {
                    CloseHandle(job);
                }
            }
        }
    }

    fn create_job(child: &Child) -> Result<HANDLE, String> {
        // SAFETY: null security attributes and name are allowed.
        let job = unsafe { CreateJobObjectW(std::ptr::null(), std::ptr::null()) };
        if job.is_null() {
            return Err(format!(
                "CreateJobObjectW failed: {}",
                std::io::Error::last_os_error()
            ));
        }
        // SAFETY: plain-old-data struct, all-zero is a valid value.
        let mut info: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = unsafe { std::mem::zeroed() };
        info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
        // SAFETY: `info` lives for the call and the size matches its type.
        let ok = unsafe {
            SetInformationJobObject(
                job,
                JobObjectExtendedLimitInformation,
                std::ptr::from_ref(&info).cast(),
                std::mem::size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
            )
        };
        // SAFETY: both handles are valid; the child handle is owned by `child`.
        let ok = ok != 0
            && unsafe { AssignProcessToJobObject(job, child.as_raw_handle() as HANDLE) } != 0;
        if !ok {
            let err = std::io::Error::last_os_error();
            // SAFETY: closing the handle we just created.
            unsafe {
                CloseHandle(job);
            }
            return Err(format!("job object setup failed: {err}"));
        }
        Ok(job)
    }

    pub fn spawn(mut cmd: Command) -> std::io::Result<(Child, KillOnExit)> {
        let child = cmd.spawn()?;
        let guard = match create_job(&child) {
            Ok(job) => KillOnExit {
                job: Some(job),
                warning: None,
            },
            Err(e) => KillOnExit {
                job: None,
                warning: Some(format!(
                    "[ta-llm] warning: llama-server will not be killed if the app crashes ({e})"
                )),
            },
        };
        Ok((child, guard))
    }
}

#[cfg(target_os = "linux")]
mod guard {
    //! PR_SET_PDEATHSIG fires when the *thread* that forked the child exits,
    //! so the child is spawned from a keeper thread that lives until the
    //! guard is dropped (or the process dies).

    use std::os::unix::process::CommandExt;
    use std::process::{Child, Command};
    use std::sync::mpsc;
    use std::thread;

    pub struct KillOnExit {
        _stop: mpsc::Sender<()>,
    }

    impl KillOnExit {
        pub fn warning(&self) -> Option<String> {
            None
        }
    }

    pub fn spawn(mut cmd: Command) -> std::io::Result<(Child, KillOnExit)> {
        let parent = std::process::id();
        // SAFETY: the closure only calls async-signal-safe functions
        // (prctl, getppid, _exit) between fork and exec.
        unsafe {
            cmd.pre_exec(move || {
                if libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGKILL) != 0 {
                    return Err(std::io::Error::last_os_error());
                }
                // The parent may have died before prctl took effect.
                if libc::getppid() as u32 != parent {
                    libc::_exit(1);
                }
                Ok(())
            });
        }
        let (result_tx, result_rx) = mpsc::channel();
        let (stop_tx, stop_rx) = mpsc::channel::<()>();
        thread::Builder::new()
            .name("llama-server-keeper".into())
            .spawn(move || {
                let _ = result_tx.send(cmd.spawn());
                // Keep this thread (the child's "parent thread") alive until
                // the guard is dropped.
                let _ = stop_rx.recv();
            })?;
        let child = result_rx
            .recv()
            .map_err(|_| std::io::Error::other("keeper thread died"))??;
        Ok((child, KillOnExit { _stop: stop_tx }))
    }
}

#[cfg(not(any(windows, target_os = "linux")))]
mod guard {
    //! macOS and other Unix: no kill-on-crash yet (documented limitation);
    //! the child is still stopped when `LlamaServer` is dropped.

    use std::process::{Child, Command};

    pub struct KillOnExit;

    impl KillOnExit {
        pub fn warning(&self) -> Option<String> {
            None
        }
    }

    pub fn spawn(mut cmd: Command) -> std::io::Result<(Child, KillOnExit)> {
        Ok((cmd.spawn()?, KillOnExit))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cfg(placement: Placement) -> LlamaServerConfig {
        let mut c = LlamaServerConfig::new("llama-server", "/models/m.gguf", placement);
        c.api_key = Some("k".into());
        c
    }

    fn args(c: &LlamaServerConfig, cli: ServerCli) -> Vec<String> {
        build_args(c, 4242, cli)
            .into_iter()
            .map(|a| a.into_string().unwrap())
            .collect()
    }

    fn has_pair(a: &[String], flag: &str, value: &str) -> bool {
        a.windows(2).any(|w| w[0] == flag && w[1] == value)
    }

    #[test]
    fn common_args_bind_loopback_with_key() {
        let a = args(&cfg(Placement::Gpu), ServerCli::MODERN);
        assert!(has_pair(&a, "--host", "127.0.0.1"));
        assert!(has_pair(&a, "--port", "4242"));
        assert!(has_pair(&a, "-c", "8192"));
        assert!(has_pair(&a, "-np", "1"));
        assert!(has_pair(&a, "--api-key", "k"));
        assert!(has_pair(&a, "-m", "/models/m.gguf"));
        assert!(a.contains(&"--no-webui".to_string()));
        assert!(!a.iter().any(|x| x == "0.0.0.0"));
    }

    #[test]
    fn placement_maps_to_gpu_layers() {
        let a = args(&cfg(Placement::Gpu), ServerCli::MODERN);
        assert!(has_pair(&a, "-ngl", "999"));
        assert!(!a.contains(&"--load-mode".to_string()));
        let a = args(
            &cfg(Placement::Hybrid { gpu_layers: 20 }),
            ServerCli::MODERN,
        );
        assert!(has_pair(&a, "-ngl", "20"));
        let a = args(&cfg(Placement::Cpu), ServerCli::MODERN);
        assert!(has_pair(&a, "-ngl", "0"));
        let a = args(&cfg(Placement::CpuMmap), ServerCli::MODERN);
        assert!(has_pair(&a, "-ngl", "0"));
        assert!(has_pair(&a, "--load-mode", "mmap"));
    }

    #[test]
    fn moe_experts_go_to_ram() {
        let mut c = cfg(Placement::Gpu);
        c.moe = MoeOffload::FirstLayers(30);
        let a = args(&c, ServerCli::MODERN);
        assert!(has_pair(&a, "-ngl", "999"));
        assert!(has_pair(&a, "--n-cpu-moe", "30"));
        c.moe = MoeOffload::AllExperts;
        assert!(args(&c, ServerCli::MODERN).contains(&"--cpu-moe".to_string()));
    }

    #[test]
    fn load_mode_follows_the_cli_dialect() {
        let mut c = cfg(Placement::Gpu);
        c.load_mode = LoadMode::NoMmap;
        assert!(has_pair(
            &args(&c, ServerCli::MODERN),
            "--load-mode",
            "none"
        ));
        let legacy = args(&c, ServerCli::LEGACY);
        assert!(legacy.contains(&"--no-mmap".to_string()));
        assert!(!legacy.contains(&"--no-webui".to_string()));
        c.load_mode = LoadMode::Mlock;
        assert!(has_pair(
            &args(&c, ServerCli::MODERN),
            "--load-mode",
            "mlock"
        ));
        assert!(args(&c, ServerCli::LEGACY).contains(&"--mlock".to_string()));
        // CpuMmap keeps mmap even if NoMmap was requested.
        c.placement = Placement::CpuMmap;
        c.load_mode = LoadMode::NoMmap;
        assert!(!args(&c, ServerCli::LEGACY).contains(&"--no-mmap".to_string()));
    }

    #[test]
    fn extra_args_and_threads_are_appended() {
        let mut c = cfg(Placement::Cpu);
        c.threads = Some(6);
        c.extra_args = vec!["--flash-attn".into(), "on".into()];
        let a = args(&c, ServerCli::MODERN);
        assert!(has_pair(&a, "-t", "6"));
        assert_eq!(&a[a.len() - 2..], ["--flash-attn", "on"]);
    }

    #[test]
    fn cli_dialect_from_help() {
        let modern =
            ServerCli::from_help("-lm, --load-mode MODE\n--ui, --webui / --no-ui, --no-webui");
        assert_eq!(modern, ServerCli::MODERN);
        let legacy = ServerCli::from_help("--mlock\n--no-mmap\n");
        assert_eq!(legacy, ServerCli::LEGACY);
    }

    #[test]
    fn placement_parsing() {
        assert_eq!(Placement::parse("gpu"), Some(Placement::Gpu));
        assert_eq!(
            Placement::parse("hybrid:12"),
            Some(Placement::Hybrid { gpu_layers: 12 })
        );
        assert_eq!(Placement::parse("cpu"), Some(Placement::Cpu));
        assert_eq!(Placement::parse("mmap"), Some(Placement::CpuMmap));
        assert_eq!(Placement::parse("hybrid:x"), None);
    }

    #[test]
    fn random_keys_differ() {
        let (a, b) = (random_key(), random_key());
        assert_eq!(a.len(), 32);
        assert_ne!(a, b);
    }

    #[test]
    fn missing_files_fail_fast() {
        let err = LlamaServer::start(&cfg(Placement::Gpu)).unwrap_err();
        assert!(err.to_string().contains("not found"));
    }
}
