//! Read-only Windows game dependency inspection and explicitly consented preparation.
//! No Visual C++ installer is needed for SatisHost itself; its static-CRT build
//! can show this guidance even on a new PC. No call to prepare is implicit.
use anyhow::{Context, Result, bail, ensure};
use sha2::{Digest, Sha256};
use std::{
    ffi::{OsStr, OsString, c_void},
    fmt,
    fs::File,
    io::{self, Seek, SeekFrom, Write},
    mem::{size_of, zeroed},
    os::windows::{
        ffi::{OsStrExt, OsStringExt},
        fs::OpenOptionsExt,
    },
    path::{Path, PathBuf},
    ptr::null_mut,
};
use windows_sys::Win32::{
    Foundation::{CloseHandle, ERROR_CANCELLED, HANDLE},
    Storage::FileSystem::{
        GetFileVersionInfoSizeW, GetFileVersionInfoW, VS_FIXEDFILEINFO, VerQueryValueW,
    },
    System::{
        Registry::{
            HKEY_LOCAL_MACHINE, RRF_RT_REG_DWORD, RRF_SUBKEY_WOW6432KEY, RRF_SUBKEY_WOW6464KEY,
            RegGetValueW,
        },
        SystemInformation::GetSystemDirectoryW,
        Threading::{GetExitCodeProcess, INFINITE, WaitForSingleObject},
    },
    UI::Shell::{SEE_MASK_NOASYNC, SEE_MASK_NOCLOSEPROCESS, SHELLEXECUTEINFOW, ShellExecuteExW},
};

/// Version of the x64 package bundled by the verified Satisfactory server depot
/// 26728027. This conservative floor is not claimed as its exact linker version.
pub(crate) const MINIMUM: Version = Version(14, 42, 34438, 0);
const PACKAGED_SHA: &str = "8f9fb1b3cfe6e5092cf1225ecd6659dab7ce50b8bf935cb79bfede1f3c895240";
const PACKAGED_LENGTH: u64 = 25_641_968;
const DLLS: [&str; 3] = ["vcruntime140.dll", "vcruntime140_1.dll", "msvcp140.dll"];
const RUNTIME_REGISTRY: &str = r"SOFTWARE\Microsoft\VisualStudio\14.0\VC\Runtimes\x64";
const DEPOT_PATH: &str = "Engine/Extras/Redist/en-us/vc_redist.x64.exe";

#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub struct Version(pub u16, pub u16, pub u16, pub u16);
impl fmt::Display for Version {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}.{}.{}.{}", self.0, self.1, self.2, self.3)
    }
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum State {
    Ready,
    Missing,
    Unsupported,
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Outcome {
    AlreadyReady,
    Installed,
    RestartRequired,
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Report {
    pub state: State,
    pub version: Option<Version>,
    /// The depot candidate exists but remains untrusted until prepare verifies it.
    pub depot_candidate_present: bool,
}
impl Report {
    pub fn message(&self) -> String {
        match self.state {
            State::Ready=>format!("Microsoft Visual C++ x64 {} is installed. No action needed.",self.version.map(|v|v.to_string()).unwrap_or_default()),
            State::Missing if self.depot_candidate_present => "The server needs Microsoft Visual C++ x64. SatisHost can use the verified Microsoft installer included with this server download. Windows will ask for administrator approval.".into(),
            State::Missing => "The server needs Microsoft Visual C++ x64. Install or verify the server files to restore its bundled prerequisite, or install the x64 runtime from Microsoft.".into(),
            State::Unsupported => "Automatic Microsoft Visual C++ preparation is available only for the Windows x64 build.".into(),
        }
    }
}
fn wide(s: impl AsRef<OsStr>) -> Vec<u16> {
    s.as_ref().encode_wide().chain([0]).collect()
}
fn version(path: &Path) -> Option<Version> {
    let path = wide(path);
    let mut ignored = 0u32;
    let no_subkey = wide(r"\");
    unsafe {
        let bytes = GetFileVersionInfoSizeW(path.as_ptr(), &mut ignored);
        if !(1..=1 << 20).contains(&bytes) {
            return None;
        }
        // A 32-bit aligned backing buffer also satisfies VS_FIXEDFILEINFO.
        let mut data = vec![0u32; (bytes as usize).div_ceil(4)];
        if GetFileVersionInfoW(path.as_ptr(), 0, bytes, data.as_mut_ptr().cast()) == 0 {
            return None;
        }
        let mut result: *mut c_void = null_mut();
        let mut len = 0u32;
        if VerQueryValueW(
            data.as_ptr().cast(),
            no_subkey.as_ptr(),
            &mut result,
            &mut len,
        ) == 0
            || result.is_null()
            || (len as usize) < size_of::<VS_FIXEDFILEINFO>()
        {
            return None;
        }
        let fixed = std::ptr::read_unaligned(result.cast::<VS_FIXEDFILEINFO>());
        if fixed.dwSignature != 0xfeef04bd {
            return None;
        }
        Some(Version(
            (fixed.dwFileVersionMS >> 16) as u16,
            fixed.dwFileVersionMS as u16,
            (fixed.dwFileVersionLS >> 16) as u16,
            fixed.dwFileVersionLS as u16,
        ))
    }
}
fn registry_get(view: u32, name: &str) -> Option<u16> {
    let mut x = 0u32;
    let mut size = size_of::<u32>() as u32;
    let code = unsafe {
        RegGetValueW(
            HKEY_LOCAL_MACHINE,
            wide(RUNTIME_REGISTRY).as_ptr(),
            wide(name).as_ptr(),
            RRF_RT_REG_DWORD | view,
            null_mut(),
            (&mut x as *mut u32).cast(),
            &mut size,
        )
    };
    (code == 0 && size == size_of::<u32>() as u32)
        .then(|| u16::try_from(x).ok())
        .flatten()
}
fn registry_version() -> Option<Version> {
    [RRF_SUBKEY_WOW6464KEY, RRF_SUBKEY_WOW6432KEY]
        .into_iter()
        .filter_map(|view| {
            if registry_get(view, "Installed") != Some(1) {
                return None;
            }
            Some(Version(
                registry_get(view, "Major")?,
                registry_get(view, "Minor")?,
                registry_get(view, "Bld")?,
                registry_get(view, "Rbld")?,
            ))
        })
        .max()
}
fn system_dir() -> Option<PathBuf> {
    let mut path = vec![0u16; 32768];
    let n = unsafe { GetSystemDirectoryW(path.as_mut_ptr(), path.len() as u32) } as usize;
    (0 < n && n < path.len()).then(|| PathBuf::from(OsString::from_wide(&path[..n])))
}
fn effective_version(reg: Option<Version>, dlls: [Option<Version>; 3]) -> Option<Version> {
    let mut found = reg?;
    for dll in dlls {
        found = found.min(dll?);
    }
    Some(found)
}
pub fn inspect(root: &Path) -> Report {
    if !cfg!(target_arch = "x86_64") {
        return Report {
            state: State::Unsupported,
            version: None,
            depot_candidate_present: false,
        };
    }
    let directory = system_dir();
    let have = effective_version(
        registry_version(),
        DLLS.map(|dll| directory.as_ref().and_then(|p| version(&p.join(dll)))),
    );
    let state = if have.is_some_and(|v| v >= MINIMUM) {
        State::Ready
    } else {
        State::Missing
    };
    Report {
        state,
        version: have,
        depot_candidate_present: root.join(DEPOT_PATH).is_file(),
    }
}
fn validate_bytes(input: &mut File) -> Result<()> {
    ensure!(
        input.metadata()?.len() == PACKAGED_LENGTH,
        "The server's Microsoft prerequisite version is not verified by this SatisHost build. Use the Microsoft download link instead."
    );
    let mut hash = Sha256::new();
    io::copy(input, &mut hash)?;
    ensure!(
        format!("{:x}", hash.finalize()) == PACKAGED_SHA,
        "The Microsoft prerequisite did not match the official server depot. Nothing was launched."
    );
    input.seek(SeekFrom::Start(0))?;
    Ok(())
}
struct ShellProcess(HANDLE);
impl Drop for ShellProcess {
    fn drop(&mut self) {
        unsafe {
            CloseHandle(self.0);
        }
    }
}
fn elevated_install(exe: &Path) -> Result<u32> {
    let name = wide(exe);
    let directory = wide(exe.parent().context("Missing private preparation folder")?);
    let verb = wide("runas");
    let parameters = wide("/install /passive /norestart");
    // Standard Windows consent; never bypass UAC, request a reboot, or alter
    // an already-present runtime. The caller shows separate confirmation.
    let mut launch: SHELLEXECUTEINFOW = unsafe { zeroed() };
    launch.cbSize = size_of::<SHELLEXECUTEINFOW>() as u32;
    launch.fMask = SEE_MASK_NOCLOSEPROCESS | SEE_MASK_NOASYNC;
    launch.lpVerb = verb.as_ptr();
    launch.lpFile = name.as_ptr();
    launch.lpParameters = parameters.as_ptr();
    launch.lpDirectory = directory.as_ptr();
    launch.nShow = 1;
    if unsafe { ShellExecuteExW(&mut launch) } == 0 {
        let e = io::Error::last_os_error();
        if e.raw_os_error() == Some(ERROR_CANCELLED as i32) {
            bail!("Windows approval was declined; no prerequisite was installed.")
        }
        return Err(e)
            .context("Windows could not start the official Microsoft prerequisite installer");
    }
    ensure!(
        !launch.hProcess.is_null(),
        "Windows did not return an installer process. Recheck the prerequisite status."
    );
    let process = ShellProcess(launch.hProcess);
    if unsafe { WaitForSingleObject(process.0, INFINITE) } != 0 {
        return Err(io::Error::last_os_error()).context("Wait for Microsoft Visual C++ setup");
    }
    let mut code = 0;
    if unsafe { GetExitCodeProcess(process.0, &mut code) } == 0 {
        return Err(io::Error::last_os_error()).context("Read Microsoft Visual C++ setup status");
    }
    Ok(code)
}
/// Call only following explicit informed confirmation, off the UI thread.
/// Existing compatible runtime yields a read-only no-op before any file staging.
pub fn prepare(root: &Path) -> Result<Outcome> {
    let report = inspect(root);
    if report.state == State::Ready {
        return Ok(Outcome::AlreadyReady);
    }
    ensure!(
        report.state == State::Missing && report.depot_candidate_present,
        "{}",
        report.message()
    );
    let source = root.join(DEPOT_PATH);
    let mut input = File::options()
        .read(true)
        .share_mode(1)
        .open(&source)
        .context("Open the depot's Microsoft prerequisite")?;
    validate_bytes(&mut input)?;
    let private = tempfile::Builder::new()
        .prefix("satishost-msvc-")
        .tempdir()?;
    let stage = private.path().join("vc_redist.x64.exe");
    let mut target = File::options().create_new(true).write(true).open(&stage)?;
    io::copy(&mut input, &mut target)?;
    target.flush()?;
    target.sync_all()?;
    drop(target);
    let mut locked = File::options().read(true).share_mode(1).open(&stage)?;
    validate_bytes(&mut locked)?;
    crate::installer::verify_microsoft_redist(&stage, &locked)?;
    if inspect(root).state == State::Ready {
        return Ok(Outcome::AlreadyReady);
    }
    match elevated_install(&stage)? {
        0 | 1638 if inspect(root).state == State::Ready => Ok(Outcome::Installed),
        1641 | 3010 => Ok(Outcome::RestartRequired),
        1602 => bail!("Microsoft Visual C++ setup was cancelled."),
        0 | 1638 => bail!(
            "Microsoft setup completed, but the x64 runtime was not detected. Recheck after a Windows restart or consult the Microsoft setup report."
        ),
        code => bail!("Microsoft setup exited with code {code}. The server was not started."),
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn requires_matching_x64_registration_and_current_dlls() {
        let now = Version(14, 51, 36247, 0);
        let old = Version(14, 40, 100, 0);
        assert_eq!(effective_version(Some(now), [Some(now); 3]), Some(now));
        assert_eq!(
            effective_version(Some(now), [Some(now), Some(old), Some(now)]),
            Some(old)
        );
        assert_eq!(
            effective_version(Some(now), [Some(now), None, Some(now)]),
            None
        );
        assert_eq!(effective_version(None, [Some(now); 3]), None);
        assert!(old < MINIMUM && now >= MINIMUM);
    }
    #[test]
    fn reject_wrong_payload_before_any_execution() {
        let mut tmp = tempfile::tempfile().unwrap();
        tmp.set_len(PACKAGED_LENGTH).unwrap();
        assert!(validate_bytes(&mut tmp).is_err());
    }
    #[test]
    fn local_runtime_ready_is_noop_when_expected() {
        if let Some(root) = std::env::var_os("SATISHOST_QA_VC_RUNTIME_DEPOT") {
            let path = PathBuf::from(root);
            let report = inspect(&path);
            assert_eq!(report.state, State::Ready);
            assert_eq!(prepare(&path).unwrap(), Outcome::AlreadyReady);
            let exe = path.join(DEPOT_PATH);
            let mut file = File::options().read(true).share_mode(1).open(&exe).unwrap();
            validate_bytes(&mut file).unwrap();
            crate::installer::verify_microsoft_redist(&exe, &file).unwrap();
            eprintln!("{}", report.message());
        }
    }
}
