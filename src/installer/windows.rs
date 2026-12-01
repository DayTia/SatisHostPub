use super::{
    Error, ErrorKind, Phase, Result, Signer, check_cancel, mkdir, runtime_progress, valve,
};
use std::collections::BTreeMap;
use std::ffi::OsStr;
use std::fs::File;
use std::mem::{size_of, zeroed};
use std::os::windows::ffi::OsStrExt;
use std::os::windows::fs::OpenOptionsExt;
use std::os::windows::io::AsRawHandle;
use std::path::Path;
use std::ptr::{null, null_mut};
use std::sync::atomic::AtomicBool;
use std::time::{Duration, Instant};
use windows_sys::Win32::Foundation::{CloseHandle, HANDLE};
use windows_sys::Win32::Security::Cryptography::{
    CERT_CONTEXT, CERT_NAME_ATTR_TYPE, CertGetNameStringW, szOID_COMMON_NAME,
    szOID_ORGANIZATION_NAME,
};
use windows_sys::Win32::Security::WinTrust::{
    WINTRUST_ACTION_GENERIC_VERIFY_V2, WINTRUST_DATA, WINTRUST_DATA_0, WINTRUST_FILE_INFO,
    WTD_CHOICE_FILE, WTD_DISABLE_MD2_MD4, WTD_REVOCATION_CHECK_CHAIN_EXCLUDE_ROOT,
    WTD_REVOKE_WHOLECHAIN, WTD_STATEACTION_CLOSE, WTD_STATEACTION_VERIFY, WTD_UI_NONE,
    WTHelperGetProvCertFromChain, WTHelperGetProvSignerFromChain, WTHelperProvDataFromStateData,
    WinVerifyTrust,
};
use windows_sys::Win32::System::{JobObjects as jobs, Threading as threads};

fn wide(value: &OsStr) -> Vec<u16> {
    value.encode_wide().chain([0]).collect()
}

fn open_signed_file(path: &Path) -> Result<File> {
    // Hold read sharing only. The same contents stay in place through process creation.
    File::options()
        .read(true)
        .share_mode(1)
        .open(path)
        .map_err(|err| Error::io(err, "Open the SteamCMD executable for Authenticode"))
}

pub(super) fn signer(path: &Path) -> Result<Signer> {
    signer_for(path, &open_signed_file(path)?)
}

pub(super) fn signer_for(path: &Path, file: &File) -> Result<Signer> {
    let path = wide(path.as_os_str());
    let mut file_info = WINTRUST_FILE_INFO {
        cbStruct: size_of::<WINTRUST_FILE_INFO>() as u32,
        pcwszFilePath: path.as_ptr(),
        hFile: file.as_raw_handle(),
        pgKnownSubject: null_mut(),
    };
    let mut policy: WINTRUST_DATA = unsafe { zeroed() };
    policy.cbStruct = size_of::<WINTRUST_DATA>() as u32;
    policy.dwUIChoice = WTD_UI_NONE;
    policy.fdwRevocationChecks = WTD_REVOKE_WHOLECHAIN;
    policy.dwUnionChoice = WTD_CHOICE_FILE;
    policy.Anonymous = WINTRUST_DATA_0 {
        pFile: &mut file_info,
    };
    policy.dwStateAction = WTD_STATEACTION_VERIFY;
    policy.dwProvFlags = WTD_REVOCATION_CHECK_CHAIN_EXCLUDE_ROOT | WTD_DISABLE_MD2_MD4;
    let mut action = WINTRUST_ACTION_GENERIC_VERIFY_V2;

    // Windows holds the signer certificate for this verified file until CLOSE.
    let status = unsafe {
        WinVerifyTrust(
            null_mut(),
            &mut action,
            (&mut policy as *mut WINTRUST_DATA).cast(),
        )
    };
    let result = if status == 0 {
        trusted_leaf(policy.hWVTStateData)
    } else {
        Err(Error::new(
            ErrorKind::Signature,
            format!(
                "Windows Authenticode rejected the executable (0x{:08X}).",
                status as u32
            ),
        ))
    };
    policy.dwStateAction = WTD_STATEACTION_CLOSE;
    unsafe {
        WinVerifyTrust(
            null_mut(),
            &mut action,
            (&mut policy as *mut WINTRUST_DATA).cast(),
        );
    }
    result
}

fn trusted_leaf(state: HANDLE) -> Result<Signer> {
    let missing = || {
        Error::new(
            ErrorKind::Signature,
            "Windows did not return the verified file-signing certificate.",
        )
    };
    if state.is_null() {
        return Err(missing());
    }
    // The requested certificate is the leaf of the verified file signer, not a timestamp signer.
    unsafe {
        let data = WTHelperProvDataFromStateData(state);
        if data.is_null() {
            return Err(missing());
        }
        let signer = WTHelperGetProvSignerFromChain(data, 0, 0, 0);
        if signer.is_null() {
            return Err(missing());
        }
        let leaf = WTHelperGetProvCertFromChain(signer, 0);
        if leaf.is_null() || (*leaf).pCert.is_null() {
            return Err(missing());
        }
        Ok(Signer {
            common_name: attribute((*leaf).pCert, szOID_COMMON_NAME)?,
            organization: attribute((*leaf).pCert, szOID_ORGANIZATION_NAME)?,
        })
    }
}

fn attribute(cert: *const CERT_CONTEXT, oid: *const u8) -> Result<String> {
    let mut value = [0u16; 256];
    let length =
        unsafe { CertGetNameStringW(cert, CERT_NAME_ATTR_TYPE, 0, oid.cast(), null_mut(), 0) }
            as usize;
    if !(2..=value.len()).contains(&length) {
        return Err(Error::new(
            ErrorKind::Signature,
            "The verified signer lacks a readable publisher identity.",
        ));
    }
    let written = unsafe {
        CertGetNameStringW(
            cert,
            CERT_NAME_ATTR_TYPE,
            0,
            oid.cast(),
            value.as_mut_ptr(),
            length as u32,
        )
    } as usize;
    if written != length || value[length - 1] != 0 {
        return Err(Error::new(
            ErrorKind::Signature,
            "Could not read the verified publisher identity.",
        ));
    }
    String::from_utf16(&value[..length - 1])
        .map_err(|_| Error::new(ErrorKind::Signature, "Invalid publisher certificate text."))
}

struct Handle(HANDLE);

impl Drop for Handle {
    fn drop(&mut self) {
        unsafe {
            CloseHandle(self.0);
        }
    }
}

fn windows_error(operation: &str) -> Error {
    let error = std::io::Error::last_os_error();
    let kind = if error.kind() == std::io::ErrorKind::PermissionDenied {
        ErrorKind::Permission
    } else {
        ErrorKind::Bootstrap
    };
    Error::new(kind, format!("{operation} ({error})"))
}

fn job() -> Result<Handle> {
    let handle = unsafe { jobs::CreateJobObjectW(null(), null()) };
    if handle.is_null() {
        return Err(windows_error("Create a private SteamCMD process job"));
    }
    let job = Handle(handle);
    let mut limits: jobs::JOBOBJECT_EXTENDED_LIMIT_INFORMATION = unsafe { zeroed() };
    limits.BasicLimitInformation.LimitFlags = jobs::JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE
        | jobs::JOB_OBJECT_LIMIT_DIE_ON_UNHANDLED_EXCEPTION;
    if unsafe {
        jobs::SetInformationJobObject(
            job.0,
            jobs::JobObjectExtendedLimitInformation,
            (&limits as *const jobs::JOBOBJECT_EXTENDED_LIMIT_INFORMATION).cast(),
            size_of::<jobs::JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
        )
    } == 0
    {
        return Err(windows_error("Configure the SteamCMD process job"));
    }
    Ok(job)
}

fn environment(folder: &Path) -> Result<Vec<u16>> {
    let tmp = folder.join("tmp");
    let profile = folder.join("profile");
    mkdir(&tmp)?;
    mkdir(&profile)?;
    let mut env = BTreeMap::new();
    for key in [
        "SYSTEMROOT",
        "WINDIR",
        "SYSTEMDRIVE",
        "OS",
        "PROCESSOR_ARCHITECTURE",
        "NUMBER_OF_PROCESSORS",
    ] {
        if let Some(value) = std::env::var_os(key) {
            env.insert(key, value);
        }
    }
    if let Some(root) = std::env::var_os("SYSTEMROOT") {
        let system = Path::new(&root).join("System32");
        env.insert("COMSPEC", system.join("cmd.exe").into_os_string());
        env.insert("PATH", system.into_os_string());
    }
    for key in ["APPDATA", "LOCALAPPDATA", "USERPROFILE"] {
        env.insert(key, profile.clone().into_os_string());
    }
    for key in ["TEMP", "TMP"] {
        env.insert(key, tmp.clone().into_os_string());
    }
    let mut block = Vec::new();
    for (key, value) in env {
        block.extend(key.encode_utf16());
        block.push(b'=' as u16);
        block.extend(wide(&value));
    }
    block.push(0);
    Ok(block)
}

pub(super) fn quit(
    path: &Path,
    timeout: Duration,
    cancel: &AtomicBool,
    progress: &mut dyn FnMut(Phase),
) -> Result<u32> {
    let folder = path
        .parent()
        .ok_or_else(|| Error::new(ErrorKind::Storage, "SteamCMD needs a staging folder."))?;
    let mut env = environment(folder)?;
    let image = wide(path.as_os_str());
    let working = wide(folder.as_os_str());
    let mut command: Vec<_> = [b'"' as u16]
        .into_iter()
        .chain(path.as_os_str().encode_wide())
        .chain("\" +quit".encode_utf16())
        .chain([0])
        .collect();
    let job = job()?;
    let file = open_signed_file(path)?;
    valve(signer_for(path, &file)?)?;
    check_cancel(cancel)?;

    let mut startup: threads::STARTUPINFOW = unsafe { zeroed() };
    startup.cb = size_of::<threads::STARTUPINFOW>() as u32;
    // Valve relaunch needs a real console object even when its window stays hidden.
    startup.dwFlags = threads::STARTF_USESHOWWINDOW;
    startup.wShowWindow = 0; // SW_HIDE
    let mut process: threads::PROCESS_INFORMATION = unsafe { zeroed() };
    // Assign the suspended process before any Valve code can run or start a descendant.
    if unsafe {
        threads::CreateProcessW(
            image.as_ptr(),
            command.as_mut_ptr(),
            null(),
            null(),
            0,
            threads::CREATE_NEW_CONSOLE
                | threads::CREATE_SUSPENDED
                | threads::CREATE_UNICODE_ENVIRONMENT,
            env.as_mut_ptr().cast(),
            working.as_ptr(),
            &startup,
            &mut process,
        )
    } == 0
    {
        return Err(windows_error("Launch the signed SteamCMD executable"));
    }
    let child = Handle(process.hProcess);
    let thread = Handle(process.hThread);
    if unsafe { jobs::AssignProcessToJobObject(job.0, child.0) } == 0 {
        let error = windows_error("Keep the SteamCMD bootstrap in its private process job");
        unsafe {
            threads::TerminateProcess(child.0, 1);
        }
        return Err(error);
    }
    // The bootstrap can now update its own file. The loaded initial image was verified.
    drop(file);
    check_cancel(cancel)?;
    let mut telemetry = runtime_progress::Log::from_current_end(folder);
    if unsafe { threads::ResumeThread(thread.0) } == u32::MAX {
        return Err(windows_error("Start the SteamCMD bootstrap"));
    }

    let started = Instant::now();
    let mut last_poll = started;
    loop {
        check_cancel(cancel)?;
        let mut counts: jobs::JOBOBJECT_BASIC_ACCOUNTING_INFORMATION = unsafe { zeroed() };
        if unsafe {
            jobs::QueryInformationJobObject(
                job.0,
                jobs::JobObjectBasicAccountingInformation,
                (&mut counts as *mut jobs::JOBOBJECT_BASIC_ACCOUNTING_INFORMATION).cast(),
                size_of::<jobs::JOBOBJECT_BASIC_ACCOUNTING_INFORMATION>() as u32,
                null_mut(),
            )
        } == 0
        {
            return Err(windows_error("Monitor the SteamCMD bootstrap"));
        }
        if counts.ActiveProcesses == 0 {
            telemetry.poll(progress);
            break;
        }
        if started.elapsed() >= timeout {
            return Err(Error::new(
                ErrorKind::Timeout,
                "SteamCMD did not finish its +quit command before the timeout.",
            ));
        }
        if last_poll.elapsed() >= Duration::from_millis(300) {
            telemetry.poll(progress);
            last_poll = Instant::now();
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    let mut code = 0;
    if unsafe { threads::GetExitCodeProcess(child.0, &mut code) } == 0 {
        return Err(windows_error("Read SteamCMD's exit status"));
    }
    Ok(code)
}
