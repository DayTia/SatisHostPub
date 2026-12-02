use crate::api::{self, Api, GameState, Query, ServerOptions, Sessions};
use crate::files::{self, Config, Install, ModInventory};
use crate::installer;
use crate::mod_staging::{self, control as mod_control};
use crate::network_tuning;
use crate::process::forwarding::{self, Port};
use crate::process::listeners::{self, Binding, Endpoint, Protocol};
use crate::process::{self, Instance, Log, OwnedRun, ProcessScan, Processes, Tail};
use crate::steam::{self, Branches, Snapshot, Store};
use anyhow::{Context, Result, anyhow, bail, ensure};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};
use std::fs::{self, File};
use std::net::{Ipv4Addr, SocketAddrV4};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::time::{Duration, Instant};
use zeroize::{Zeroize, Zeroizing};

#[path = "worker/live_queue.rs"]
pub mod live_queue;

#[derive(Debug, Clone, Default)]
pub enum Link {
    #[default]
    Checking,
    Offline,
    Starting,
    Loading,
    Unreachable,
    Unverified,
    NeedsPin,
    Untrusted,
    TokenNeeded,
    TokenRejected,
    Connected,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum SetupState {
    #[default]
    Unknown,
    New,
    Existing,
}

#[derive(Default, Clone)]
pub struct View {
    /// Advances after a submitted action finishes, including a rejected action.
    pub completed: u64,
    /// Monotonic id of a supervised, unexpected server exit (not an API error).
    pub crash_sequence: u64,
    pub observed_at: Option<Instant>,
    pub local_saves_read: bool,
    pub has_token: bool,
    pub can_setup_connection: bool,
    pub setup_state: SetupState,
    pub has_saved_server_profile: bool,
    pub password_target: Option<Endpoint>,
    pub admin_session_until: Option<(Endpoint, Instant)>,
    pub config: Config,
    pub install: Install,
    pub processes: Processes,
    pub resource_use: Option<process::ResourceUse>,
    pub force_targets: Vec<Instance>,
    pub owned: bool,
    pub booting: bool,
    pub busy: bool,
    pub stopping: bool,
    pub blocked: bool,
    pub port_taken: bool,
    pub local_ipv4: Vec<Ipv4Addr>,
    pub network_bindings: Option<Vec<Binding>>,
    pub network_management: Option<SocketAddrV4>,
    pub router_status: Option<forwarding::Status>,
    pub router_issue: Option<String>,
    pub retry: Option<u64>,
    pub link: Link,
    pub query: Option<Query>,
    pub health: Option<String>,
    pub game: Option<GameState>,
    pub pin_candidate: Option<String>,
    pub inventory: ModInventory,
    pub mod_controls: Option<mod_control::Snapshot>,
    pub mod_controls_issue: Option<String>,
    pub mod_stage: Option<mod_staging::Plan>,
    pub staged_mods: Option<PathBuf>,
    pub staged_mod_plan: Option<mod_staging::Plan>,
    pub first_installing: bool,
    pub server_updating: bool,
    pub net_tuning: Option<network_tuning::Snapshot>,
    pub steam: Option<steam::Executable>,
    pub steam_check: steam::Check,
    pub steam_setup: installer::Status,
    #[cfg(windows)]
    pub game_runtime: Option<crate::prerequisites::Report>,
    pub steam_restore: Option<installer::Restore>,
    pub branches: Branches,
    pub snapshots: Vec<Snapshot>,
    pub interrupted: bool,
    pub options: Option<ServerOptions>,
    pub live_queue: Option<live_queue::Record>,
    pub live_queue_matches: bool,
    pub live_queue_issue: Option<String>,
    pub sessions: Option<Sessions>,
    pub local_saves: Vec<(String, u64)>,
    pub idle_ready: bool,
    pub notice: String,
    pub error: bool,
}

impl View {
    /// UI hint only. The worker rechecks the actual credential and listener.
    pub fn has_recent_admin(&self, target: Endpoint) -> bool {
        matches!(self.link, Link::Connected)
            && self.password_target == Some(target)
            && self.admin_session_until
                .is_some_and(|(endpoint, until)| endpoint == target && Instant::now() < until)
    }
}

#[derive(Clone, Copy)]
pub enum Launch {
    Vanilla,
    Modded,
}

#[derive(Clone, Copy)]
enum AfterStop {
    Stay,
    Restart(Launch),
    Update,
}

pub enum Action {
    Refresh,
    Configure(Box<Config>),
    Start(Launch),
    CancelRetry,
    ForceStop(Vec<Instance>),
    Stop {
        external: bool,
        restart: Option<Launch>,
    },
    ObservePin,
    TrustPin(String),
    ForgetPin,
    Token(Zeroizing<String>),
    Disconnect,
    CheckLocalSetup,
    SetupLocalApi {
        /// A name means first claim; None authenticates an already claimed server.
        name: Option<String>,
        password: Zeroizing<String>,
    },
    RenameServer {
        target: Endpoint,
        name: String,
    },
    SetJoinPassword {
        target: Endpoint,
        /// None means the selected endpoint must have a live verified Administrator session.
        admin: Option<Zeroizing<String>>,
        /// None is an explicitly confirmed removal, never an empty form.
        player: Option<Zeroizing<String>>,
    },
    ChangeAdminPassword {
        target: Endpoint,
        current: Option<Zeroizing<String>>,
        new: Zeroizing<String>,
    },
    PrepareSteamCmd,
    #[cfg(windows)]
    PrepareGameRuntime,
    CheckSteam,
    InstallServerFirstRun,
    EnableServerMods {
        profile_ids: Vec<String>,
        packages: Option<mod_staging::Plan>,
        ids: Vec<String>,
        revision: String,
    },
    // Retained for the opt-in real package acceptance driver.
    #[allow(dead_code)]
    ReviewModStage(usize),
    StageMods(String),
    ActivateStagedMods(String),
    ClearModStage,
    ChangeMods(mod_control::Change, String),
    ReviewSteamCmd(installer::Intent),
    ReviewSteamCmdRetry,
    InstallSteamCmd(String),
    CancelSteamCmd,
    RestoreSteamCmd(PathBuf),
    Update {
        idle: bool,
    },
    Rollback(String),
    DeleteSnapshot { id: String, build: String },
    Recover,
    Backup,
    Worlds,
    Create {
        name: String,
        region: String,
        map: String,
        settings: crate::api::world_creation::WorldCreation,
    },
    Load {
        name: String,
        advanced: bool,
    },
    AutoLoad(String),
    Save(String),
    Upload {
        name: String,
        path: PathBuf,
    },
    Download {
        name: String,
        path: PathBuf,
    },
    ReadOptions,
    ReadNetworkTuning,
    ApplyNetworkTuning(network_tuning::Patch, String),
    ReviewForwarding,
    EnableForwarding(u64),
    ReleaseForwarding,
    ApplyOptions(BTreeMap<String, String>, ServerOptions),
    QueueLiveOptions(live_queue::Selection, live_queue::Changes),
    RearmLiveOptions(live_queue::Record),
    DiscardLiveOptions(live_queue::Record),
    Console(String),
}

pub struct Handle {
    pub tx: mpsc::Sender<Action>,
    pub view: Arc<Mutex<Arc<View>>>,
    pub log: Log,
}

impl Action {
    fn progress(&self) -> &'static str {
        match self {
            Self::Refresh => "Inspecting the installation",
            Self::Configure(_) => "Saving preferences",
            Self::Start(_) => "Launching the server",
            Self::CancelRetry => "Canceling the scheduled restart",
            Self::Stop { .. } => "Requesting graceful shutdown",
            Self::ForceStop(_) => "Force stopping the local server",
            Self::ObservePin => "Inspecting the local certificate",
            Self::TrustPin(_) | Self::ForgetPin => "Updating certificate trust",
            Self::Token(_) => "Verifying the application token",
            Self::Disconnect => "Clearing the session token",
            Self::CheckLocalSetup => "Checking whether the server already has an administrator",
            Self::SetupLocalApi { .. } => "Connecting the local server",
            Self::RenameServer { .. } => "Renaming the game server",
            Self::SetJoinPassword { .. } => "Updating the player join password",
            Self::ChangeAdminPassword { .. } => "Changing the administrator password",
            Self::PrepareSteamCmd => "Preparing SteamCMD",
            #[cfg(windows)]
            Self::PrepareGameRuntime => "Preparing Microsoft Visual C++ for the game server",
            Self::CheckSteam | Self::Update { .. } => "Checking Steam",
            Self::InstallServerFirstRun => "Preparing the first server install",
            Self::EnableServerMods { .. } => "Preparing selected server mods",
            Self::ReviewModStage(_) => "Reviewing the WindowsServer mod set",
            Self::StageMods(_) => "Staging WindowsServer mod packages",
            Self::ActivateStagedMods(_) => "Installing reviewed server mods",
            Self::ClearModStage => "Closing the package review",
            Self::ChangeMods(_, _) => "Applying the server mod selection",
            Self::Rollback(_) => "Restoring the version snapshot",
            Self::DeleteSnapshot { .. } => "Deleting the local version snapshot",
            Self::Recover => "Recovering the installation swap",
            Self::Backup => "Backing up saved data",
            Self::Worlds => "Reading the save inventory",
            Self::Create { .. } | Self::Load { .. } => "Requesting a world change",
            Self::AutoLoad(_) => "Setting the startup session",
            Self::Save(_) => "Saving the active world",
            Self::Upload { .. } => "Uploading the selected save",
            Self::Download { .. } => "Downloading the selected save",
            Self::ReadOptions => "Reading live options",
            Self::ReadNetworkTuning => "Reading configured server network limits",
            Self::ApplyNetworkTuning(_, _) => "Saving dedicated server network limits",
            Self::ReviewForwarding => "Checking the directly connected router",
            Self::EnableForwarding(_) => "Requesting temporary router forwarding",
            Self::ReleaseForwarding => "Removing SatisHost’s temporary router rules",
            Self::ApplyOptions(_, _) => "Applying changed options",
            Self::QueueLiveOptions(_, _) => "Saving game options to the queue",
            Self::RearmLiveOptions(_) => "Scheduling queued game options for review",
            Self::DiscardLiveOptions(_) => "Discarding queued game options",
            Self::Console(_) => "Running the diagnostic command",
            Self::ReviewSteamCmd(_) | Self::ReviewSteamCmdRetry => "Preparing SteamCMD setup",
            Self::InstallSteamCmd(_) => "Setting up SteamCMD",
            Self::CancelSteamCmd => "Cancelling SteamCMD setup",
            Self::RestoreSteamCmd(_) => "Restoring the previous SteamCMD selection",
        }
    }
}

impl Handle {
    pub fn spawn(data: PathBuf, override_root: Option<PathBuf>) -> Self {
        let (tx, rx) = mpsc::channel();
        let view = Arc::new(Mutex::new(Arc::new(View::default())));
        let log = Log::default();
        let shared = view.clone();
        let worker_log = log.clone();
        std::thread::spawn(move || {
            let result = (|| -> Result<_> {
                files::validate_managed_storage(&data, None)?;
                fs::create_dir_all(&data)?;
                let lock = File::options()
                    .read(true)
                    .write(true)
                    .create(true)
                    .truncate(false)
                    .open(data.join("hub.lock"))
                    .context("Open SatisHost's local state directory")?;
                fs2::FileExt::try_lock_exclusive(&lock)
                    .context("This SatisHost data directory is already in use")?;
                let config = Config::load(&data, override_root)?;
                files::validate_managed_storage(&data, Some(&config))?;
                Ok((lock, config))
            })();
            let (_lock, config) = match result {
                Ok(value) => value,
                Err(error) => {
                    *shared.lock().unwrap() = Arc::new(View {
                        blocked: true,
                        notice: format!("{error:#}"),
                        error: true,
                        ..View::default()
                    });
                    return;
                }
            };
            Worker::new(data, config, shared, worker_log).run(rx);
        });
        Self { tx, view, log }
    }
}

/// The native installer runs this worker in a hidden child and reads only its
/// sanitized status protocol. No game process is launched.
#[allow(dead_code)] // The GUI-only QA example includes the same worker.
pub(crate) fn install_from_setup(data: PathBuf, server: Option<PathBuf>) -> Result<()> {
    use std::io::{self, Write};
    let mut out = io::stdout().lock();
    let emit = |out: &mut io::StdoutLock<'_>, percent: Option<f32>, text: &str| -> Result<()> {
        let text = text.replace(['\r', '\n', '\t'], " ");
        let percent = percent.map_or_else(String::new, |p| format!("{p:.0}"));
        writeln!(out, "{percent}\t{text}")?;
        out.flush()?;
        Ok(())
    };
    emit(&mut out, None, "Checking the server folder and SteamCMD")?;
    let worker = Handle::spawn(data, server);
    let started = Instant::now();
    let mut request = None;
    let mut previous = None;
    loop {
        let view = worker.view.lock().unwrap().clone();
        if view.blocked || (view.error && !view.busy && !view.first_installing) {
            bail!("{}", view.notice);
        }
        if let Some(before) = request {
            if view.completed != before
                && !view.busy
                && !view.first_installing
                && !view.steam_setup.running()
            {
                ensure!(
                    view.install.ready(),
                    "The dedicated server did not finish installing. {}",
                    view.notice
                );
                emit(&mut out, Some(100.), "Dedicated server ready")?;
                return Ok(());
            }
            let status = crate::install_status::current(&view, &worker.log.recent(70));
            if previous.as_ref() != Some(&status) {
                emit(&mut out, status.percent, &status.label)?;
                previous = Some(status);
            }
        } else if view.observed_at.is_some() {
            if view.install.ready() && !view.interrupted {
                emit(
                    &mut out,
                    Some(100.),
                    "Existing dedicated server kept unchanged",
                )?;
                return Ok(());
            }
            ensure!(
                !view.interrupted,
                "Finish the interrupted maintenance in SatisHost before installing."
            );
            ensure!(
                !view.install.present,
                "Steam reports an incomplete server in {}. Use Steam maintenance to repair it or choose an empty server folder.",
                view.config.server.display()
            );
            worker
                .tx
                .send(Action::InstallServerFirstRun)
                .context("Could not start the server installation")?;
            request = Some(view.completed);
        }
        ensure!(
            started.elapsed() < Duration::from_secs(7_200),
            "Server installation timed out"
        );
        std::thread::sleep(Duration::from_millis(180));
    }
}

struct Stop {
    until: Instant,
    after: AfterStop,
}

enum SetupEvent {
    Phase(installer::Phase),
    Finished(Result<PathBuf, installer::Error>),
}

struct SetupJob {
    cancel: Arc<AtomicBool>,
    events: mpsc::Receiver<SetupEvent>,
}

impl Drop for SetupJob {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Release);
    }
}

const ADMIN_SESSION_TTL: Duration = Duration::from_secs(5 * 60);

/// Never copied into View or sent to the Windows credential store.
struct AdminSession {
    target: Endpoint,
    pin: String,
    until: Instant,
    token: Zeroizing<String>,
}

impl AdminSession {
    fn new(target: Endpoint, pin: String, token: Zeroizing<String>) -> Self {
        Self { target, pin, until: Instant::now() + ADMIN_SESSION_TTL, token }
    }

    fn matches(&self, target: Endpoint, pin: &str, now: Instant) -> bool {
        self.target == target && self.pin == pin && now < self.until
    }

    fn verify(&self, client: &Api) -> Result<()> {
        // Verify the exact privilege locally as well as checking signature/
        // lifetime against the pinned server. APIToken is not sufficient.
        ensure!(
            api::credential_role(&self.token).is_ok_and(|role| role == "Administrator"),
            "The active credential is not an Administrator session. No change was sent."
        );
        client.verify_token(&self.token, api::TokenPrivilege::Administrator)
            .context("Administrator session expired or could not be verified. Sign in again. No change was sent.")
    }
}

struct AdminReconnect {
    administrator: Zeroizing<String>,
    application: Zeroizing<String>,
}

enum AdminRotation {
    Unconfirmed,
    Changed(Option<AdminReconnect>),
}

struct Worker {
    data: PathBuf,
    view: View,
    shared: Arc<Mutex<Arc<View>>>,
    log: Log,
    scan: ProcessScan,
    owned: Option<OwnedRun>,
    tail: Option<Tail>,
    run_mode: Launch,
    launch_mod_revision: Option<String>,
    stop: Option<Stop>,
    deliberate_exit: bool,
    retry_at: Option<Instant>,
    failures: usize,
    auto_at: Instant,
    setup_job: Option<SetupJob>,
    first_install: Option<(PathBuf, Option<String>)>,
    staged_target: Option<(PathBuf, Option<u32>)>,
    loading_until: Option<Instant>,
    worlds_check: Option<(Endpoint, Instant)>,
    idle_since: Option<Instant>,
    token: Option<Zeroizing<String>>,
    admin_session: Option<AdminSession>,
    // If clearing the remembered credential fails, do not reopen it this session.
    skipped_auth_records: BTreeSet<u16>,
    api: Option<Api>,
    api_endpoint: Option<Endpoint>,
    setup_target: Option<(Endpoint, String, SetupState)>,
    forwarding: Option<forwarding::Session>,
}

pub fn validate_password(password: &str, minimum: usize) -> Result<()> {
    ensure!(
        (minimum..=128).contains(&password.chars().count())
            && !password.chars().any(char::is_control),
        "Enter a password between {minimum} and 128 characters without line breaks or control characters"
    );
    Ok(())
}

impl Worker {
    fn new(data: PathBuf, config: Config, shared: Arc<Mutex<Arc<View>>>, log: Log) -> Self {
        Self {
            data,
            view: View {
                config,
                ..Default::default()
            },
            shared,
            log,
            scan: ProcessScan::default(),
            owned: None,
            tail: None,
            run_mode: Launch::Vanilla,
            launch_mod_revision: None,
            stop: None,
            deliberate_exit: false,
            retry_at: None,
            failures: 0,
            auto_at: Instant::now() + Duration::from_secs(120),
            setup_job: None,
            first_install: None,
            staged_target: None,
            loading_until: None,
            worlds_check: None,
            idle_since: None,
            token: None,
            admin_session: None,
            skipped_auth_records: BTreeSet::new(),
            api: None,
            api_endpoint: None,
            setup_target: None,
            forwarding: None,
        }
    }

    fn run(mut self, rx: mpsc::Receiver<Action>) {
        self.log.add(
            "HUB",
            "SatisHost started · inspecting the selected installation",
        );
        match live_queue::Record::read(&self.data) {
            Ok(queue) => self.view.live_queue = queue,
            Err(_) => {
                let issue = "The queued settings file could not be read. It was left unchanged.";
                self.view.live_queue_issue = Some(issue.into());
                self.log.add("HUB", issue);
            }
        }
        self.refresh();
        if let Ok(store) = installer::Store::open(&self.data, &self.view.config)
            && let Ok(Some(plan)) = store.pending()
            && self.view.config.steam.as_ref() != Some(&plan.destination(&self.data))
        {
            self.view.steam_setup = installer::Status::Interrupted(plan);
        }
        self.poll();
        let mut due = Instant::now() + Duration::from_secs(2);
        loop {
            self.publish();
            let delay = due.saturating_duration_since(Instant::now());
            let delay = if self.setup_job.is_some() {
                delay.min(Duration::from_millis(100))
            } else {
                delay
            };
            match rx.recv_timeout(delay) {
                Ok(action) => {
                    self.view.busy = true;
                    self.view.notice = action.progress().into();
                    self.view.error = false;
                    self.publish();
                    if let Err(error) = self.execute(action) {
                        self.report_error(error);
                    }
                    self.view.busy = false;
                    self.view.completed += 1;
                    due = Instant::now();
                }
                Err(mpsc::RecvTimeoutError::Disconnected) => break,
                Err(mpsc::RecvTimeoutError::Timeout) => {}
            }
            self.poll_setup();
            if Instant::now() >= due {
                self.poll();
                due = Instant::now() + Duration::from_secs(2);
            }
        }
    }

    fn publish(&mut self) {
        self.view.has_token = self.token.is_some();
        if self.admin_session.as_ref().is_some_and(|session| {
            self.stop.is_some()
                || !matches!(self.view.link, Link::Connected | Link::Loading)
                || !self.view.password_target.is_some_and(|target| {
                    self.view.config.pins.get(&self.view.config.port).is_some_and(|pin| {
                        session.matches(target, pin, Instant::now())
                    })
                })
        }) {
            self.admin_session = None;
        }
        self.view.admin_session_until = self.admin_session.as_ref()
            .map(|session| (session.target, session.until));
        self.view.live_queue_matches = self
            .view
            .live_queue
            .as_ref()
            .is_some_and(|record| record.matches(&self.view.config));
        self.view.retry = self.retry_at.map(|at| {
            at.saturating_duration_since(Instant::now())
                .as_secs()
                .saturating_add(1)
        });
        self.view.stopping = self.stop.is_some();
        *self.shared.lock().unwrap() = Arc::new(self.view.clone());
    }

    fn say(&mut self, text: impl Into<String>) {
        self.view.notice = text.into();
        self.view.error = false;
        self.log.add("HUB", &self.view.notice);
    }

    fn report_error(&mut self, error: anyhow::Error) {
        self.view.notice = format!("{error:#}");
        self.view.error = true;
        self.log.add("HUB", &self.view.notice);
    }

    fn refresh(&mut self) {
        self.refresh_steam();
        let config = &self.view.config;
        self.view.install = files::inspect(&config.server);
        self.view.has_saved_server_profile = config.has_saved_server_profile();
        #[cfg(windows)]
        {
            let engine = config.server.join("Engine/Binaries/Win64");
            let genuine = engine
                .join("FactoryServer-Win64-Shipping-Cmd.exe")
                .is_file()
                || engine.join("FactoryServer-Win64-Shipping.exe").is_file();
            self.view.game_runtime = genuine.then(|| crate::prerequisites::inspect(&config.server));
        }
        self.view.inventory = files::mods(&config.server, files::ficsit_records().as_deref());
        self.view.mod_controls = None;
        self.view.mod_controls_issue = None;
        if self.view.install.present {
            match mod_control::inspect(&config.server) {
                Ok(controls) => self.view.mod_controls = Some(controls),
                Err(error) => self.view.mod_controls_issue = Some(format!("{error:#}")),
            }
        }
        match Store::for_root(&config.server) {
            Ok(store) => {
                self.view.interrupted = store.interrupted();
                match store.snapshots() {
                    Ok(snapshots) => self.view.snapshots = snapshots,
                    Err(error) => self.report_error(error.context("Read version snapshots")),
                }
            }
            Err(error) => self.report_error(error.context("Inspect maintenance storage")),
        }
    }

    fn refresh_steam(&mut self) {
        let selected = steam::discover(&self.data, self.view.config.steam.as_deref());
        self.view.steam_restore = selected
            .as_ref()
            .filter(|exe| exe.overridden)
            .and_then(|exe| {
                installer::Store::open(&self.data, &self.view.config)
                    .ok()?
                    .restore(&exe.path)
            });
        if self.view.steam != selected {
            self.view.steam = selected;
            self.view.steam_check = steam::Check::Unchecked;
            self.view.branches.clear();
        }
    }

    fn first_install_guard(&mut self) -> Result<()> {
        self.stopped()?;
        self.refresh();
        ensure!(
            !self.view.interrupted,
            "Recover previous maintenance before installing"
        );
        pristine_install_root(&self.view.config.server)
    }

    fn install_server_first_run(&mut self) -> Result<()> {
        self.first_install_guard()?;
        if self
            .view
            .steam
            .as_ref()
            .is_some_and(|tool| tool.file.is_ok())
        {
            self.view.first_installing = true;
            let result = self.run_update(false);
            self.view.first_installing = false;
            return result;
        }
        let intent = if self.view.steam.is_some() {
            installer::Intent::Repair
        } else {
            installer::Intent::Install
        };
        self.review_setup(intent)?;
        let installer::Status::Review(plan) = &self.view.steam_setup else {
            bail!("SteamCMD setup review was not prepared")
        };
        let id = plan.id.clone();
        self.start_setup(&id)?;
        self.first_install = Some((
            self.view.config.server.clone(),
            self.view.config.beta.clone(),
        ));
        self.view.first_installing = true;
        self.say("Installing Valve SteamCMD first; the server download follows automatically");
        Ok(())
    }

    fn continue_first_install(&mut self, expected: (PathBuf, Option<String>)) -> Result<()> {
        ensure!(
            files::same_path(&self.view.config.server, &expected.0)
                && self.view.config.beta == expected.1,
            "The installation target changed while SteamCMD was being prepared"
        );
        self.first_install_guard()?;
        self.say("SteamCMD verified; downloading the dedicated server");
        self.run_update(false)
    }

    fn review_setup(&mut self, intent: installer::Intent) -> Result<()> {
        self.refresh_steam();
        installer::Store::open(&self.data, &self.view.config)?;
        let plan = installer::Plan::new(intent, &self.view.config, self.view.steam.as_ref())?;
        self.view.steam_setup = installer::Status::Review(plan);
        Ok(())
    }

    fn review_setup_retry(&mut self) -> Result<()> {
        let plan = match &self.view.steam_setup {
            installer::Status::Interrupted(plan)
            | installer::Status::Cancelled(plan)
            | installer::Status::Failed { plan, .. } => plan.clone(),
            _ => bail!("There is no SteamCMD setup to retry"),
        };
        self.refresh_steam();
        plan.check_selection(&self.view.config, self.view.steam.as_ref())?;
        self.view.steam_setup = installer::Status::Review(plan);
        Ok(())
    }

    fn start_setup(&mut self, id: &str) -> Result<()> {
        let installer::Status::Review(plan) = &self.view.steam_setup else {
            bail!("Review the SteamCMD setup plan first")
        };
        ensure!(plan.id == id, "The SteamCMD setup confirmation expired");
        let plan = plan.clone();
        self.refresh_steam();
        plan.check_selection(&self.view.config, self.view.steam.as_ref())?;
        let store = installer::Store::open(&self.data, &self.view.config)?;
        let (send, events) = mpsc::channel();
        let cancel = Arc::new(AtomicBool::new(false));
        let stop = cancel.clone();
        let requested = plan.clone();
        std::thread::Builder::new()
            .name("steamcmd-setup".into())
            .spawn(move || {
                let result = installer::setup(&store, &requested, &stop, |phase| {
                    let _ = send.send(SetupEvent::Phase(phase));
                });
                let _ = send.send(SetupEvent::Finished(result));
            })
            .context("Start the SteamCMD setup worker")?;
        self.setup_job = Some(SetupJob { cancel, events });
        self.view.steam_setup = installer::Status::Running {
            plan,
            phase: installer::Phase::Preparing,
            cancelling: false,
        };
        self.say("SteamCMD setup started in SatisHost app data");
        Ok(())
    }

    fn cancel_setup(&mut self) {
        if let Some(job) = &self.setup_job {
            job.cancel.store(true, Ordering::Release);
            if let installer::Status::Running { cancelling, .. } = &mut self.view.steam_setup {
                *cancelling = true;
            }
        } else if matches!(self.view.steam_setup, installer::Status::Review(_)) {
            self.view.steam_setup = installer::Status::Idle;
        }
    }

    fn poll_setup(&mut self) {
        let Some(job) = &self.setup_job else { return };
        let mut finished = None;
        loop {
            match job.events.try_recv() {
                Ok(SetupEvent::Phase(next)) => {
                    if let installer::Status::Running { phase, .. } = &mut self.view.steam_setup {
                        *phase = next;
                    }
                }
                Ok(SetupEvent::Finished(result)) => {
                    finished = Some(result);
                    break;
                }
                Err(mpsc::TryRecvError::Empty) => break,
                Err(mpsc::TryRecvError::Disconnected) => {
                    finished = Some(Err(installer::Error::new(
                        installer::ErrorKind::Storage,
                        "The SteamCMD setup worker stopped unexpectedly.",
                    )));
                    break;
                }
            }
        }
        let Some(result) = finished else { return };
        let cancelled = job.cancel.load(Ordering::Acquire);
        self.setup_job = None;
        let first_install = self.first_install.take();
        let installer::Status::Running { plan, .. } = &self.view.steam_setup else {
            self.view.first_installing = false;
            return;
        };
        let plan = plan.clone();

        if cancelled
            || result
                .as_ref()
                .is_err_and(|error| error.kind == installer::ErrorKind::Cancelled)
        {
            self.view.steam_setup = installer::Status::Cancelled(plan);
            self.view.first_installing = false;
            self.say("SteamCMD setup cancelled");
            return;
        }
        let result = result.and_then(|path| {
            self.view.steam_setup = installer::Status::Running {
                plan: plan.clone(),
                phase: installer::Phase::Activate,
                cancelling: false,
            };
            self.publish();
            self.refresh_steam();
            let store = installer::Store::open(&self.data, &self.view.config)?;
            self.view.config =
                store.activate(&plan, &self.view.config, self.view.steam.as_ref(), &path)?;
            // A stale journal can be ignored on startup once the selected copy was committed.
            if store.clear_pending(&plan).is_err() {
                self.log.add(
                    "HUB",
                    "SteamCMD selected. The completed setup journal could not be cleared.",
                );
            }
            Ok(path)
        });
        match result {
            Ok(path) => {
                self.refresh_steam();
                self.view.steam_setup = installer::Status::Ready(path);
                self.auto_at = self.auto_at.max(Instant::now() + Duration::from_secs(120));
                self.say("Valve SteamCMD installed and selected");
                if let Some(expected) = first_install {
                    if let Err(error) = self.continue_first_install(expected) {
                        self.report_error(
                            error.context("SteamCMD is ready; server installation did not finish"),
                        );
                    }
                    self.view.first_installing = false;
                }
            }
            Err(error) => {
                self.view.first_installing = false;
                self.view.steam_setup = installer::Status::Failed {
                    plan,
                    error: error.clone(),
                };
                self.report_error(error.into());
            }
        }
    }

    fn check_steam(&mut self) -> Result<PathBuf> {
        self.refresh_steam();
        let selected = self
            .view
            .steam
            .as_ref()
            .context("SteamCMD was not found. Browse for steamcmd.exe in Steam maintenance.")?;
        if let Err(error) = &selected.file {
            bail!("{error}");
        }
        let path = selected.path.clone();
        self.view.branches.clear();
        self.view.steam_check = steam::Check::Running;
        self.say("Checking Steam for available builds");
        self.log
            .add("HUB", format!("SteamCMD executable · {}", path.display()));
        self.publish();

        let result = steam::check(&path, &self.log);
        self.refresh_steam();
        ensure!(
            self.view
                .steam
                .as_ref()
                .is_some_and(|current| current.path == path && current.file.is_ok()),
            "The selected SteamCMD changed during the check. Review the selected path."
        );
        match result {
            Ok(branches) => {
                self.view.branches = branches;
                self.view.steam_check = steam::Check::Verified;
                Ok(path)
            }
            Err(error) => {
                self.view.steam_check = steam::Check::Failed(format!("{error:#}"));
                Err(error)
            }
        }
    }

    fn poll(&mut self) {
        self.view.processes = self.scan.scan(&self.view.config.server);
        self.view.resource_use = self.scan.resource_use(&self.view.processes);
        if let Some(run) = &mut self.owned {
            match run.observe(&self.view.processes) {
                Ok(Some(status)) => {
                    let uptime = run.launched.elapsed();
                    let lost_running_child = run.members.len() > 1;
                    self.log.add(
                        "HUB",
                        format!("Tracked server exited · launcher status {status}"),
                    );
                    self.owned = None;
                    self.launch_mod_revision = None;
                    self.tail = None;
                    if !self.deliberate_exit && self.stop.is_none() {
                        self.view.crash_sequence = self.view.crash_sequence.saturating_add(1);
                    }
                    if !self.deliberate_exit
                        && self.stop.is_none()
                        && (!status.success() || lost_running_child)
                        && self.view.config.auto_restart
                    {
                        if uptime >= Duration::from_secs(600) {
                            self.failures = 0;
                        }
                        if let Some(delay) = retry_delay(self.failures) {
                            self.failures += 1;
                            self.retry_at = Some(Instant::now() + delay);
                            self.say(format!(
                                "Unexpected exit. Retry {} of 5 in {} seconds",
                                self.failures,
                                delay.as_secs()
                            ));
                        } else {
                            self.report_error(anyhow!(
                                "Crash restart paused after five failures. Check the server log."
                            ));
                        }
                    } else if !self.deliberate_exit
                        && self.stop.is_none()
                        && (!status.success() || uptime < Duration::from_secs(15))
                    {
                        self.report_error(anyhow!(
                            "The server process exited after {} seconds ({status}). Open Logs and inspect the last game lines.",
                            uptime.as_secs()
                        ));
                    }
                }
                Ok(None) => {}
                Err(error) => self.report_error(error.context("Inspect tracked server")),
            }
        }
        self.view.booting = self
            .owned
            .as_ref()
            .is_some_and(|run| run.launched.elapsed() < Duration::from_secs(15));
        self.view.owned = self.owned.is_some();
        self.view.force_targets = Self::force_targets(&self.view.processes, self.owned.as_ref());
        if self.owned.is_none() && !self.view.processes.exact.is_empty() && self.tail.is_none() {
            let installed = self
                .view
                .config
                .server
                .join("FactoryGame/Saved/Logs/FactoryGame.log");
            let user = self.view.config.saved.join("Logs/FactoryGame.log");
            self.tail = Some(Tail::new(
                if installed.is_file() { installed } else { user },
                true,
            ));
        } else if self.owned.is_none() && self.view.processes.exact.is_empty() {
            self.tail = None;
        }
        if let Some(tail) = &mut self.tail {
            let _ = tail.poll(&self.log, "GAME LOG");
        }
        self.connection();
        self.poll_worlds();
        self.apply_queued_options();
        self.poll_forwarding();
        if let Some(stop) = self.stop.take() {
            if self.view.processes.stopped() && self.owned.is_none() {
                if self.view.install.ready() {
                    self.view.net_tuning = network_tuning::read(&self.view.config.server).ok();
                }
                self.say("Server stopped");
                let result = match stop.after {
                    AfterStop::Stay => Ok(()),
                    AfterStop::Restart(mode) => self.start(mode, false),
                    AfterStop::Update => self.run_update(false),
                };
                if let Err(error) = result {
                    self.report_error(error);
                }
            } else if Instant::now() >= stop.until {
                self.report_error(anyhow!(
                    "Shutdown was not confirmed after 90 seconds. Check the console."
                ));
            } else {
                self.stop = Some(stop);
            }
        }
        if self.retry_at.is_some_and(|at| Instant::now() >= at) {
            self.retry_at = None;
            if self.view.config.auto_restart
                && let Err(error) = self.start(self.run_mode, true)
            {
                self.report_error(error.context("Automatic restart paused"));
            }
        }
        if Instant::now() >= self.auto_at {
            self.auto_at = Instant::now() + Duration::from_secs(30 * 60);
            if self.view.config.auto_update {
                self.refresh_steam();
            }
            if self.can_auto_update()
                && let Err(error) = self.run_update(true)
            {
                self.report_error(error.context("Automatic update deferred"));
            }
        }
    }

    fn forwarding_route(&self) -> Result<(Ipv4Addr, Ipv4Addr)> {
        listeners::gateway_route(self.view.config.effective_bind())
    }

    fn forwarding_ports(&mut self, local: Ipv4Addr) -> Result<Vec<Port>> {
        use crate::files::network::AccessMode;
        ensure!(
            self.view.config.access_mode() == AccessMode::Internet,
            "Save Internet mode before requesting router forwarding"
        );
        ensure!(
            matches!(self.view.link, Link::Connected) && self.stop.is_none(),
            "Start and connect the server in SatisHost first"
        );
        let endpoint = self.endpoint()?;
        ensure!(
            self.owned
                .as_ref()
                .is_some_and(|run| run.owns(endpoint.instance)),
            "Only a server started by this SatisHost session can use its temporary router rules"
        );
        let config = &self.view.config;
        let mut ports = vec![
            Port {
                protocol: Protocol::Tcp,
                external: config.port,
                internal: config.port,
            },
            Port {
                protocol: Protocol::Udp,
                external: config.port,
                internal: config.port,
            },
        ];
        let changelist = self.view.install.changelist
            .or_else(|| self.view.query.as_ref().map(|query| query.changelist))
            .context("Could not determine which ports this game version requires. Use manual forwarding.")?;
        if let Some(internal) = config.reliable_port_for(Some(changelist)) {
            let external = config.external_reliable_port.unwrap_or(internal);
            ensure!(
                internal != config.port && external != config.port,
                "The reliable and game ports overlap. Set a distinct verified reliable port before automatic forwarding."
            );
            ports.push(Port {
                protocol: Protocol::Tcp,
                internal,
                external,
            });
        }
        let live = listeners::bindings()?;
        let world_loaded = self.view.game.as_ref().and_then(|game| game.is_game_running) == Some(true);
        for port in &ports {
            if port.internal != config.port && !world_loaded
                && !live.iter().any(|binding| binding.pid == endpoint.instance.pid
                    && binding.protocol == port.protocol
                    && binding.port == port.internal && binding.covers_ipv4(local))
            {
                bail!("Load a world first. The game has not opened its reliable TCP port {} yet. Then check the router again.", port.internal);
            }
            ensure!(
                live.iter()
                    .any(|binding| binding.pid == endpoint.instance.pid
                        && binding.protocol == port.protocol
                        && binding.port == port.internal
                        && binding.covers_ipv4(local)),
                "The server has not been observed using {} {} on {local}. Check Logs for the reliable-port fallback before forwarding.",
                port.internal,
                port.protocol
            );
            ensure!(
                live.iter()
                    .filter(|binding| binding.protocol == port.protocol
                        && binding.port == port.internal
                        && binding.covers_ipv4(local))
                    .all(|binding| binding.pid == endpoint.instance.pid),
                "Another process also appears to use {} {} on {local}. No router rule was opened.",
                port.internal,
                port.protocol
            );
        }
        Ok(ports)
    }

    fn poll_forwarding(&mut self) {
        let Some(mut session) = self.forwarding.take() else {
            return;
        };
        let status = session.status();
        let route = (status.local, status.router);
        if status.has_owned {
            if !self
                .forwarding_route()
                .is_ok_and(|current| current == route)
            {
                // Do not send new requests to a gateway after an adapter or route change.
                // Previous finite leases are no longer renewed and will age out.
                session.suspend();
                session.forget_expired();
            } else {
                let alive =
                    self.owned.is_some() && !self.view.processes.stopped() && self.stop.is_none();
                let valid = alive
                    && (!session.due()
                        || self.forwarding_ports(status.local).is_ok_and(|ports| {
                            ports.iter().eq(status.ports.iter().map(|(port, _)| port))
                        }));
                if let Err(error) = session.refresh_if_due(valid) {
                    self.report_error(error.context("Temporary router rules"));
                }
            }
        }
        self.view.router_status = Some(session.status());
        self.forwarding = Some(session);
    }

    fn can_auto_update(&self) -> bool {
        self.view.config.auto_update
            && self.setup_job.is_none()
            && !matches!(self.view.steam_setup, installer::Status::Review(_))
            && self.view.steam.as_ref().is_some_and(|exe| exe.file.is_ok())
            && !matches!(self.view.steam_check, steam::Check::Failed(_))
            && self.view.config.beta.is_none()
            && self.view.install.branch.as_deref() == Some("public")
            && self.view.install.build.is_some()
            && self.view.processes.stopped()
            && self.owned.is_none()
            && self.stop.is_none()
            && self.retry_at.is_none()
            && !self.view.inventory.has_entries
            && !self.view.interrupted
    }

    fn connection(&mut self) {
        self.view.game = None;
        self.view.health = None;
        self.view.idle_ready = false;
        self.view.query = None;
        self.view.can_setup_connection = false;
        let port = self.view.config.port;
        self.view.local_ipv4 = listeners::local_ipv4().unwrap_or_default();
        let sockets = listeners::bindings();
        self.view.port_taken = sockets
            .as_ref()
            .is_ok_and(|bindings| bindings.iter().any(|binding| binding.port == port));
        let has_target = !self.view.processes.exact.is_empty() || self.owned.is_some();
        let endpoint = sockets.as_ref().ok().and_then(|sockets| {
            listeners::select_managed(
                sockets,
                &self.view.processes,
                &self.view.local_ipv4,
                self.view.config.effective_bind(),
                port,
            )
        });
        if self
            .setup_target
            .as_ref()
            .is_some_and(|(target, _, _)| Some(*target) != endpoint)
        {
            self.setup_target = None;
            self.view.setup_state = SetupState::Unknown;
        }
        self.view.network_management = endpoint.map(|endpoint| endpoint.socket);
        self.view.password_target = endpoint;
        self.view.network_bindings = sockets.ok().map(|sockets| {
            sockets
                .into_iter()
                .filter(|binding| {
                    self.view
                        .processes
                        .exact
                        .iter()
                        .any(|seen| seen.instance.pid == binding.pid)
                })
                .collect()
        });
        let instance = endpoint.map(|endpoint| endpoint.instance);
        let link = if !has_target {
            if self.view.processes.inaccessible || self.view.port_taken {
                Link::Unverified
            } else {
                Link::Offline
            }
        } else {
            let owned_endpoint = instance
                .is_some_and(|instance| self.owned.as_ref().is_some_and(|run| run.owns(instance)));
            self.view.query = endpoint.and_then(|endpoint| {
                self.view
                    .network_bindings
                    .as_ref()
                    .is_some_and(|bindings| {
                        bindings.iter().any(|binding| {
                            binding.pid == endpoint.instance.pid
                                && binding.protocol == Protocol::Udp
                                && binding.port == port
                                && binding.covers(*endpoint.socket.ip())
                        })
                    })
                    .then(|| api::query(endpoint.socket).ok())
                    .flatten()
            });
            if self
                .view
                .query
                .as_ref()
                .is_some_and(|query| query.state == 2)
            {
                Link::Loading
            } else if instance.is_none() {
                if self.view.port_taken {
                    Link::Unverified
                } else {
                    self.unavailable()
                }
            } else if !self.view.config.pins.contains_key(&port) {
                if owned_endpoint {
                    // Profile loading may leave a TCP listener available before
                    // the game can complete a TLS handshake. Never advertise that
                    // password setup is ready from a socket alone.
                    let socket = endpoint.expect("verified endpoint").socket;
                    let ready = api::probe_fingerprint(socket)
                        .and_then(|pin| Api::new(socket, &pin))
                        .and_then(|api| {
                            api.call(None, "HealthCheck", Some(json!({"ClientCustomData":""})))
                        })
                        .is_ok();
                    self.view.can_setup_connection = ready;
                    if ready {
                        Link::NeedsPin
                    } else {
                        self.unavailable()
                    }
                } else {
                    Link::NeedsPin
                }
            } else if self
                .ensure_api(endpoint.expect("verified endpoint"))
                .is_err()
            {
                Link::Untrusted
            } else {
                let api = self.api.as_ref().unwrap();
                match api.call(None, "HealthCheck", Some(json!({ "ClientCustomData": "" }))) {
                    Ok(health) => {
                        self.view.can_setup_connection = owned_endpoint;
                        self.view.health = health["health"]
                            .as_str()
                            .or_else(|| health["Health"].as_str())
                            .map(str::to_string);
                        if let Some(token) = &self.token {
                            match api::game_state(api, token) {
                                Ok(game) => {
                                    if self.loading_until.take().is_some() {
                                        self.worlds_check = None;
                                    }
                                    self.view.game = Some(game);
                                    Link::Connected
                                }
                                Err(error)
                                    if error.downcast_ref::<api::TransportFailure>().is_some() =>
                                {
                                    self.unavailable()
                                }
                                Err(_) => Link::TokenRejected,
                            }
                        } else {
                            self.loading_until = None;
                            Link::TokenNeeded
                        }
                    }
                    Err(error)
                        if error
                            .downcast_ref::<api::TransportFailure>()
                            .is_some_and(|error| error.pin_mismatch) =>
                    {
                        Link::Untrusted
                    }
                    Err(_) => self.unavailable(),
                }
            }
        };
        let idle = matches!(link, Link::Connected)
            && self
                .owned
                .as_ref()
                .is_some_and(|run| instance.is_some_and(|id| run.owns(id)))
            && self
                .view
                .game
                .as_ref()
                .and_then(|game| game.num_connected_players)
                == Some(0);
        match (idle, self.idle_since) {
            (true, Some(since)) => {
                self.view.idle_ready = since.elapsed() >= Duration::from_secs(30)
            }
            (true, None) => self.idle_since = Some(Instant::now()),
            (false, _) => self.idle_since = None,
        }
        self.view.link = link;
        self.view.observed_at = Some(Instant::now());
    }

    fn replace_live_queue(&mut self, new: Option<live_queue::Record>) -> Result<()> {
        ensure!(
            self.view.live_queue_issue.is_none(),
            "The existing settings queue could not be read"
        );
        ensure!(
            live_queue::Record::read(&self.data)? == self.view.live_queue,
            "The settings queue changed on disk. Restart SatisHost to review it."
        );
        live_queue::Record::write(new.as_ref(), &self.data)?;
        self.view.live_queue = new;
        Ok(())
    }

    fn apply_queued_options(&mut self) {
        if !matches!(self.view.link, Link::Connected)
            || self.stop.is_some()
            || self.view.interrupted
            || self.view.live_queue_issue.is_some()
        {
            return;
        }
        let Some(record) = self
            .view
            .live_queue
            .clone()
            .filter(|record| record.armed && record.matches(&self.view.config))
        else {
            return;
        };

        // Persist the one-shot boundary first. If a connection fails mid-write,
        // leave the queue visible instead of silently retrying on every poll.
        let mut disarmed = record.clone();
        disarmed.armed = false;
        if let Err(error) = self.replace_live_queue(Some(disarmed)) {
            self.view.live_queue_issue =
                Some("Could not safely update the settings queue. No changes were sent.".into());
            self.report_error(error.context("Queued game options left unchanged"));
            return;
        }
        let result = (|| -> Result<bool> {
            let expected = self.endpoint()?;
            ensure!(
                self.api_endpoint == Some(expected),
                "The verified local server changed before applying the queue"
            );
            let latest: ServerOptions =
                serde_json::from_value(self.call("GetServerOptions", None)?)?;
            self.view.options = Some(latest.clone());
            let changes = live_queue::verified_changes(&record, &latest)?;
            let quality_changed = changes.contains_key("FG.NetworkQuality");
            let changed = !changes.is_empty();
            if changed {
                ensure!(
                    self.endpoint()? == expected,
                    "The server changed during review"
                );
                // Even a transport error can mean the game accepted the preset.
                if quality_changed {
                    self.view.net_tuning = None;
                }
                self.call(
                    "ApplyServerOptions",
                    Some(json!({"UpdatedServerOptions":changes})),
                )?;
                let latest: ServerOptions =
                    serde_json::from_value(self.call("GetServerOptions", None)?)?;
                let confirmed = live_queue::confirmed(&latest, &changes);
                self.view.options = Some(latest);
                ensure!(
                    confirmed,
                    "The game did not confirm every change. Review current and pending values before retrying."
                );
            }
            self.replace_live_queue(None)?;
            Ok(changed)
        })();
        match result {
            Ok(true) => self.say("Queued options accepted. Check current and pending values."),
            Ok(false) => self.say("Queued values were already configured on this server."),
            Err(error) => self.report_error(error.context("Queued game options need review")),
        }
    }

    fn unavailable(&self) -> Link {
        if self.loading_until.is_some_and(|time| time > Instant::now()) {
            Link::Loading
        } else if self.view.booting {
            Link::Starting
        } else {
            Link::Unreachable
        }
    }

    fn ensure_api(&mut self, endpoint: Endpoint) -> Result<()> {
        if self.api.is_none() || self.api_endpoint != Some(endpoint) {
            self.api = None;
            self.api_endpoint = None;
            let port = self.view.config.port;
            let pin = self
                .view
                .config
                .pins
                .get(&port)
                .context("Verify and pin the local server certificate first")?;
            self.api = Some(Api::new(endpoint.socket, pin)?);
            self.api_endpoint = Some(endpoint);
            if self.token.is_none() && !self.skipped_auth_records.contains(&port) {
                match api::credentials::load(&self.data, port, &self.view.config.server, pin) {
                    Ok(token) => self.token = token,
                    Err(_) => self.log.add(
                        "HUB",
                        "Could not read the Windows-protected connection. Reconnect in Settings.",
                    ),
                }
            }
        }
        Ok(())
    }

    fn endpoint(&mut self) -> Result<Endpoint> {
        self.view.processes = self.scan.scan(&self.view.config.server);
        listeners::select_managed(
            &listeners::bindings()?,
            &self.view.processes,
            &listeners::local_ipv4().unwrap_or_default(),
            self.view.config.effective_bind(),
            self.view.config.port,
        )
        .context("The local HTTPS listener could not be matched to the selected server executable")
    }

    fn authed(&mut self) -> Result<(&Api, &str)> {
        let endpoint = self.endpoint()?;
        self.ensure_api(endpoint)?;
        let token = self
            .token
            .as_ref()
            .context("Connect an application token first")?;
        Ok((self.api.as_ref().unwrap(), token.as_str()))
    }

    fn call(&mut self, function: &str, data: Option<Value>) -> Result<Value> {
        let (api, token) = self.authed()?;
        api.call(Some(token), function, data)
    }

    fn local_setup_client(&mut self) -> Result<(Endpoint, String, Api)> {
        let before = self.endpoint()?;
        ensure!(
            self.owned
                .as_ref()
                .is_some_and(|run| run.owns(before.instance)),
            "Start this installation from SatisHost before using the local setup"
        );
        let port = self.view.config.port;
        let pin = api::probe_fingerprint(before.socket)
            .context("The game's secure connection is not ready. If a world is loading, wait for it to finish, then check again.")?;
        ensure!(
            self.endpoint()? == before,
            "The local server restarted during setup"
        );
        if let Some(saved_pin) = self.view.config.pins.get(&port) {
            ensure!(
                saved_pin == &pin,
                "Certificate changed. Review its fingerprint in Settings first."
            );
        }
        let client = Api::new(before.socket, &pin)?;
        Ok((before, pin, client))
    }

    fn take_login_token(mut reply: Value) -> Result<Zeroizing<String>> {
        let key = if reply.get("authenticationToken").is_some() {
            "authenticationToken"
        } else {
            "AuthenticationToken"
        };
        let Value::String(token) = reply[key].take() else {
            bail!("The game did not return an administrator credential");
        };
        let token = Zeroizing::new(token);
        ensure!(
            api::credentials::valid_token(&token),
            "The game returned an invalid administrator credential"
        );
        Ok(token)
    }
    fn initial_admin(client: &Api) -> Result<Option<Zeroizing<String>>> {
        match client.call(
            None,
            "PasswordlessLogin",
            Some(json!({"MinimumPrivilegeLevel":"InitialAdmin"})),
        ) {
            Ok(reply) => {
                let initial = Self::take_login_token(reply)?;
                match api::credential_role(&initial)?.as_str() {
                    "InitialAdmin" => Ok(Some(initial)),
                    "Client" | "Administrator" => Ok(None),
                    _ => bail!("The server did not identify its administrator setup state"),
                }
            }
            Err(error) if api::game_error(&error, "passwordless_login_not_possible") => Ok(None),
            Err(error) => {
                Err(error).context("Could not determine whether this server is already set up")
            }
        }
    }

    fn check_local_setup(&mut self) -> Result<()> {
        self.setup_target = None;
        self.view.setup_state = SetupState::Unknown;
        let (before, pin, client) = self.local_setup_client()?;
        let state = if Self::initial_admin(&client)?.is_some() {
            SetupState::New
        } else {
            SetupState::Existing
        };
        ensure!(
            self.endpoint()? == before,
            "The local server changed during the setup check"
        );
        self.setup_target = Some((before, pin, state));
        self.view.setup_state = state;
        self.say(match state {
            SetupState::New => "New server. Choose an administrator password to finish setup.",
            SetupState::Existing => {
                "This server already has an administrator. Enter its existing admin password."
            }
            SetupState::Unknown => unreachable!(),
        });
        Ok(())
    }

    fn login_as_admin(client: &Api, password: &str) -> Result<Zeroizing<String>> {
        let result = client.call(
            None,
            "PasswordLogin",
            Some(json!({
                "MinimumPrivilegeLevel":"Administrator", "Password":password
            })),
        );
        let token = match result {
            Err(error) if api::game_error(&error, "wrong_password") => bail!(
                "The server rejected that administrator password. Check the same server and port in Satisfactory's Server Manager. The player join password is separate. Reinstalling SatisHost does not reset the game's administrator password."
            ),
            reply => Self::take_login_token(reply?)?,
        };
        ensure!(
            api::credential_role(&token).is_ok_and(|role| role == "Administrator"),
            "The game did not issue an administrator credential"
        );
        client.verify_token(&token, api::TokenPrivilege::Administrator)
            .context("The game did not grant administrator access. Use its administrator password, not the player join password.")?;
        Ok(token)
    }

    fn setup_local_api(&mut self, name: Option<&str>, password: &str) -> Result<()> {
        let expected = if name.is_some() {
            SetupState::New
        } else {
            SetupState::Existing
        };
        let (before, pin, client) = self.local_setup_client()?;
        ensure!(
            self.setup_target
                .as_ref()
                .is_some_and(|(target, cert, state)| *target == before
                    && cert == &pin
                    && *state == expected),
            "Check this server's administrator setup again before entering a password"
        );
        let initial = Self::initial_admin(&client)?;
        if initial.is_some() != name.is_some() {
            self.setup_target = None;
            self.view.setup_state = SetupState::Unknown;
            bail!(
                "The server's administrator setup changed. Check it again before entering a password."
            );
        }
        ensure!(
            self.endpoint()? == before,
            "The local server changed during setup"
        );
        validate_password(password, if name.is_some() { 8 } else { 1 })?;
        let port = self.view.config.port;
        // First claim is allowed only on a locally supervised server with a fresh
        // InitialAdmin challenge. Existing sign-in can never claim or change a password.
        let admin = if let (Some(name), Some(initial)) = (name, initial) {
            let name = name.trim();
            ensure!(
                (1..=64).contains(&name.chars().count()) && !name.chars().any(char::is_control),
                "Enter a server name between 1 and 64 characters"
            );
            let reply = client.call(
                Some(&initial),
                "ClaimServer",
                Some(json!({"ServerName":name, "AdminPassword":password})),
            );
            self.setup_target = None;
            self.view.setup_state = SetupState::Unknown;
            let mut reply = reply?;
            if reply.is_null() {
                Self::login_as_admin(&client, password)?
            } else {
                let token = Self::take_login_token(reply.take())?;
                ensure!(
                    api::credential_role(&token).is_ok_and(|role| role == "Administrator"),
                    "The game did not issue an administrator credential"
                );
                client.verify_token(&token, api::TokenPrivilege::Administrator)
                    .context("Setup was accepted, but the game could not verify the administrator credential. Check setup again and use the password you just chose.")?;
                token
            }
        } else {
            Self::login_as_admin(&client, password)?
        };
        ensure!(
            self.endpoint()? == before,
            "The local server changed during setup"
        );
        if !self.skipped_auth_records.contains(&port)
            && let Some(remembered) =
                api::credentials::load(&self.data, port, &self.view.config.server, &pin)
                    .ok()
                    .flatten()
            && client
                .verify_token(&remembered, api::TokenPrivilege::Application)
                .is_ok()
        {
            self.api = Some(client);
            self.api_endpoint = Some(before);
            self.token = Some(remembered);
            self.admin_session = Some(AdminSession::new(before, pin, admin));
            self.say("Local server connected with its existing Windows-protected credential");
            return Ok(());
        }
        let token = Self::issue_application_token(&client, &admin)?;
        ensure!(
            self.endpoint()? == before,
            "The local server changed before saving the connection"
        );
        let mut config = self.view.config.clone();
        config.pins.insert(port, pin.clone());
        files::atomic_json(&self.data.join("settings.json"), &config)?;
        self.view.config = config;
        self.view.pin_candidate = None;
        self.api = Some(client);
        self.api_endpoint = Some(before);
        let stored = self.store_application_token(port, &pin, token);
        self.admin_session = Some(AdminSession::new(before, pin, admin));
        if stored {
            self.say("Local server connected; Windows protects the application credential");
        } else {
            self.say(
                "Local server connected for this session; Windows could not store the credential",
            );
        }
        Ok(())
    }

    fn issue_application_token(client: &Api, admin: &str) -> Result<Zeroizing<String>> {
        let mut result = client.call(
            Some(admin),
            "RunCommand",
            Some(json!({"Command":"server.GenerateAPIToken"})),
        )?;
        let field = if result.get("commandResult").is_some() {
            "commandResult"
        } else {
            "CommandResult"
        };
        let Value::String(output) = result[field].take() else {
            bail!("The game did not return a new application token");
        };
        let output = Zeroizing::new(output);
        let token = api::application_token(&output)
            .context("The game returned no usable application token")?;
        ensure!(
            api::credential_role(token).is_ok_and(|role| role == "APIToken"),
            "The game did not issue an application credential"
        );
        client
            .verify_token(token, api::TokenPrivilege::Application)
            .context("Verify the issued application credential")?;
        Ok(Zeroizing::new(token.to_owned()))
    }

    /// Only the verified application token is persisted in this user's encrypted
    /// store. Passwords and the short Administrator session are never persisted.
    fn store_application_token(&mut self, port: u16, pin: &str, token: Zeroizing<String>) -> bool {
        let stored =
            api::credentials::save(&self.data, port, &self.view.config.server, pin, &token).is_ok();
        if stored {
            self.skipped_auth_records.remove(&port);
        }
        self.token = Some(token);
        stored
    }

    fn authorize_password_change(
        &mut self,
        client: &Api,
        target: Endpoint,
        pin: &str,
        password: Option<&str>,
    ) -> Result<AdminSession> {
        if let Some(password) = password {
            validate_password(password, 1)?;
            let token = Self::login_as_admin(client, password).context(
                "Could not verify the current administrator password. No change was sent."
            )?;
            return Ok(AdminSession::new(target, pin.to_owned(), token));
        }

        // Take the verified credential out while it is in use. A rejected or
        // uncertain request leaves no reusable in-memory authorization.
        let session = self.admin_session.take()
            .filter(|session| session.matches(target, pin, Instant::now()))
            .context("Administrator session expired or the server changed. Sign in again. No change was sent.")?;
        session.verify(client)?;
        ensure!(
            Instant::now() < session.until,
            "Administrator session expired. Sign in again. No change was sent."
        );
        Ok(session)
    }

    fn set_join_password(
        &mut self,
        target: Endpoint,
        admin: Option<&str>,
        player: Option<&str>,
    ) -> Result<()> {
        if let Some(password) = player {
            validate_password(password, 8)?;
            ensure!(
                Some(password) != admin,
                "Choose a player join password different from the administrator password."
            );
        }
        ensure!(
            matches!(self.view.link, Link::Connected),
            "Connect to this server before changing its player join password"
        );
        let before = self.endpoint()?;
        ensure!(
            before == target,
            "The selected server restarted or changed. Reopen the password form."
        );
        let pin = self.view.config.pins.get(&self.view.config.port)
            .context("Verify and pin the local server certificate first")?.clone();
        let client = Api::new(before.socket, &pin)?;
        let administrator = self.authorize_password_change(&client, before, &pin, admin)?;
        ensure!(
            self.endpoint()? == before && Instant::now() < administrator.until,
            "The server changed or administrator session expired before the password update"
        );
        let result = client.call(
            Some(&administrator.token),
            "SetClientPassword",
            Some(json!({"Password": player.unwrap_or_default()})),
        );
        if result
            .as_ref()
            .is_err_and(|error| api::game_error(error, "password_in_use"))
        {
            bail!(
                "The game requires a player join password different from the administrator password."
            );
        }
        result?;
        self.admin_session = Some(administrator);
        self.say(if player.is_some() {
            "Player join password saved by the game. Players may need to sign in again."
        } else {
            "Player join password removed. Players with network access can join without a password."
        });
        Ok(())
    }

    #[cfg(test)]
    fn rotate_admin_connection(
        client: &Api,
        current: &str,
        new: &str,
        require_same_endpoint: impl FnMut() -> Result<()>,
    ) -> Result<AdminRotation> {
        let admin = Self::login_as_admin(client, current).context(
            "Could not verify the current administrator password. No change was sent."
        )?;
        Self::rotate_authenticated_admin(client, admin, new, require_same_endpoint)
    }

    fn rotate_authenticated_admin(
        client: &Api,
        admin: Zeroizing<String>,
        new: &str,
        mut require_same_endpoint: impl FnMut() -> Result<()>,
    ) -> Result<AdminRotation> {
        require_same_endpoint()?;
        let reply = client.call(
            Some(&admin),
            "SetAdminPassword",
            Some(json!({"Password": new})),
        );
        drop(admin);
        match reply {
            Ok(mut reply) => {
                // Do not use a token supplied by this response: game versions
                // differ on whether it contains one. Prove the new password
                // through a fresh sign-in and scrub any unused response token.
                for field in ["authenticationToken", "AuthenticationToken"] {
                    if let Some(Value::String(token)) = reply.get_mut(field) {
                        token.zeroize();
                    }
                }
            }
            Err(error) => match api::admin_password_rejection(&error) {
                Some(message) => bail!("{message}"),
                None => return Ok(AdminRotation::Unconfirmed),
            },
        }
        let reconnect = (|| -> Result<AdminReconnect> {
            require_same_endpoint()?;
            let administrator = Self::login_as_admin(client, new)?;
            require_same_endpoint()?;
            let application = Self::issue_application_token(client, &administrator)?;
            require_same_endpoint()?;
            Ok(AdminReconnect { administrator, application })
        })();
        Ok(AdminRotation::Changed(reconnect.ok()))
    }

    fn change_admin_password(&mut self, target: Endpoint, current: Option<&str>, new: &str) -> Result<()> {
        validate_password(new, 8)?;
        ensure!(
            !new.trim().is_empty(),
            "The new administrator password cannot be blank."
        );
        ensure!(
            current != Some(new),
            "Choose a new administrator password different from the current one."
        );
        ensure!(
            matches!(self.view.link, Link::Connected),
            "Connect to this server before changing its administrator password"
        );
        let before = self.endpoint()?;
        ensure!(
            before == target,
            "The selected server restarted or changed. Reopen the password form."
        );
        let port = self.view.config.port;
        let pin = self
            .view
            .config
            .pins
            .get(&port)
            .context("Verify and pin the local server certificate first")?
            .clone();
        let client = Api::new(before.socket, &pin)?;
        let admin = self.authorize_password_change(&client, before, &pin, current)?;
        // The expiry matters for authorizing the change, not for reconnecting
        // with the new password once the old session has been invalidated.
        let mut first = true;
        let outcome = Self::rotate_authenticated_admin(&client, admin.token, new, || {
            ensure!(
                self.endpoint().is_ok_and(|endpoint| endpoint == before),
                "The selected server restarted or changed. Reopen the password form."
            );
            if first {
                ensure!(Instant::now() < admin.until, "Administrator session expired. No change was sent.");
                first = false;
            }
            Ok(())
        })?;
        self.admin_session = None;

        // Only alter local auth after the mutation is accepted or could have
        // reached the game. A rejected current password leaves it untouched.
        self.token = None;
        self.view.game = None;
        self.view.options = None;
        self.view.sessions = None;
        self.view.link = Link::TokenNeeded;
        let cleared = api::credentials::clear(&self.data, port).is_ok();
        if !cleared {
            self.skipped_auth_records.insert(port);
        }
        let storage_note = if cleared {
            ""
        } else {
            " Windows could not remove the saved credential; it will not be reused in this session."
        };
        match outcome {
            AdminRotation::Unconfirmed => bail!(
                "The game did not confirm the password change. It may already have applied. First check the new password in Satisfactory's Server Manager, then reconnect SatisHost.{storage_note}"
            ),
            AdminRotation::Changed(None) => bail!(
                "The game accepted the administrator password change, but SatisHost could not reconnect. Reconnect using the new administrator password.{storage_note}"
            ),
            AdminRotation::Changed(Some(tokens)) => {
                self.api = Some(client);
                self.api_endpoint = Some(before);
                let stored = self.store_application_token(port, &pin, tokens.application);
                self.admin_session = Some(AdminSession::new(before, pin, tokens.administrator));
                if stored {
                    self.say("Administrator password changed and SatisHost reconnected. Players and administrators may need to sign in again.");
                } else {
                    self.say(format!("Administrator password changed and SatisHost reconnected for this session. Windows could not store the new connection.{storage_note}"));
                }
            }
        }
        Ok(())
    }

    fn stopped(&mut self) -> Result<()> {
        guard_stopped(&mut self.scan, &self.view.config)?;
        ensure!(
            self.owned.is_none() && self.stop.is_none(),
            "Wait for the tracked server to exit"
        );
        Ok(())
    }

    fn start(&mut self, mode: Launch, retry: bool) -> Result<()> {
        self.stopped()?;
        self.refresh();
        ensure!(
            !self.view.interrupted,
            "Recover interrupted Steam maintenance before starting"
        );
        ensure!(
            self.view.install.present,
            "FactoryServer.exe was not found in the selected folder"
        );
        ensure!(
            self.view.install.state_flags.is_none_or(|flags| flags == 4),
            "Steam marks this installation incomplete. Finish its maintenance before starting."
        );
        #[cfg(windows)]
        if let Some(runtime) = self.view.game_runtime
            && runtime.state == crate::prerequisites::State::Missing
        {
            bail!("{}", runtime.message());
        }
        match mode {
            Launch::Vanilla => ensure!(
                !self.view.inventory.has_entries,
                "The installation has mod files. Select an unmodded server or approve an as-installed launch."
            ),
            Launch::Modded => ensure!(
                self.view.inventory.has_entries,
                "No mod files were detected. Use the vanilla start action."
            ),
        }
        if files::managed_root_for_data(&self.data).is_some() {
            ensure!(
                process::native_server_exe(&self.view.config.server).is_some(),
                "The native server executable is missing in {}. Verify or reinstall the dedicated server before starting it.",
                self.view.config.server.display()
            );
        }
        let mods = mod_control::before_start(&self.view.config, self.view.install.changelist)?;
        self.stopped()?;
        if !retry {
            self.failures = 0;
        }
        if let Some(bind) = self.view.config.effective_bind()
            && bind != Ipv4Addr::LOCALHOST
        {
            ensure!(
                listeners::local_ipv4()?.contains(&bind),
                "The selected IPv4 bind address is not assigned to this PC. Choose another adapter in Settings."
            );
        }
        if let Some(port) = self.view.config.reliable_port {
            check_reliable_tcp(self.view.config.effective_bind(), port)?;
        }
        self.run_mode = mode;
        self.retry_at = None;
        self.deliberate_exit = false;
        let run = OwnedRun::start(
            &self.view.config,
            self.view.install.changelist,
            &self.data,
            &self.log,
        )?;
        self.launch_mod_revision = mods;
        self.tail = Some(Tail::new(run.log_path.clone(), false));
        self.owned = Some(run);
        self.view.owned = true;
        self.view.booting = true;
        self.say("Starting the selected installation");
        Ok(())
    }

    fn force_targets(processes: &Processes, owned: Option<&OwnedRun>) -> Vec<Instance> {
        let targets = processes.force_targets();
        if let Some(run) = owned {
            if targets.iter().all(|target| run.owns(*target)) {
                return targets;
            }
        } else if processes.is_single_server_tree() {
            return targets;
        }
        Vec::new()
    }

    fn force_stop(&mut self, reviewed: Vec<Instance>) -> Result<()> {
        let fresh = self.scan.scan(&self.view.config.server);
        ensure!(
            !reviewed.is_empty() && Self::force_targets(&fresh, self.owned.as_ref()) == reviewed,
            "The local server process changed. Review Force stop again."
        );
        self.retry_at = None;
        self.deliberate_exit = true;
        self.stop = None; // Do not trigger a pending restart or update after a force stop.
        process::force_stop(&self.view.config.server, &reviewed)?;
        self.stop = Some(Stop {
            until: Instant::now() + Duration::from_secs(90),
            after: AfterStop::Stay,
        });
        self.say("Force stop requested; waiting for Windows to confirm exit");
        Ok(())
    }

    fn shutdown(&mut self, external: bool, after: AfterStop) -> Result<()> {
        ensure!(self.stop.is_none(), "Shutdown already pending");
        let endpoint = self.endpoint()?;
        let owned = self
            .owned
            .as_ref()
            .is_some_and(|run| run.owns(endpoint.instance));
        ensure!(
            owned || external,
            "The API belongs to an externally started server. Approve an external stop."
        );
        ensure!(
            owned || matches!(after, AfterStop::Stay),
            "Restart and idle updates require a server launched by this hub"
        );
        {
            let (api, token) = self.authed()?;
            api.verify_token(token, api::TokenPrivilege::Application)?;
        }
        ensure!(
            self.endpoint()? == endpoint,
            "The local server changed during shutdown verification"
        );
        self.retry_at = None;
        self.deliberate_exit = true;
        match self.call("Shutdown", None) {
            Ok(_) => {
                self.stop = Some(Stop {
                    until: Instant::now() + Duration::from_secs(90),
                    after,
                });
                self.say("Graceful shutdown requested · waiting for process exit");
                Ok(())
            }
            Err(error) => {
                self.stop = Some(Stop {
                    until: Instant::now() + Duration::from_secs(90),
                    after: AfterStop::Stay,
                });
                Err(error.context("Shutdown was not acknowledged. Waiting for observed exit."))
            }
        }
    }

    fn configure(&mut self, mut config: Config) -> Result<()> {
        files::validate_managed_storage(&self.data, Some(&config))?;
        config.validate()?;
        let old = &self.view.config;
        let root_changed = !files::same_path(&config.server, &old.server);
        let endpoint_changed = root_changed
            || config.port != old.port
            || config.effective_bind() != old.effective_bind();
        let exposure_changed = endpoint_changed
            || config.access_mode() != old.access_mode()
            || config.reliable_port != old.reliable_port
            || config.external_reliable_port != old.external_reliable_port
            || config.disable_packet_routing != old.disable_packet_routing;
        if exposure_changed {
            ensure!(
                !self
                    .view
                    .router_status
                    .as_ref()
                    .is_some_and(|status| status.has_owned),
                "Close SatisHost’s temporary router rules before changing network settings"
            );
            ensure!(
                self.scan.scan(&old.server).stopped() && self.owned.is_none(),
                "Stop the currently selected server before changing how players connect"
            );
            if let Some(ip) = config.effective_bind().filter(|ip| !ip.is_loopback()) {
                ensure!(
                    listeners::local_ipv4()?.contains(&ip),
                    "The selected IPv4 address is not assigned to this PC."
                );
            }
        }
        if root_changed {
            self.view.net_tuning = None;
            self.view.staged_mod_plan = None;
            self.staged_target = None;
            config.pins.clear();
        } else {
            config.pins = old.pins.clone();
        }
        config.other = old.other.clone();
        files::atomic_json(&self.data.join("settings.json"), &config)?;
        if exposure_changed {
            self.forwarding = None;
            self.view.router_status = None;
            self.view.router_issue = None;
        }
        if endpoint_changed || config.saved != old.saved {
            self.view.local_saves.clear();
            self.view.local_saves_read = false;
            self.worlds_check = None;
        }
        if endpoint_changed {
            self.admin_session = None;
            self.token = None;
            self.api = None;
            self.view.pin_candidate = None;
            self.view.sessions = None;
            self.view.options = None;
            self.loading_until = None;
            if root_changed {
                self.view.staged_mod_plan = None;
                self.staged_target = None;
                self.tail = None;
            }
        }
        if root_changed || !config.auto_restart {
            self.retry_at = None;
        }
        self.view.config = config;
        self.refresh();
        self.say("Preferences saved");
        Ok(())
    }

    fn run_update(&mut self, automatic: bool) -> Result<()> {
        self.stopped()?;
        let config = self.view.config.clone();
        self.view.server_updating = true;
        self.view.busy = true;
        self.publish();
        let result = (|| -> Result<()> {
            let executable = self.check_steam()?;
            let target = steam::target(&config, &self.view.branches)?.clone();
            let current = files::inspect(&config.server);
            let branch = config.beta.as_deref().unwrap_or("public");
            if current.present
                && current.build.as_deref() == Some(&target.build)
                && current.branch.as_deref() == Some(branch)
                && current.state_flags == Some(4)
            {
                self.say(format!(
                    "Steam build {} is current on {branch}",
                    target.build
                ));
                return Ok(());
            }
            if automatic {
                self.refresh();
                ensure!(
                    self.can_auto_update()
                        && target.build.parse::<u64>()?
                            > current
                                .build
                                .as_deref()
                                .context("Installed build unknown")?
                                .parse::<u64>()?,
                    "Automatic maintenance needs a newer public build on a stopped vanilla installation"
                );
            }
            self.say(format!(
                "Preparing a staged install of Steam build {}",
                target.build
            ));
            self.publish();
            let store = Store::for_root(&config.server)?;
            store.update(&self.data, &config, &executable, &target, &self.log, || {
                guard_stopped(&mut self.scan, &config)
            })?;
            self.refresh();
            self.say(format!(
                "Installed Steam build {} · server stopped",
                target.build
            ));
            Ok(())
        })();
        self.view.server_updating = false;
        self.view.busy = false;
        self.refresh();
        if let Err(error) = &result
            && error.downcast_ref::<steam::ProcessExit>().is_some()
        {
            self.view.steam_check = steam::Check::Failed(format!("{error:#}"));
            self.view.branches.clear();
        }
        result
    }

    fn idle_update(&mut self) -> Result<()> {
        self.refresh();
        ensure!(
            !self.view.interrupted,
            "Recover interrupted maintenance first"
        );
        ensure!(
            self.view.idle_ready && self.owned.is_some(),
            "Idle update needs a hub-owned server and at least 30 seconds with zero players"
        );
        let config = self.view.config.clone();
        self.check_steam()?;
        let selected = steam::target(&config, &self.view.branches)?;
        let branch = config.beta.as_deref().unwrap_or("public");
        if self.view.install.build.as_deref() == Some(&selected.build)
            && self.view.install.branch.as_deref() == Some(branch)
        {
            self.say(format!(
                "Steam build {} is current on {branch}",
                selected.build
            ));
            return Ok(());
        }
        let before = self.endpoint()?;
        ensure!(
            self.owned.as_ref().unwrap().owns(before.instance),
            "Idle update requires the tracked server endpoint"
        );
        let (api, token) = self.authed()?;
        let state = api::game_state(api, token)?;
        ensure!(
            state.num_connected_players == Some(0),
            "Players are connected or the player count is unknown"
        );
        match state.is_game_running {
            Some(true) => {
                let name = format!("SatisHost_PreUpdate_{}", steam::timestamp()?);
                self.call("SaveGame", Some(json!({"SaveName":name})))?;
            }
            Some(false) => {}
            None => bail!("Game state is unknown"),
        }
        let (api, token) = self.authed()?;
        ensure!(
            api::game_state(api, token)?.num_connected_players == Some(0)
                && self.endpoint()? == before,
            "The server changed or a player joined"
        );
        self.shutdown(false, AfterStop::Update)
    }

    fn poll_worlds(&mut self) {
        if !self.view.local_saves_read && let Err(error) = self.list_local_saves() {
            self.log.add("HUB", format!("Could not scan local world saves: {error:#}"));
            self.view.local_saves_read = true;
        }
        let Some(endpoint) = self.api_endpoint.filter(|endpoint| {
            matches!(self.view.link, Link::Connected)
                && !self.view.stopping
                && self.view.password_target == Some(*endpoint)
        }) else {
            return;
        };
        if self.worlds_check.is_some_and(|(previous, at)| {
            previous == endpoint && at.elapsed() < Duration::from_secs(15)
        }) {
            return;
        }
        self.worlds_check = Some((endpoint, Instant::now()));
        if let Err(error) = self.list_server_sessions() {
            self.log.add("HUB", format!("Save library refresh failed: {error:#}"));
        }
    }

    fn list_local_saves(&mut self) -> Result<()> {
        let config = &self.view.config;
        let install_saved = config.server.join("FactoryGame/Saved");
        let mut local = api::local_save_files(&config.saved)?;
        if !files::same_path(&install_saved, &config.saved) {
            local.extend(api::local_save_files(&install_saved)?);
        }
        self.view.local_saves = local;
        self.view.local_saves_read = true;
        Ok(())
    }

    fn list_worlds(&mut self) -> Result<()> {
        let local = self.list_local_saves();
        self.list_server_sessions()?;
        local
    }

    fn list_server_sessions(&mut self) -> Result<()> {
        if matches!(self.view.link, Link::Connected) && self.token.is_some() {
            let value = self.call("EnumerateSessions", None)?;
            self.view.sessions =
                Some(serde_json::from_value(value).context("Decode server save list")?);
        }
        Ok(())
    }

    fn unique_save(&mut self, name: &str) -> Result<()> {
        let sessions: Sessions = serde_json::from_value(self.call("EnumerateSessions", None)?)?;
        ensure!(
            !sessions
                .sessions
                .iter()
                .flat_map(|session| &session.save_headers)
                .any(|save| {
                    let stem = save
                        .save_name
                        .rsplit_once('.')
                        .filter(|(_, ext)| ext.eq_ignore_ascii_case("sav"))
                        .map_or(save.save_name.as_str(), |(stem, _)| stem);
                    stem.eq_ignore_ascii_case(name)
                }),
            "A server save already uses this name"
        );
        Ok(())
    }

    fn loading_call(&mut self, function: &str, data: Value) -> Result<()> {
        match self.call(function, Some(data)) {
            Ok(_) => {
                self.loading_until = Some(Instant::now() + Duration::from_secs(120));
                self.say("World change accepted · HTTPS may pause while the game loads");
                Ok(())
            }
            Err(error) => {
                if error
                    .downcast_ref::<api::TransportFailure>()
                    .is_some_and(|error| !error.pin_mismatch)
                {
                    self.loading_until = Some(Instant::now() + Duration::from_secs(120));
                    return Err(error.context(
                        "The world change was not acknowledged. Check the session before retrying.",
                    ));
                }
                Err(error)
            }
        }
    }

    fn execute(&mut self, action: Action) -> Result<()> {
        if self.setup_job.is_some() && !matches!(action, Action::CancelSteamCmd | Action::Refresh) {
            bail!("Wait for SteamCMD setup to finish or cancel it");
        }
        if self.stop.is_some()
            && !matches!(
                action,
                Action::Refresh | Action::CancelRetry | Action::ForceStop(_)
            )
        {
            bail!("Wait for the shutdown to finish");
        }
        match action {
            Action::Refresh => {
                self.refresh();
                self.say("Installation refreshed");
            }
            Action::ReviewForwarding => {
                ensure!(
                    !self
                        .view
                        .router_status
                        .as_ref()
                        .is_some_and(|status| status.has_owned),
                    "Close SatisHost’s current router rules before making another plan"
                );
                self.forwarding = None;
                self.view.router_status = None;
                self.view.router_issue = None;
                let session = (|| {
                    let (local, router) = self.forwarding_route()?;
                    let ports = self.forwarding_ports(local)?;
                    forwarding::Session::review(self.view.completed + 1, local, router, ports)
                })();
                let session = match session {
                    Ok(session) => session,
                    Err(error) => {
                        self.view.router_issue = Some(format!("{error:#}"));
                        return Err(error);
                    }
                };
                self.view.router_status = Some(session.status());
                self.forwarding = Some(session);
                self.say("Checked router rules; nothing was changed");
            }
            Action::EnableForwarding(id) => {
                let (local, router) = self.forwarding_route()?;
                let ports = self.forwarding_ports(local)?;
                let session = self
                    .forwarding
                    .as_mut()
                    .context("Check the router before forwarding")?;
                let status = session.status();
                ensure!(
                    (local, router) == (status.local, status.router)
                        && ports.iter().eq(status.ports.iter().map(|(port, _)| port)),
                    "Router or game ports changed. Check the router again."
                );
                let result = session.enable(id);
                self.view.router_status = Some(session.status());
                self.view.router_issue = result.as_ref().err().map(|error| format!("{error:#}"));
                result?;
                self.say("Router confirmed temporary forwarding; Internet access is not verified");
            }
            Action::ReleaseForwarding => {
                let route = self.forwarding_route()?;
                let session = self.forwarding.as_mut().context("No router plan exists")?;
                let status = session.status();
                ensure!(
                    route == (status.local, status.router),
                    "The original router is no longer on this route. Its temporary leases are not being renewed."
                );
                let result = session.release();
                self.view.router_status = Some(session.status());
                result?;
                self.say(
                    "Removed only SatisHost’s router rules; pre-existing rules were left alone",
                );
            }
            Action::Configure(config) => self.configure(*config)?,
            Action::Start(mode) => self.start(mode, false)?,
            Action::CancelRetry => {
                self.retry_at = None;
                self.say("Scheduled restart canceled");
            }
            Action::ForceStop(reviewed) => self.force_stop(reviewed)?,
            Action::Stop { external, restart } => self.shutdown(
                external,
                restart.map_or(AfterStop::Stay, AfterStop::Restart),
            )?,
            Action::ObservePin => {
                let before = self.endpoint()?;
                let fingerprint = api::probe_fingerprint(before.socket)?;
                ensure!(
                    self.endpoint()? == before,
                    "The server listener changed during the certificate read"
                );
                self.view.pin_candidate = Some(fingerprint);
                self.say("Compare the displayed fingerprint with the certificate you trust");
            }
            Action::TrustPin(pin) => {
                ensure!(
                    self.view.pin_candidate.as_deref() == Some(pin.as_str()),
                    "Inspect the current certificate first"
                );
                let before = self.endpoint()?;
                ensure!(
                    api::probe_fingerprint(before.socket)? == pin && self.endpoint()? == before,
                    "Certificate or listener changed. Inspect it again."
                );
                let mut config = self.view.config.clone();
                config.pins.insert(config.port, pin);
                files::atomic_json(&self.data.join("settings.json"), &config)?;
                self.view.config = config;
                self.api = None;
                self.admin_session = None;
                self.token = None;
                self.view.pin_candidate = None;
                self.view.options = None;
                self.view.sessions = None;
                self.say("Certificate pinned for the selected local API");
            }
            Action::ForgetPin => {
                api::credentials::clear(&self.data, self.view.config.port)?;
                self.skipped_auth_records.remove(&self.view.config.port);
                let mut config = self.view.config.clone();
                config.pins.remove(&config.port);
                files::atomic_json(&self.data.join("settings.json"), &config)?;
                self.view.config = config;
                self.api = None;
                self.admin_session = None;
                self.token = None;
                self.view.pin_candidate = None;
                self.view.options = None;
                self.view.sessions = None;
                self.say("Certificate pin and session token removed");
            }
            Action::Token(token) => {
                let endpoint = self.endpoint()?;
                self.ensure_api(endpoint)?;
                let trimmed = token.trim();
                ensure!(
                    (1..=8192).contains(&trimmed.len())
                        && trimmed.bytes().all(|byte| byte.is_ascii_graphic()),
                    "Paste a valid application token"
                );
                self.api
                    .as_ref()
                    .unwrap()
                    .verify_token(trimmed, api::TokenPrivilege::Application)?;
                self.admin_session = None;
                self.token = Some(Zeroizing::new(trimmed.to_owned()));
                self.say("Application token verified for this SatisHost session");
            }
            Action::CheckLocalSetup => self.check_local_setup()?,
            Action::SetupLocalApi { name, password } => {
                self.setup_local_api(name.as_deref(), &password)?
            }
            Action::RenameServer { target, name } => {
                let name = files::server_display_name(&name)?;
                ensure!(
                    matches!(self.view.link, Link::Connected) && self.endpoint()? == target,
                    "The verified server changed. Reconnect and reopen the rename form."
                );
                self.call("RenameServer", Some(json!({"ServerName": name})))?;
                self.say("The game accepted the new server name");
            }
            Action::SetJoinPassword {
                target,
                admin,
                player,
            } => self.set_join_password(
                target, admin.as_ref().map(|p| p.as_str()), player.as_ref().map(|p| p.as_str()),
            )?,
            Action::ChangeAdminPassword {
                target,
                current,
                new,
            } => self.change_admin_password(target, current.as_ref().map(|p| p.as_str()), &new)?,
            Action::PrepareSteamCmd => {
                self.refresh_steam();
                if self.view.steam.is_some() {
                    self.say("An existing SteamCMD installation is already available");
                } else {
                    self.review_setup(installer::Intent::Install)?;
                    let installer::Status::Review(plan) = &self.view.steam_setup else {
                        bail!("SteamCMD installation plan is unavailable");
                    };
                    let id = plan.id.clone();
                    self.start_setup(&id)?;
                }
            }
            #[cfg(windows)]
            Action::PrepareGameRuntime => {
                use crate::prerequisites::{self, Outcome};
                self.stopped()?;
                self.refresh();
                ensure!(
                    self.view.game_runtime.is_some(),
                    "Select the installed Windows game server first"
                );
                let outcome = prerequisites::prepare(&self.view.config.server)?;
                self.refresh();
                self.say(match outcome {
                    Outcome::AlreadyReady => "Microsoft Visual C++ is already ready",
                    Outcome::Installed => "Microsoft Visual C++ x64 is ready. You can start the server.",
                    Outcome::RestartRequired => "Microsoft Visual C++ needs a Windows restart before starting the game server",
                });
            }
            Action::Disconnect => {
                self.admin_session = None;
                api::credentials::clear(&self.data, self.view.config.port)?;
                self.skipped_auth_records.remove(&self.view.config.port);
                self.token = None;
                self.view.options = None;
                self.view.sessions = None;
                self.say("Application token cleared");
            }
            Action::ReviewSteamCmd(intent) => self.review_setup(intent)?,
            Action::ReviewSteamCmdRetry => self.review_setup_retry()?,
            Action::InstallSteamCmd(id) => self.start_setup(&id)?,
            Action::CancelSteamCmd => self.cancel_setup(),
            Action::RestoreSteamCmd(current) => {
                let store = installer::Store::open(&self.data, &self.view.config)?;
                self.view.config = store.restore_selection(&self.view.config, &current)?;
                self.view.steam_setup = installer::Status::Idle;
                self.refresh_steam();
                self.say("Previous SteamCMD selection restored");
            }
            Action::InstallServerFirstRun => self.install_server_first_run()?,
            Action::ReviewModStage(index) => {
                let index_seen = self
                    .view
                    .inventory
                    .client_profiles
                    .get(index)
                    .context("The client profile list changed. Select the profile again.")?;
                let seen = mod_staging::review(index_seen)?;
                self.refresh();
                ensure!(
                    self.view.inventory.client_profiles.iter().any(|entry| {
                        mod_staging::review(entry).is_ok_and(|plan| plan.id == seen.id)
                    }),
                    "The local client profile changed. Refresh it and review again."
                );
                self.view.mod_stage = Some(seen);
                self.say("WindowsServer package review ready");
            }
            Action::StageMods(id) => {
                let plan = self
                    .view
                    .mod_stage
                    .clone()
                    .context("Review the WindowsServer packages first")?;
                ensure!(id == plan.id, "That package review expired");
                self.refresh();
                ensure!(
                    self.view.inventory.client_profiles.iter().any(|entry| {
                        mod_staging::review(entry).is_ok_and(|current| current.id == plan.id)
                    }),
                    "The local client profile changed. Review the current set first."
                );
                let base = self.data.clone();
                let destination = mod_staging::stage(&base, &plan, |package| {
                    self.say(format!(
                        "Verifying WindowsServer package {} {}",
                        package.id, package.version
                    ));
                    self.publish();
                })?;
                self.view.mod_stage = None;
                self.view.staged_mod_plan = Some(plan);
                self.staged_target = Some((
                    self.view.config.server.clone(),
                    self.view.install.changelist,
                ));
                self.view.staged_mods = Some(destination.clone());
                self.say(format!(
                    "WindowsServer packages staged; nothing installed · {}",
                    destination.display()
                ));
            }
            Action::ActivateStagedMods(id) => {
                let plan = self
                    .view
                    .staged_mod_plan
                    .clone()
                    .context("Stage and review the server packages first")?;
                ensure!(id == plan.id, "The staged package review changed");
                let root = self.view.config.server.clone();
                self.stopped()?;
                self.refresh();
                ensure!(
                    self.view.install.present
                        && self.view.install.changelist.is_some()
                        && self.staged_target.as_ref().is_some_and(|(path, build)| {
                            files::same_path(path, &root) && self.view.install.changelist == *build
                        }),
                    "The server installation or game build changed. Make a new package review."
                );
                ensure!(
                    !self.view.interrupted,
                    "Recover interrupted maintenance first"
                );
                ensure!(
                    self.view.inventory.association.is_empty(),
                    "This server is managed by Satisfactory Mod Manager. Apply the profile there."
                );
                ensure!(
                    self.view
                        .mod_controls
                        .as_ref()
                        .is_some_and(|state| { state.disabled.is_empty() && !state.interrupted }),
                    "Resolve retained or interrupted server mods before installing a different package set."
                );
                ensure!(
                    self.view.inventory.client_profiles.iter().any(|entry| {
                        mod_staging::review(entry).is_ok_and(|current| current.id == plan.id)
                    }),
                    "The local client profile changed. Review the current set first."
                );
                // Use separate guard/operation scopes; package processing never launches the server.
                let config = self.view.config.clone();
                let log = self.log.clone();
                mod_staging::activate(
                    &root,
                    &plan,
                    |package| {
                        log.add(
                            "HUB",
                            format!(
                                "Preparing {} {} for the dedicated server",
                                package.id, package.version
                            ),
                        );
                    },
                    || {
                        guard_stopped(&mut self.scan, &config)?;
                        ensure!(
                            files::inspect(&root).changelist == self.view.install.changelist,
                            "The installed game build changed during activation"
                        );
                        ensure!(
                            files::mods(&root, files::ficsit_records().as_deref())
                                .association
                                .is_empty(),
                            "The server profile changed during activation"
                        );
                        Ok(())
                    },
                )?;
                self.view.staged_mod_plan = None;
                self.staged_target = None;
                self.refresh();
                self.say("WindowsServer mods installed. Start Modded to load them.");
            }
            Action::EnableServerMods {
                profile_ids,
                packages,
                ids,
                revision,
            } => {
                self.stopped()?;
                self.refresh();
                ensure!(
                    self.view.install.present
                        && !self.view.interrupted
                        && self.view.inventory.association.is_empty(),
                    "Select a stopped server managed by SatisHost"
                );
                ensure!(
                    self.view
                        .mod_controls
                        .as_ref()
                        .is_some_and(|s| s.revision == revision && !s.interrupted),
                    "Server mods changed. Review the selection again."
                );
                let config = self.view.config.clone();
                let build = self.view.install.changelist;
                self.retry_at = None;
                let result = (|| -> Result<()> {
                    let mut expected = revision;
                    if let Some(plan) = packages {
                        ensure!(
                            self.view.inventory.client_profiles.iter().any(|p| {
                                mod_staging::review_selected(p, &profile_ids)
                                    .is_ok_and(|current| current.id == plan.id)
                            }),
                            "The game profile changed. Review the current mods again."
                        );
                        let build = build.context("The game server build is unknown")?;
                        let guard = || -> Result<()> {
                            guard_stopped(&mut self.scan, &config)?;
                            ensure!(
                                files::inspect(&config.server).changelist == Some(build),
                                "The game build changed"
                            );
                            ensure!(
                                files::mods(&config.server, files::ficsit_records().as_deref())
                                    .association
                                    .is_empty(),
                                "An external mod manager now owns this installation."
                            );
                            Ok(())
                        };
                        mod_staging::cache_for_server(
                            &config.server,
                            &self.data,
                            &plan,
                            build,
                            &expected,
                            guard,
                        )?;
                        expected = mod_control::inspect(&config.server)?.revision;
                    }
                    mod_control::apply(
                        &config.server,
                        build,
                        &expected,
                        mod_control::Change::EnableSet(ids),
                        || guard_stopped(&mut self.scan, &config),
                    )
                })();
                self.refresh();
                result?;
                self.say("Selected mods enabled for the next start. Saved worlds and other packages were not changed.");
            }
            Action::ChangeMods(change, revision) => {
                self.stopped()?;
                self.refresh();
                ensure!(
                    self.view.install.present && !self.view.interrupted,
                    "Select an installed server and finish interrupted Steam maintenance first"
                );
                ensure!(
                    self.view.inventory.association.is_empty(),
                    "This server is managed by Satisfactory Mod Manager. Change its server profile there."
                );
                let config = self.view.config.clone();
                let result = mod_control::apply(
                    &config.server,
                    self.view.install.changelist,
                    &revision,
                    change,
                    || guard_stopped(&mut self.scan, &config),
                );
                self.refresh();
                result?;
                self.retry_at = None;
                self.say("Server mod selection updated. Saved worlds and retained packages were not deleted.");
            }
            Action::ClearModStage => {
                self.view.mod_stage = None;
                self.say("WindowsServer package review closed");
            }
            Action::CheckSteam => {
                self.check_steam()?;
                self.say("Steam branch metadata refreshed");
            }
            Action::Update { idle } => {
                self.retry_at = None;
                if idle {
                    self.idle_update()?;
                } else {
                    self.run_update(false)?;
                }
            }
            Action::DeleteSnapshot { id, build } => {
                self.stopped()?;
                let config = self.view.config.clone();
                self.say("Deleting the selected local version snapshot");
                self.publish();
                Store::for_root(&config.server)?.delete_snapshot(&config, &id, &build, &self.log)?;
                self.refresh();
                self.say("Local version snapshot deleted; active server and saves kept");
            }
            Action::Rollback(id) => {
                self.stopped()?;
                self.retry_at = None;
                let mut config = self.view.config.clone();
                if config.auto_update {
                    config.auto_update = false;
                    files::atomic_json(&self.data.join("settings.json"), &config)?;
                    self.view.config = config.clone();
                }
                self.say("Restoring a local Steam version snapshot");
                self.publish();
                Store::for_root(&config.server)?.rollback(&config, &id, &self.log, || {
                    guard_stopped(&mut self.scan, &config)
                })?;
                self.refresh();
                self.say("Local version restored · server stopped");
            }
            Action::Recover => {
                self.stopped()?;
                let config = self.view.config.clone();
                Store::for_root(&config.server)?.recover(&config.server, &mut || {
                    guard_stopped(&mut self.scan, &config)
                })?;
                self.refresh();
                self.say("Maintenance journal recovered");
            }
            Action::Backup => {
                self.stopped()?;
                self.say("Copying local save and configuration files");
                self.publish();
                let config = &self.view.config;
                match Store::for_root(&config.server)?.backup(config, &self.log)? {
                    Some(path) => self.say(format!("Backup ready · {}", path.display())),
                    None => self.say("No save or configuration files were found"),
                }
            }
            Action::Worlds => {
                self.list_worlds()?;
                self.say("Save inventory refreshed");
            }
            Action::Create {
                name,
                region,
                map,
                settings,
            } => {
                let name = files::save_name(&name)?;
                let changelist = self
                    .view
                    .query
                    .as_ref()
                    .map(|query| query.changelist)
                    .filter(|cl| *cl != 0)
                    .or(self.view.install.changelist);
                let request = settings.new_game_request(name, &region, &map, changelist)?;
                let sessions: Sessions =
                    serde_json::from_value(self.call("EnumerateSessions", None)?)?;
                ensure!(
                    !sessions
                        .sessions
                        .iter()
                        .any(|session| session.session_name.eq_ignore_ascii_case(name)),
                    "A session already uses this name"
                );
                self.loading_call("CreateNewGame", request)?;
            }
            Action::Load { name, advanced } => {
                let sessions: Sessions =
                    serde_json::from_value(self.call("EnumerateSessions", None)?)?;
                let mut matches = sessions
                    .sessions
                    .iter()
                    .flat_map(|session| &session.save_headers)
                    .filter(|save| mod_control::save_matches(&save.save_name, &name));
                let save = matches.next().filter(|_| matches.next().is_none())
                    .context("The selected save no longer has one matching server header. Refresh Worlds.")?;
                mod_control::before_load(
                    &self.view.config,
                    save,
                    self.view.query.as_ref().is_some_and(|query| query.modded),
                    self.launch_mod_revision.as_deref(),
                )?;
                self.loading_call(
                    "LoadGame",
                    json!({"SaveName":name,"EnableAdvancedGameSettings":advanced}),
                )?;
            }
            Action::AutoLoad(name) => {
                if !name.is_empty() && mod_control::protection_enabled(&self.view.config)? {
                    let sessions: Sessions =
                        serde_json::from_value(self.call("EnumerateSessions", None)?)?;
                    let mut matching = sessions
                        .sessions
                        .iter()
                        .filter(|session| session.session_name == name);
                    let session = matching
                        .next()
                        .filter(|session| {
                            !session.save_headers.is_empty() && matching.next().is_none()
                        })
                        .context("The selected startup session has no verifiable saves")?;
                    for save in &session.save_headers {
                        mod_control::before_load(
                            &self.view.config,
                            save,
                            self.view.query.as_ref().is_some_and(|query| query.modded),
                            self.launch_mod_revision.as_deref(),
                        )?;
                    }
                }
                self.call("SetAutoLoadSessionName", Some(json!({"SessionName":name})))?;
                let (api, token) = self.authed()?;
                let actual = api::game_state(api, token).context("Could not verify the startup world after updating it")?;
                let confirmed = actual.auto_load_session_name == name;
                self.view.game = Some(actual);
                ensure!(confirmed, "The game did not confirm the requested startup world");
                self.say(if name.is_empty() { "Choose a world manually at next server startup" } else { "The latest save from this world will load at server startup" });
            }
            Action::Save(name) => {
                let name = files::save_name(&name)?;
                self.unique_save(name)?;
                self.call("SaveGame", Some(json!({"SaveName":name})))?;
                self.list_worlds()?;
                self.say("Save created");
            }
            Action::Upload { name, path } => {
                ensure!(path.is_absolute(), "Use an absolute source path");
                let name = files::save_name(&name)?;
                self.unique_save(name)?;
                self.say("Uploading save · current world remains active");
                self.publish();
                let (api, token) = self.authed()?;
                api.upload(token, name, &path)?;
                self.say("Save uploaded");
                self.list_worlds()?;
            }
            Action::Download { name, path } => {
                ensure!(path.is_absolute(), "Use an absolute destination path");
                self.say("Downloading save");
                self.publish();
                let (api, token) = self.authed()?;
                api.download(token, &name, &path)?;
                self.say(format!("Save downloaded · {}", path.display()));
            }
            Action::ReadNetworkTuning => {
                self.view.net_tuning = None;
                self.view.net_tuning = Some(network_tuning::read(&self.view.config.server)?);
                self.say("Read configured values; actual tick rate is measured separately");
            }
            Action::ApplyNetworkTuning(patch, stamp) => {
                self.stopped()?;
                self.refresh();
                ensure!(
                    !self.view.interrupted,
                    "Recover interrupted maintenance first"
                );
                ensure!(
                    self.view
                        .net_tuning
                        .as_ref()
                        .is_some_and(|snapshot| snapshot.revision == stamp),
                    "Read the selected server's configuration before applying"
                );
                let config = self.view.config.clone();
                let applied = match network_tuning::apply(&config.server, &patch, &stamp, || {
                    guard_stopped(&mut self.scan, &config)
                }) {
                    Ok(applied) => applied,
                    Err(error) => {
                        self.view.net_tuning = network_tuning::read(&config.server).ok();
                        return Err(error.context("Reloaded startup limits from disk. Review the current values before applying again."));
                    }
                };
                self.view.net_tuning = Some(applied.snapshot);
                if let Some(backup) = applied.backup {
                    self.log.add(
                        "HUB",
                        format!("Network settings backup: {}", backup.display()),
                    );
                }
                if applied.changed {
                    self.say("Network limits saved. They apply on the next server start.");
                } else {
                    self.say("The selected network limits are already configured.");
                }
            }
            Action::QueueLiveOptions(selection, changes) => {
                ensure!(
                    self.view.live_queue.is_none(),
                    "Discard the existing settings queue first"
                );
                let record = live_queue::Record::new(&self.view.config, selection, changes)?;
                self.replace_live_queue(Some(record))?;
                self.say("Game options queued for the next verified connection. The server was not started.");
            }
            Action::RearmLiveOptions(mut record) => {
                ensure!(
                    self.view.live_queue.as_ref() == Some(&record) && !record.armed,
                    "The settings queue changed. Review it again."
                );
                ensure!(
                    record.matches(&self.view.config),
                    "Restore the queue's original server selection before retrying"
                );
                record.armed = true;
                self.replace_live_queue(Some(record))?;
                self.say("Queued game options will be checked at the next verified connection.");
            }
            Action::DiscardLiveOptions(record) => {
                ensure!(
                    self.view.live_queue.as_ref() == Some(&record),
                    "The settings queue changed. Review it again."
                );
                self.replace_live_queue(None)?;
                self.say("Queued game options discarded. The server was not changed.");
            }
            Action::ReadOptions => {
                self.view.options = Some(serde_json::from_value(
                    self.call("GetServerOptions", None)?,
                )?);
                self.say("Live options loaded");
            }
            Action::ApplyOptions(changes, old) => {
                api::validate_server_option_patch(&changes)?;
                let latest: ServerOptions =
                    serde_json::from_value(self.call("GetServerOptions", None)?)?;
                for key in changes.keys() {
                    ensure!(
                        latest.server_options.get(key) == old.server_options.get(key)
                            && latest.pending_server_options.get(key)
                                == old.pending_server_options.get(key)
                            && latest.server_options.contains_key(key),
                        "An edited option changed on the server. Reload live options."
                    );
                }
                self.view.options = Some(latest);
                if changes.contains_key("FG.NetworkQuality") {
                    // A preset can replace custom limits, including when the
                    // write succeeded but the reply/readback was lost.
                    self.view.net_tuning = None;
                }
                self.call(
                    "ApplyServerOptions",
                    Some(json!({"UpdatedServerOptions":changes})),
                )?;
                let actual: ServerOptions = serde_json::from_value(
                    self.call("GetServerOptions", None)
                        .context("Could not verify live settings after sending the changes")?,
                )?;
                let receipt = direct_live_option_receipt(&actual, &changes);
                self.view.options = Some(actual);
                self.say(receipt?);
            }
            Action::Console(command) => {
                let check = api::diagnostic_index(&command)
                    .context("Select a supported diagnostic command")?;
                let command = api::DIAGNOSTIC_COMMANDS[check];
                let result = self.call("RunCommand", Some(json!({"Command":command})))?;
                let accepted = api::diagnostic_accepted(&result)?;
                if !accepted {
                    self.log.add("API REJECTED", command);
                    anyhow::bail!("The game did not accept {command} in this server build");
                }
                self.log.add("API COMMAND", command);
                if let Some(lines) = result["commandResult"]
                    .as_str()
                    .or_else(|| result["CommandResult"].as_str())
                {
                    for line in lines.lines().take(300) {
                        self.log.add("API CONSOLE", line);
                    }
                }
                self.say("Server accepted the diagnostic command");
            }
        }
        Ok(())
    }
}

fn pristine_install_root(root: &std::path::Path) -> Result<()> {
    match fs::symlink_metadata(root) {
        Ok(_) => {
            ensure!(
                files::ensure_plain(root)?.is_dir(),
                "Choose an empty local server directory"
            );
            ensure!(
                fs::read_dir(root)?.next().is_none(),
                "First installation requires an empty directory. Select the existing installation to maintain it, or choose a new empty folder."
            );
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => return Err(error.into()),
    }
    Ok(())
}

fn guard_stopped(scan: &mut ProcessScan, config: &Config) -> Result<()> {
    let found = scan.scan(&config.server);
    ensure!(
        found.stopped(),
        "The selected server is running or a server process could not be identified"
    );
    ensure!(
        !listeners::bindings()?
            .iter()
            .any(|binding| binding.port == config.port),
        "The configured API port has a TCP listener. Check the selected server and port."
    );
    Ok(())
}

fn check_reliable_tcp(bind: Option<Ipv4Addr>, port: u16) -> Result<()> {
    let address = std::net::SocketAddrV4::new(bind.unwrap_or(Ipv4Addr::UNSPECIFIED), port);
    let _probe = std::net::TcpListener::bind(address).with_context(|| {
        format!("Reliable Messaging TCP port {port} is unavailable on {}. Free it or change it in Player access before starting.", address.ip())
    })?;
    Ok(())
}

fn direct_live_option_receipt(
    actual: &ServerOptions,
    changes: &BTreeMap<String, String>,
) -> Result<&'static str> {
    ensure!(
        live_queue::confirmed(actual, changes),
        "The game did not confirm every change. Review current and pending values before retrying."
    );
    let pending = changes
        .keys()
        .any(|key| actual.pending_server_options.contains_key(key));
    let quality = changes.contains_key("FG.NetworkQuality");
    Ok(match (pending, quality) {
        (true, true) => {
            "Changes confirmed, with pending values. Read custom network limits again after the preset applies."
        }
        (false, true) => {
            "Changes applied and verified. Read custom network limits again before editing."
        }
        (true, false) => "Changes confirmed; the game reports values still pending application.",
        (false, false) => "Live settings applied and verified.",
    })
}

fn retry_delay(failures: usize) -> Option<Duration> {
    [5, 15, 30, 60, 120]
        .get(failures)
        .copied()
        .map(Duration::from_secs)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn direct_live_options_readback_accepts_canonical_current_and_pending_values() {
        let changes = BTreeMap::from([
            ("FG.DSAutoPause".into(), "True".into()),
            ("FG.AutosaveInterval".into(), "420".into()),
        ]);
        let mut settings = ServerOptions {
            server_options: BTreeMap::from([
                ("FG.DSAutoPause".into(), "true".into()),
                ("FG.AutosaveInterval".into(), "420.0".into()),
            ]),
            pending_server_options: BTreeMap::from([("FG.NetworkQuality".into(), "3".into())]),
        };
        assert_eq!(
            direct_live_option_receipt(&settings, &changes).unwrap(),
            "Live settings applied and verified."
        );
        settings
            .server_options
            .insert("FG.AutosaveInterval".into(), "300".into());
        settings
            .pending_server_options
            .insert("FG.AutosaveInterval".into(), "420.000".into());
        assert!(
            direct_live_option_receipt(&settings, &changes)
                .unwrap()
                .contains("pending application")
        );
    }

    #[test]
    fn direct_live_options_readback_rejects_ignored_missing_or_conflicting_values() {
        let quality = BTreeMap::from([("FG.NetworkQuality".into(), "2".into())]);
        let mut settings = ServerOptions {
            server_options: BTreeMap::from([("FG.NetworkQuality".into(), "0".into())]),
            ..Default::default()
        };
        assert!(direct_live_option_receipt(&settings, &quality).is_err());
        settings.server_options.clear();
        assert!(direct_live_option_receipt(&settings, &quality).is_err());
        settings
            .server_options
            .insert("FG.NetworkQuality".into(), "2".into());
        settings
            .pending_server_options
            .insert("FG.NetworkQuality".into(), "1".into());
        assert!(direct_live_option_receipt(&settings, &quality).is_err());
        settings
            .pending_server_options
            .insert("FG.NetworkQuality".into(), "2.0".into());
        let receipt = direct_live_option_receipt(&settings, &quality).unwrap();
        assert!(receipt.contains("pending") && receipt.contains("network limits"));
    }

    #[test]
    fn fixed_reliable_tcp_port_reports_local_binding_conflict() -> Result<()> {
        let listener = std::net::TcpListener::bind((Ipv4Addr::LOCALHOST, 0))?;
        let port = listener.local_addr()?.port();
        let error = check_reliable_tcp(Some(Ipv4Addr::LOCALHOST), port).unwrap_err();
        assert!(
            error
                .to_string()
                .contains(&format!("Reliable Messaging TCP port {port}"))
        );
        drop(listener);
        check_reliable_tcp(Some(Ipv4Addr::LOCALHOST), port)
    }

    #[test]
    fn worker_keeps_offline_queue_and_disarms_before_an_unverified_attempt() -> Result<()> {
        let root = tempfile::tempdir()?;
        let data = root.path().join("app");
        let install = root.path().join("fixture");
        fs::create_dir(&data)?;
        fs::create_dir(&install)?;
        fs::write(install.join(files::SERVER_EXE), b"not a real executable")?;
        let mut cfg = Config {
            server: install,
            port: 45891,
            ..Config::default()
        };
        cfg.pins
            .insert(cfg.port, "test-only-pinned-fingerprint".into());
        let selection = live_queue::Selection::from_config(&cfg).unwrap();
        let shared = Arc::new(Mutex::new(Arc::new(View::default())));
        let mut worker = Worker::new(data.clone(), cfg, shared, Log::default());
        worker.execute(Action::QueueLiveOptions(
            selection.clone(),
            BTreeMap::from([("FG.DSAutoPause".into(), "True".into())]),
        ))?;
        assert!(live_queue::Record::read(&data)?.unwrap().armed);
        assert!(worker.owned.is_none());
        assert!(
            worker
                .execute(Action::QueueLiveOptions(
                    selection,
                    BTreeMap::from([("FG.AutosaveInterval".into(), "500".into())])
                ))
                .is_err()
        );

        worker.view.link = Link::Offline;
        worker.apply_queued_options();
        assert!(live_queue::Record::read(&data)?.unwrap().armed);
        // The synthetic Connected state has no matching listener or process.
        // Verify the worker persists a pause before attempting application.
        worker.view.link = Link::Connected;
        worker.apply_queued_options();
        let paused = live_queue::Record::read(&data)?.unwrap();
        assert!(!paused.armed);
        assert!(worker.view.error);
        worker.apply_queued_options();
        assert_eq!(live_queue::Record::read(&data)?, Some(paused.clone()));
        worker.execute(Action::RearmLiveOptions(paused.clone()))?;
        assert!(live_queue::Record::read(&data)?.unwrap().armed);
        assert!(worker.execute(Action::DiscardLiveOptions(paused)).is_err());
        let armed = live_queue::Record::read(&data)?.unwrap();
        worker.execute(Action::DiscardLiveOptions(armed))?;
        assert!(live_queue::Record::read(&data)?.is_none());
        assert_eq!(fs::read_dir(&worker.view.config.server)?.count(), 1);
        Ok(())
    }

    const CURRENT_FIXTURE: &str = "old-test-secret";
    const NEW_FIXTURE: &str = "new-test-secret";

    struct RotationStep {
        function: &'static str,
        bearer: Option<String>,
        data: Value,
        status: &'static str,
        reply: Option<Value>,
    }

    fn login_step(password: &str, token: Option<&str>) -> RotationStep {
        let (status, reply) = if let Some(token) = token {
            ("200 OK", json!({"data":{"authenticationToken":token}}))
        } else {
            ("401 Unauthorized", json!({"errorCode":"wrong_password"}))
        };
        RotationStep {
            function: "PasswordLogin",
            bearer: None,
            data: json!({"MinimumPrivilegeLevel":"Administrator", "Password":password}),
            status,
            reply: Some(reply),
        }
    }

    fn verify_step(token: &str, role: &str) -> RotationStep {
        RotationStep {
            function: "VerifyAuthenticationToken",
            bearer: Some(token.into()),
            data: json!({"AuthenticationToken":token,"PrivilegeLevel":role}),
            status: "204 No Content",
            reply: None,
        }
    }

    fn rotation_update_step(
        token: &str,
        status: &'static str,
        reply: Option<Value>,
    ) -> RotationStep {
        RotationStep {
            function: "SetAdminPassword",
            bearer: Some(token.into()),
            data: json!({"Password":NEW_FIXTURE}),
            status,
            reply,
        }
    }

    fn fixture_token(role: &str, hex: char) -> String {
        use base64::{Engine as _, engine::general_purpose::STANDARD};
        let payload = STANDARD.encode(json!({"pl":role}).to_string());
        format!("{payload}.{}", hex.to_string().repeat(64))
    }

    fn rotation_server(
        script: Vec<RotationStep>,
    ) -> Result<(Api, std::thread::JoinHandle<Result<()>>)> {
        use rustls::StreamOwned;
        use sha2::{Digest, Sha256};
        use std::io::{BufRead, BufReader, Read, Write};
        use std::net::TcpListener;
        const IO: Duration = Duration::from_secs(4);
        let pair = rcgen::generate_simple_self_signed(vec!["fixture.invalid".into()])?;
        let cert = pair.cert.der().clone();
        let fingerprint = format!("{:x}", Sha256::digest(cert.as_ref()));
        let key = rustls::pki_types::PrivatePkcs8KeyDer::from(pair.key_pair.serialize_der());
        let config = Arc::new(
            rustls::ServerConfig::builder_with_provider(Arc::new(
                rustls::crypto::ring::default_provider(),
            ))
            .with_safe_default_protocol_versions()?
            .with_no_client_auth()
            .with_single_cert(vec![cert], key.into())?,
        );
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))?;
        listener.set_nonblocking(true)?;
        let address = SocketAddrV4::new(Ipv4Addr::LOCALHOST, listener.local_addr()?.port());
        let client = Api::new(address, &fingerprint)?;
        let server = std::thread::spawn(move || -> Result<()> {
            for step in script {
                let started = Instant::now();
                let socket = loop {
                    match listener.accept() {
                        Ok((socket, _)) => break socket,
                        Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                            ensure!(
                                started.elapsed() < IO,
                                "Missing fixture request {}",
                                step.function
                            );
                            std::thread::sleep(Duration::from_millis(5));
                        }
                        Err(error) => return Err(error.into()),
                    }
                };
                socket.set_nonblocking(false)?;
                socket.set_read_timeout(Some(IO))?;
                socket.set_write_timeout(Some(IO))?;
                let tls = StreamOwned::new(rustls::ServerConnection::new(config.clone())?, socket);
                let mut stream = BufReader::new(tls);
                let mut line = String::new();
                let mut length = None;
                let mut bearer = None;
                loop {
                    line.clear();
                    ensure!(stream.read_line(&mut line)? != 0, "Unexpected fixture EOF");
                    if line == "\r\n" {
                        break;
                    }
                    if let Some((key, value)) = line.split_once(':') {
                        if key.eq_ignore_ascii_case("content-length") {
                            length = Some(value.trim().parse::<usize>()?);
                        }
                        if key.eq_ignore_ascii_case("authorization") {
                            bearer = Some(value.trim().to_string());
                        }
                    }
                }
                let mut payload = vec![0; length.context("Fixture request needs a body")?];
                stream.read_exact(&mut payload)?;
                let payload: Value = serde_json::from_slice(&payload)?;
                assert_eq!(payload["function"], step.function);
                assert_eq!(payload["data"], step.data);
                assert_eq!(bearer, step.bearer.map(|token| format!("Bearer {token}")));
                let reply = step.reply.map_or_else(String::new, |body| body.to_string());
                write!(
                    stream.get_mut(),
                    "HTTP/1.1 {}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                    step.status,
                    reply.len(),
                    reply,
                )?;
                stream.get_mut().flush()?;
            }
            Ok(())
        });
        Ok((client, server))
    }

    fn password_test_worker(data: PathBuf) -> Worker {
        Worker::new(
            data,
            Config::default(),
            Arc::new(Mutex::new(Arc::new(View::default()))),
            Log::default(),
        )
    }

    fn password_test_target() -> Endpoint {
        Endpoint {
            instance: Instance { pid: 1, started: 100 },
            socket: "127.0.0.1:7777".parse().unwrap(),
        }
    }

    #[test]
    fn cached_admin_checks_expiry_listener_certificate_and_exact_role() -> Result<()> {
        let fixture = tempfile::tempdir()?;
        let mut worker = password_test_worker(fixture.path().to_path_buf());
        let target = password_test_target();
        let (client, server) = rotation_server(vec![])?;
        assert!(worker.authorize_password_change(&client, target, "selected", None).is_err());
        for (endpoint, cert, expired, role) in [
            (target, "selected", true, "Administrator"),
            (target, "different", false, "Administrator"),
            (Endpoint { instance: Instance { started: 101, ..target.instance }, ..target },
                "selected", false, "Administrator"),
            (target, "selected", false, "APIToken"),
            (target, "selected", false, "Client"),
        ] {
            let mut session = AdminSession::new(endpoint, cert.into(), Zeroizing::new(fixture_token(role, '1')));
            if expired {
                session.until = Instant::now();
            }
            worker.admin_session = Some(session);
            assert!(worker.authorize_password_change(&client, target, "selected", None).is_err());
            assert!(worker.admin_session.is_none());
        }
        server.join().unwrap()?;
        Ok(())
    }

    #[test]
    fn cached_admin_sends_no_old_password_and_reauthenticates_with_new_password() -> Result<()> {
        let fixture = tempfile::tempdir()?;
        let mut worker = password_test_worker(fixture.path().to_path_buf());
        let target = password_test_target();
        let old_admin = fixture_token("Administrator", '1');
        let new_admin = fixture_token("Administrator", '2');
        let app_token = fixture_token("APIToken", '3');
        worker.admin_session = Some(AdminSession::new(
            target, "selected".into(), Zeroizing::new(old_admin.clone()),
        ));
        let (client, server) = rotation_server(vec![
            verify_step(&old_admin, "Administrator"),
            rotation_update_step(&old_admin, "204 No Content", None),
            login_step(NEW_FIXTURE, Some(&new_admin)),
            verify_step(&new_admin, "Administrator"),
            RotationStep {
                function: "RunCommand",
                bearer: Some(new_admin.clone()),
                data: json!({"Command":"server.GenerateAPIToken"}),
                status: "200 OK",
                reply: Some(json!({"data":{"commandResult":format!("API token: {app_token}")}})),
            },
            verify_step(&app_token, "APIToken"),
        ])?;
        let authorization = worker.authorize_password_change(&client, target, "selected", None)?;
        let result = Worker::rotate_authenticated_admin(&client, authorization.token, NEW_FIXTURE, || Ok(()))?;
        assert!(matches!(result, AdminRotation::Changed(Some(tokens))
            if tokens.administrator.as_str() == new_admin && tokens.application.as_str() == app_token));
        assert!(worker.admin_session.is_none());
        server.join().unwrap()?;
        Ok(())
    }

    #[test]
    fn cached_admin_rejection_stops_before_sending_any_password_change() -> Result<()> {
        let fixture = tempfile::tempdir()?;
        let mut worker = password_test_worker(fixture.path().to_path_buf());
        let target = password_test_target();
        let old_admin = fixture_token("Administrator", '1');
        worker.admin_session = Some(AdminSession::new(
            target, "selected".into(), Zeroizing::new(old_admin.clone()),
        ));
        let (client, server) = rotation_server(vec![RotationStep {
            status: "403 Forbidden",
            reply: None,
            ..verify_step(&old_admin, "Administrator")
        }])?;
        assert!(worker.authorize_password_change(&client, target, "selected", None).is_err());
        assert!(worker.admin_session.is_none());
        server.join().unwrap()?;
        Ok(())
    }

    #[test]
    fn admin_rotation_reauthenticates_before_issuing_a_fresh_app_token() -> Result<()> {
        let old_admin = fixture_token("Administrator", '1');
        let new_admin = fixture_token("Administrator", '2');
        let app_token = fixture_token("APIToken", '3');
        let (client, server) = rotation_server(vec![
            login_step(CURRENT_FIXTURE, Some(&old_admin)),
            verify_step(&old_admin, "Administrator"),
            rotation_update_step(
                &old_admin,
                "200 OK",
                Some(json!({"data":{"authenticationToken":"never-use-this-token"}})),
            ),
            login_step(NEW_FIXTURE, Some(&new_admin)),
            verify_step(&new_admin, "Administrator"),
            RotationStep {
                function: "RunCommand",
                bearer: Some(new_admin),
                data: json!({"Command":"server.GenerateAPIToken"}),
                status: "200 OK",
                reply: Some(json!({"data":{"commandResult":format!("API token: {app_token}")}})),
            },
            verify_step(&app_token, "APIToken"),
        ])?;
        let mut endpoint_checks = 0;
        let result =
            Worker::rotate_admin_connection(&client, CURRENT_FIXTURE, NEW_FIXTURE, || {
                endpoint_checks += 1;
                Ok(())
            })?;
        assert!(
            matches!(result,AdminRotation::Changed(Some(ref tokens)) if tokens.application.as_str() == app_token)
        );
        assert_eq!(endpoint_checks, 4);
        server.join().unwrap()?;
        Ok(())
    }

    #[test]
    fn admin_rotation_does_not_send_change_without_current_admin_and_unchanged_endpoint()
    -> Result<()> {
        let (client, server) = rotation_server(vec![login_step(CURRENT_FIXTURE, None)])?;
        let result = Worker::rotate_admin_connection(&client, CURRENT_FIXTURE, NEW_FIXTURE, || {
            panic!("The current password failed before the endpoint recheck")
        });
        assert!(result.is_err_and(|e| e.to_string().contains("No change was sent")));
        server.join().unwrap()?;

        let player = fixture_token("Client", '4');
        let (client, server) = rotation_server(vec![login_step(CURRENT_FIXTURE, Some(&player))])?;
        let result = Worker::rotate_admin_connection(&client, CURRENT_FIXTURE, NEW_FIXTURE, || {
            panic!("A lower privilege login cannot authorize a password change")
        });
        assert!(result.is_err_and(|e| e.to_string().contains("No change was sent")));
        server.join().unwrap()?;

        let valid = fixture_token("Administrator", '1');
        let (client, server) = rotation_server(vec![
            login_step(CURRENT_FIXTURE, Some(&valid)),
            verify_step(&valid, "Administrator"),
        ])?;
        let result = Worker::rotate_admin_connection(&client, CURRENT_FIXTURE, NEW_FIXTURE, || {
            bail!("Fixture endpoint changed");
        });
        assert!(result.is_err_and(|e| e.to_string() == "Fixture endpoint changed"));
        server.join().unwrap()?;
        Ok(())
    }

    #[test]
    fn admin_rotation_distinguishes_rejection_uncertainty_and_failed_reconnect() -> Result<()> {
        let valid = fixture_token("Administrator", '1');
        let old_login = || {
            [
                login_step(CURRENT_FIXTURE, Some(&valid)),
                verify_step(&valid, "Administrator"),
            ]
        };

        let (client, server) = rotation_server(
            old_login()
                .into_iter()
                .chain([rotation_update_step(
                    &valid,
                    "403 Forbidden",
                    Some(json!({"ErrorCode":"password_in_use"})),
                )])
                .collect(),
        )?;
        let result =
            Worker::rotate_admin_connection(&client, CURRENT_FIXTURE, NEW_FIXTURE, || Ok(()));
        assert!(result.is_err_and(|e| {
            e.to_string()
                .contains("different from the player join password")
        }));
        server.join().unwrap()?;

        let (client, server) = rotation_server(
            old_login()
                .into_iter()
                .chain([rotation_update_step(
                    &valid,
                    "503 Service Unavailable",
                    None,
                )])
                .collect(),
        )?;
        let result =
            Worker::rotate_admin_connection(&client, CURRENT_FIXTURE, NEW_FIXTURE, || Ok(()))?;
        assert!(matches!(result, AdminRotation::Unconfirmed));
        server.join().unwrap()?;

        let (client, server) = rotation_server(
            old_login()
                .into_iter()
                .chain([
                    rotation_update_step(&valid, "204 No Content", None),
                    login_step(NEW_FIXTURE, None),
                ])
                .collect(),
        )?;
        let result =
            Worker::rotate_admin_connection(&client, CURRENT_FIXTURE, NEW_FIXTURE, || Ok(()))?;
        assert!(matches!(result, AdminRotation::Changed(None)));
        server.join().unwrap()?;
        Ok(())
    }

    #[test]
    fn steamcmd_setup_needs_a_current_review_and_rejects_duplicate_jobs() -> Result<()> {
        let fixture = tempfile::tempdir()?;
        let data = fixture.path().join("app");
        fs::create_dir(&data)?;
        let config = Config {
            server: fixture.path().join("game"),
            saved: fixture.path().join("saved"),
            steam: Some(fixture.path().join("missing.exe")),
            ..Config::default()
        };
        let shared = Arc::new(Mutex::new(Arc::new(View::default())));
        let mut worker = Worker::new(data, config, shared, Log::default());
        assert!(
            worker
                .execute(Action::InstallSteamCmd("unreviewed".into()))
                .is_err()
        );
        worker.execute(Action::ReviewSteamCmd(installer::Intent::Install))?;
        let installer::Status::Review(plan) = worker.view.steam_setup.clone() else {
            panic!("SteamCMD should have entered review");
        };
        assert!(
            worker
                .execute(Action::InstallSteamCmd("stale".into()))
                .is_err()
        );

        let (sender, events) = mpsc::channel();
        let cancel = Arc::new(AtomicBool::new(false));
        worker.setup_job = Some(SetupJob {
            cancel: cancel.clone(),
            events,
        });
        worker.view.steam_setup = installer::Status::Running {
            plan: plan.clone(),
            phase: installer::Phase::Bootstrap,
            cancelling: false,
        };
        assert!(
            worker
                .execute(Action::InstallSteamCmd(plan.id.clone()))
                .is_err()
        );
        assert!(worker.execute(Action::CheckSteam).is_err());
        worker.execute(Action::CancelSteamCmd)?;
        assert!(cancel.load(Ordering::Acquire));
        sender
            .send(SetupEvent::Finished(Ok(plan.destination(fixture.path()))))
            .unwrap();
        worker.poll_setup();
        assert!(matches!(
            worker.view.steam_setup,
            installer::Status::Cancelled(_)
        ));
        assert_eq!(
            worker.view.config.steam,
            Some(fixture.path().join("missing.exe"))
        );
        Ok(())
    }

    #[test]
    fn first_install_never_reuses_a_nonempty_location_or_existing_server() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let target = temp.path().join("target");
        pristine_install_root(&target)?;
        fs::create_dir(&target)?;
        pristine_install_root(&target)?;
        let keeper = target.join("existing.dat");
        fs::write(&keeper, b"preserve me")?;
        let config = Config {
            server: target.clone(),
            saved: temp.path().join("saved"),
            ..Default::default()
        };
        let app = temp.path().join("app");
        fs::create_dir(&app)?;
        let mut worker = Worker::new(
            app,
            config,
            Arc::new(Mutex::new(Arc::new(View::default()))),
            Log::default(),
        );
        assert!(worker.execute(Action::InstallServerFirstRun).is_err());
        assert_eq!(fs::read(keeper)?, b"preserve me");
        assert!(!worker.view.first_installing);
        assert!(worker.first_install.is_none());
        Ok(())
    }
    #[test]
    fn automatic_restart_backoff_is_bounded() {
        assert_eq!(retry_delay(0), Some(Duration::from_secs(5)));
        assert_eq!(retry_delay(4), Some(Duration::from_secs(120)));
        assert_eq!(retry_delay(5), None);
    }
}
