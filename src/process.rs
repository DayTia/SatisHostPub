use crate::files::{Config, SERVER_BIN, SERVER_EXE, same_path};
use anyhow::{Context, Result};
use std::collections::{BTreeMap, VecDeque};
use std::fs::File;
use std::io::{BufRead, BufReader, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime};
use sysinfo::{ProcessRefreshKind, ProcessesToUpdate, System, UpdateKind};

const SHIPPING: &str = "FactoryServer-Win64-Shipping.exe";
const SHIPPING_CMD: &str = "FactoryServer-Win64-Shipping-Cmd.exe";

#[derive(Debug, Clone)]
pub struct LogLine {
    pub time: String,
    pub source: &'static str,
    pub text: String,
}

#[derive(Clone, Default)]
pub struct Log(Arc<Mutex<VecDeque<LogLine>>>);

impl Log {
    pub fn add(&self, source: &'static str, line: impl AsRef<str>) {
        let line = line.as_ref().trim();
        if line.is_empty() {
            return;
        }
        let lower = line.to_ascii_lowercase();
        let text = if [
            "authenticationtoken",
            "authorization:",
            "bearer ",
            "api token",
            "apitoken",
            "password=",
            "adminpassword",
            "clientpassword",
            "sftp://",
            "ftp://",
        ]
        .iter()
        .any(|pattern| lower.contains(pattern))
            || crate::api::application_token(line).is_some()
        {
            "[Credential-related line hidden]".into()
        } else {
            line.chars()
                .filter(|ch| !ch.is_control() || *ch == '\t')
                .take(4000)
                .collect()
        };
        let seconds = SystemTime::now()
            .duration_since(SystemTime::UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs()
            % 86_400;
        let mut lines = self.0.lock().unwrap();
        lines.push_back(LogLine {
            time: format!(
                "{:02}:{:02}:{:02}",
                seconds / 3600,
                seconds / 60 % 60,
                seconds % 60
            ),
            source,
            text,
        });
        if lines.len() > 1800 {
            lines.pop_front();
        }
    }

    pub fn recent(&self, count: usize) -> Vec<LogLine> {
        let lines = self.0.lock().unwrap();
        lines
            .iter()
            .skip(lines.len().saturating_sub(count))
            .cloned()
            .collect()
    }
}

pub fn hidden_command(path: &Path) -> Command {
    let mut command = Command::new(path);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    }
    command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    command
}

pub fn capture(
    pipe: impl Read + Send + 'static,
    source: &'static str,
    log: Log,
) -> std::thread::JoinHandle<()> {
    std::thread::spawn(move || {
        let mut reader = BufReader::new(pipe);
        let mut bytes = Vec::new();
        loop {
            // Bound memory even if a process emits one extremely long line.
            bytes.clear();
            match reader.by_ref().take(8192).read_until(b'\n', &mut bytes) {
                Ok(0) | Err(_) => break,
                Ok(_) => log.add(source, String::from_utf8_lossy(&bytes)),
            }
        }
    })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct Instance {
    pub pid: u32,
    pub started: u64,
}

#[derive(Debug, Clone)]
pub struct Seen {
    pub instance: Instance,
    pub parent: Option<u32>,
}

#[derive(Debug, Clone, Default)]
pub struct Processes {
    pub exact: Vec<Seen>,
    pub inaccessible: bool,
}

impl Processes {
    pub fn force_targets(&self) -> Vec<Instance> {
        if !cfg!(windows) || self.inaccessible || self.exact.iter().any(|s| s.instance.started == 0)
        {
            return Vec::new();
        }
        self.exact.iter().map(|s| s.instance).collect()
    }

    pub fn is_single_server_tree(&self) -> bool {
        let entries = &self.exact;
        let parent = |entry: &Seen| {
            entries.iter().find(|candidate| {
                entry.parent == Some(candidate.instance.pid)
                    && candidate.instance != entry.instance
                    && candidate.instance.started <= entry.instance.started
            })
        };
        let mut roots = entries.iter().filter(|entry| parent(entry).is_none());
        let Some(root) = roots.next() else {
            return false;
        };
        roots.next().is_none()
            && entries.iter().all(|entry| {
                let mut cursor = entry;
                for _ in 0..entries.len() {
                    if cursor.instance == root.instance {
                        return true;
                    }
                    let Some(next) = parent(cursor) else {
                        return false;
                    };
                    cursor = next;
                }
                false
            })
    }

    pub fn stopped(&self) -> bool {
        self.exact.is_empty() && !self.inaccessible
    }
}

#[derive(Debug, Clone, Copy)]
pub struct ResourceUse {
    pub cpu_percent: Option<f32>,
    pub working_set_bytes: u64,
}

pub struct ProcessScan(System, Vec<Instance>);

impl Default for ProcessScan {
    fn default() -> Self {
        Self(System::new(), Vec::new())
    }
}

impl ProcessScan {
    pub fn resource_use(&mut self, processes: &Processes) -> Option<ResourceUse> {
        if processes.inaccessible || !processes.is_single_server_tree() {
            self.1.clear();
            return None;
        }
        let instances = processes.exact.iter().map(|seen| seen.instance).collect::<Vec<_>>();
        let pids = instances.iter().map(|id| sysinfo::Pid::from_u32(id.pid)).collect::<Vec<_>>();
        self.0.refresh_processes_specifics(
            ProcessesToUpdate::Some(&pids),
            false,
            ProcessRefreshKind::nothing().with_cpu().with_memory(),
        );
        let warmed_up = self.1 == instances;
        self.1 = instances.clone();
        let (mut cpu, mut bytes) = (0.0_f32, 0_u64);
        for (id, pid) in instances.iter().zip(pids) {
            let sample = self.0.process(pid).filter(|sample| id.started != 0 && sample.start_time() == id.started)?;
            cpu += sample.cpu_usage();
            bytes = bytes.saturating_add(sample.memory());
        }
        let cores = std::thread::available_parallelism().map_or(1, std::num::NonZeroUsize::get);
        Some(ResourceUse {
            cpu_percent: (warmed_up && cpu.is_finite()).then_some((cpu / cores as f32).clamp(0., 100.)),
            working_set_bytes: bytes,
        })
    }

    pub fn scan(&mut self, root: &Path) -> Processes {
        self.0.refresh_processes_specifics(
            ProcessesToUpdate::All,
            true,
            ProcessRefreshKind::nothing().with_exe(UpdateKind::OnlyIfNotSet),
        );
        let expected = [
            root.join(SERVER_EXE),
            root.join(SERVER_BIN).join(SHIPPING),
            root.join(SERVER_BIN).join(SHIPPING_CMD),
        ];
        let mut result = Processes::default();
        for (pid, process) in self.0.processes() {
            let name = process.name().to_string_lossy();
            if ![SERVER_EXE, SHIPPING, SHIPPING_CMD]
                .iter()
                .any(|exe| name.eq_ignore_ascii_case(exe))
            {
                continue;
            }
            match process.exe().filter(|path| !path.as_os_str().is_empty()) {
                Some(path) if expected.iter().any(|exe| same_path(path, exe)) => {
                    result.exact.push(Seen {
                        instance: Instance {
                            pid: pid.as_u32(),
                            started: process.start_time(),
                        },
                        parent: process.parent().map(|id| id.as_u32()),
                    })
                }
                Some(_) => {}
                None => result.inaccessible = true,
            }
        }
        result.exact.sort_by_key(|seen| seen.instance);
        result
    }
}

pub fn native_server_exe(root: &Path) -> Option<PathBuf> {
    #[cfg(windows)]
    {
        [SHIPPING_CMD, SHIPPING]
            .into_iter()
            .map(|name| root.join(SERVER_BIN).join(name))
            .find(|path| path.is_file())
    }
    #[cfg(not(windows))]
    {
        Some(root.join(SERVER_EXE)).filter(|p| p.is_file())
    }
}

fn server_launch_exe(root: &Path) -> PathBuf {
    native_server_exe(root).unwrap_or_else(|| root.join(SERVER_EXE))
}

fn server_command(
    config: &Config,
    changelist: Option<u32>,
    log_path: &Path,
) -> Result<(PathBuf, Command)> {
    // The Steam bootstrapper can open a child console. Launch the native
    // binary directly, but preserve the bootstrapper's project argument.
    // A virgin depot can silently quit with status zero without FactoryGame.
    let exe = server_launch_exe(&config.server);
    let mut command = hidden_command(&exe);
    command.current_dir(&config.server);
    #[cfg(windows)]
    if exe
        .file_name()
        .is_some_and(|name| name == SHIPPING_CMD || name == SHIPPING)
    {
        command.arg("FactoryGame");
    }
    command.args(config.launch_args(changelist)?);
    let mut absolute_log = std::ffi::OsString::from("-abslog=");
    absolute_log.push(log_path);
    command.arg(absolute_log);
    Ok((exe, command))
}

pub fn force_stop(root: &Path, targets: &[Instance]) -> Result<()> {
    #[cfg(windows)]
    {
        use std::os::windows::ffi::OsStringExt;
        use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
        use windows_sys::Win32::Foundation::FILETIME;
        use windows_sys::Win32::System::Threading::{
            GetProcessTimes, OpenProcess, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION,
            PROCESS_TERMINATE, QueryFullProcessImageNameW, TerminateProcess,
        };
        let expected = [
            root.join(SERVER_EXE),
            root.join(SERVER_BIN).join(SHIPPING),
            root.join(SERVER_BIN).join(SHIPPING_CMD),
        ];
        anyhow::ensure!(!targets.is_empty(), "No exact Windows process to stop");
        // Acquire and validate all handles before sending any termination.
        // Handles pin the process object even if a numeric PID gets reused.
        let mut handles = Vec::new();
        for target in targets {
            let h = unsafe {
                OpenProcess(
                    PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_TERMINATE,
                    0,
                    target.pid,
                )
            };
            anyhow::ensure!(
                !h.is_null(),
                "Cannot open server PID {}: {}",
                target.pid,
                std::io::Error::last_os_error()
            );
            let h = unsafe { OwnedHandle::from_raw_handle(h) };
            let raw = h.as_raw_handle();
            let mut path = vec![0u16; 32768];
            let mut len = path.len() as u32;
            let blank = FILETIME {
                dwLowDateTime: 0,
                dwHighDateTime: 0,
            };
            let (mut created, mut exited, mut kernel, mut user) = (blank, blank, blank, blank);
            anyhow::ensure!(
                unsafe {
                    QueryFullProcessImageNameW(raw, PROCESS_NAME_WIN32, path.as_mut_ptr(), &mut len)
                } != 0
                    && unsafe {
                        GetProcessTimes(raw, &mut created, &mut exited, &mut kernel, &mut user)
                    } != 0,
                "Could not recheck server PID {}",
                target.pid
            );
            let path = PathBuf::from(std::ffi::OsString::from_wide(&path[..len as usize]));
            let ticks =
                (u64::from(created.dwHighDateTime) << 32) | u64::from(created.dwLowDateTime);
            let start = ticks.saturating_sub(116_444_736_000_000_000) / 10_000_000;
            anyhow::ensure!(
                start == target.started
                    && start > 0
                    && expected.iter().any(|p| same_path(p, &path)),
                "Server PID {} no longer matches the reviewed instance",
                target.pid
            );
            handles.push((target.pid, h));
        }
        let mut failed = Vec::new();
        for (pid, h) in handles {
            if unsafe { TerminateProcess(h.as_raw_handle(), 1) } == 0 {
                failed.push(format!("PID {pid}: {}", std::io::Error::last_os_error()));
            }
        }
        anyhow::ensure!(
            failed.is_empty(),
            "Force stop could not close: {}",
            failed.join(", ")
        );
        Ok(())
    }
    #[cfg(not(windows))]
    {
        let _ = (root, targets);
        anyhow::bail!("Force stop is available on Windows only");
    }
}

pub struct OwnedRun {
    child: Child,
    pub log_path: PathBuf,
    pub launched: Instant,
    pub members: BTreeMap<u32, u64>,
    baseline: u64,
}

impl OwnedRun {
    pub fn start(config: &Config, changelist: Option<u32>, data: &Path, log: &Log) -> Result<Self> {
        let log_dir = data.join("logs");
        std::fs::create_dir_all(&log_dir)?;
        let log_path = log_dir.join("FactoryServer.log");
        if log_path.exists() {
            let previous = log_dir.join("FactoryServer.previous.log");
            if previous.exists() {
                std::fs::remove_file(&previous)?;
            }
            std::fs::rename(&log_path, previous)?;
        }
        let (exe, mut command) = server_command(config, changelist, &log_path)?;
        let baseline = SystemTime::now()
            .duration_since(SystemTime::UNIX_EPOCH)?
            .as_secs();
        let mut child = command
            .spawn()
            .with_context(|| format!("Start {}", exe.display()))?;
        if let Some(stdout) = child.stdout.take() {
            capture(stdout, "SERVER OUT", log.clone());
        }
        if let Some(stderr) = child.stderr.take() {
            capture(stderr, "SERVER ERR", log.clone());
        }
        log.add(
            "HUB",
            format!(
                "Launched {} · PID {}",
                exe.file_name().unwrap_or_default().to_string_lossy(),
                child.id()
            ),
        );
        Ok(Self {
            child,
            log_path,
            baseline,
            launched: Instant::now(),
            members: BTreeMap::new(),
        })
    }

    pub fn observe(&mut self, processes: &Processes) -> Result<Option<std::process::ExitStatus>> {
        let root = self.child.id();
        let mut changed = true;
        while changed {
            changed = false;
            for entry in &processes.exact {
                let id = entry.instance;
                if id.started >= self.baseline
                    && !self.members.contains_key(&id.pid)
                    && (id.pid == root
                        || entry.parent.is_some_and(|parent| {
                            parent == root
                                || self
                                    .members
                                    .get(&parent)
                                    .is_some_and(|&started| started <= id.started)
                        }))
                {
                    self.members.insert(id.pid, id.started);
                    changed = true;
                }
            }
        }
        let exited = self.child.try_wait()?;
        if self.launched.elapsed() >= Duration::from_secs(7)
            && !processes.exact.iter().any(|seen| self.owns(seen.instance))
        {
            return Ok(exited);
        }
        Ok(None)
    }

    pub fn owns(&self, identity: Instance) -> bool {
        self.members
            .get(&identity.pid)
            .is_some_and(|&time| time == identity.started)
    }
}

pub struct Tail {
    path: PathBuf,
    offset: u64,
    partial: Vec<u8>,
}

impl Tail {
    pub fn new(path: PathBuf, end: bool) -> Self {
        let offset = if end {
            std::fs::metadata(&path).map_or(0, |meta| meta.len().saturating_sub(12 * 1024))
        } else {
            0
        };
        Self {
            path,
            offset,
            partial: Vec::new(),
        }
    }

    pub fn from_current_end(path: PathBuf) -> Self {
        let offset = std::fs::metadata(&path).map_or(0, |meta| meta.len());
        Self {
            path,
            offset,
            partial: Vec::new(),
        }
    }

    pub fn poll(&mut self, log: &Log, source: &'static str) -> Result<()> {
        let mut file = match File::open(&self.path) {
            Ok(file) => file,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
            Err(error) => return Err(error.into()),
        };
        if file.metadata()?.len() < self.offset {
            self.offset = 0;
            self.partial.clear();
        }
        file.seek(SeekFrom::Start(self.offset))?;
        let mut read = Vec::new();
        file.take(64 * 1024).read_to_end(&mut read)?;
        self.offset += read.len() as u64;
        self.partial.extend(read);
        let mut start = 0;
        for (end, byte) in self.partial.iter().enumerate() {
            if *byte == b'\n' {
                log.add(source, String::from_utf8_lossy(&self.partial[start..end]));
                start = end + 1;
            }
        }
        self.partial.drain(..start);
        if self.partial.len() > 8192 {
            self.partial.clear();
        }
        Ok(())
    }
}

#[path = "process/forwarding.rs"]
pub mod forwarding;
#[path = "process/listeners.rs"]
pub mod listeners;

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(windows)]
    #[test]
    fn direct_start_preserves_the_factory_game_project_required_by_a_clean_depot() -> Result<()> {
        let test = tempfile::tempdir()?;
        let server = test.path().join("Server With Spaces");
        std::fs::create_dir_all(server.join(SERVER_BIN))?;
        let config = Config {
            server,
            ..Default::default()
        };
        let log = test
            .path()
            .join("State With Spaces")
            .join("FactoryServer.log");
        let (bootstrap, command) = server_command(&config, None, &log)?;
        assert_eq!(bootstrap.file_name().unwrap(), SERVER_EXE);
        assert_ne!(command.get_args().next().unwrap(), "FactoryGame");
        for name in [SHIPPING, SHIPPING_CMD] {
            std::fs::write(
                config.server.join(SERVER_BIN).join(name),
                b"test executable",
            )?;
            let (native, command) = server_command(&config, None, &log)?;
            assert_eq!(native.file_name().unwrap(), name);
            assert_eq!(command.get_args().next().unwrap(), "FactoryGame");
            assert!(
                command
                    .get_args()
                    .any(|a| a.to_string_lossy().starts_with("-abslog="))
            );
            assert_eq!(command.get_current_dir(), Some(config.server.as_path()));
        }
        Ok(())
    }
    #[cfg(windows)]
    #[test]
    fn listener_reports_current_process_on_loopback() -> Result<()> {
        let socket = std::net::TcpListener::bind(("127.0.0.1", 0))?;
        let found = listeners::bindings()?;
        assert!(found.iter().any(|binding| {
            binding.protocol == listeners::Protocol::Tcp
                && binding.port == socket.local_addr().unwrap().port()
                && binding.covers(std::net::Ipv4Addr::LOCALHOST)
                && binding.pid == std::process::id()
        }));
        Ok(())
    }

    #[test]
    fn bounded_log_redacts_credentials() {
        let log = Log::default();
        log.add("API", "Authorization: Bearer secret");
        log.add("HUB", "Factory ready");
        let output = log.recent(10);
        assert_eq!(output.len(), 2);
        assert!(!output[0].text.contains("secret"));
        assert_eq!(output[1].text, "Factory ready");
    }

    #[test]
    fn redirected_log_tails_new_lines_and_handles_truncation() -> Result<()> {
        use std::io::Write;

        let folder = tempfile::tempdir()?;
        let path = folder.path().join("stderr.txt");
        std::fs::write(&path, b"Old redirected output\n")?;
        let mut tail = Tail::from_current_end(path.clone());
        let log = Log::default();
        File::options()
            .append(true)
            .open(&path)?
            .write_all(b"New error\n")?;
        tail.poll(&log, "STEAM FILE ERR")?;
        std::fs::write(&path, b"Rotated\n")?;
        tail.poll(&log, "STEAM FILE ERR")?;
        let lines = log.recent(10);
        assert_eq!(
            lines
                .iter()
                .map(|line| (line.source, line.text.as_str()))
                .collect::<Vec<_>>(),
            [
                ("STEAM FILE ERR", "New error"),
                ("STEAM FILE ERR", "Rotated"),
            ]
        );
        Ok(())
    }

    #[cfg(windows)]
    #[test]
    fn hidden_child_captures_both_streams() -> Result<()> {
        let shell = PathBuf::from(std::env::var_os("COMSPEC").context("COMSPEC missing")?);
        let log = Log::default();
        let mut child = hidden_command(&shell)
            .args(["/d", "/c", "echo fixture-output & echo fixture-error 1>&2"])
            .spawn()?;
        let out = capture(child.stdout.take().unwrap(), "OUT", log.clone());
        let err = capture(child.stderr.take().unwrap(), "ERR", log.clone());
        assert!(child.wait()?.success());
        out.join().unwrap();
        err.join().unwrap();
        let rows = log.recent(10);
        assert!(
            rows.iter()
                .any(|row| row.source == "OUT" && row.text == "fixture-output")
        );
        assert!(
            rows.iter()
                .any(|row| row.source == "ERR" && row.text == "fixture-error")
        );
        Ok(())
    }

    #[cfg(windows)]
    #[test]
    fn force_stop_checks_path_and_instance_before_terminating() -> Result<()> {
        if std::env::var_os("SATISHOST_FORCE_STOP_FIXTURE").is_some() {
            std::thread::sleep(Duration::from_secs(5));
            return Ok(());
        }
        let intended = tempfile::tempdir()?;
        let different = tempfile::tempdir()?;
        let child = |root: &Path, binary: &str| -> Result<Child> {
            let path = root.join(binary);
            std::fs::copy(std::env::current_exe()?, &path)?;
            Ok(hidden_command(&path)
                .args([
                    "--exact",
                    "process::tests::force_stop_checks_path_and_instance_before_terminating",
                ])
                .env("SATISHOST_FORCE_STOP_FIXTURE", "1")
                .spawn()?)
        };
        std::fs::create_dir_all(intended.path().join(SERVER_BIN))?;
        let native = intended.path().join(SERVER_BIN);
        let mut active = child(&native, SHIPPING_CMD)?;
        assert!(same_path(
            &server_launch_exe(intended.path()),
            &native.join(SHIPPING_CMD)
        ));
        let mut foreign = child(different.path(), SERVER_EXE)?;
        let result = (|| -> Result<()> {
            let mut scan = ProcessScan::default();
            let deadline = Instant::now() + Duration::from_secs(2);
            let target = loop {
                if let Some(item) = scan
                    .scan(intended.path())
                    .exact
                    .into_iter()
                    .find(|s| s.instance.pid == active.id() && s.instance.started > 0)
                {
                    break item.instance;
                }
                anyhow::ensure!(Instant::now() < deadline, "Test process was not observed");
                std::thread::sleep(Duration::from_millis(30));
            };
            let stale = Instance {
                started: target.started - 1,
                ..target
            };
            assert!(force_stop(intended.path(), &[stale]).is_err());
            assert!(force_stop(different.path(), &[target]).is_err());
            assert!(active.try_wait()?.is_none());
            force_stop(intended.path(), &[target])?;
            assert!(!active.wait()?.success());
            assert!(foreign.try_wait()?.is_none());
            Ok(())
        })();
        let _ = active.kill();
        let _ = active.wait();
        let _ = foreign.kill();
        let _ = foreign.wait();
        result
    }

    #[cfg(windows)]
    #[test]
    fn identifies_external_process_by_executable_path() -> Result<()> {
        if std::env::var_os("SATISHOST_TEST_PROCESS").is_some() {
            std::thread::sleep(Duration::from_secs(3));
            return Ok(());
        }
        let fixture = tempfile::tempdir()?;
        let other = tempfile::tempdir()?;
        let exe = fixture.path().join(SERVER_EXE);
        std::fs::copy(std::env::current_exe()?, &exe)?;
        let mut child = hidden_command(&exe)
            .args([
                "--exact",
                "process::tests::identifies_external_process_by_executable_path",
            ])
            .env("SATISHOST_TEST_PROCESS", "1")
            .spawn()?;
        let pid = child.id();
        let mut scan = ProcessScan::default();
        let deadline = Instant::now() + Duration::from_secs(2);
        let mut seen = scan.scan(fixture.path());
        while !seen.exact.iter().any(|item| item.instance.pid == pid) && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(50));
            seen = scan.scan(fixture.path());
        }
        let false_match = scan
            .scan(other.path())
            .exact
            .iter()
            .any(|item| item.instance.pid == pid);
        child.wait()?;
        assert!(seen.exact.iter().any(|item| item.instance.pid == pid));
        assert!(!false_match);
        Ok(())
    }
}
