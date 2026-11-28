use anyhow::{Context, Result, ensure};
use std::{
    ffi::{OsStr, OsString},
    os::windows::ffi::{OsStrExt, OsStringExt},
    path::{Path, PathBuf},
    ptr::{null, null_mut},
};
use windows::{
    Win32::{System::Com::*, UI::Shell::*},
    core::{GUID, Interface, PCWSTR},
};
use windows_sys::Win32::System::Registry::*;
pub fn wide(s: impl AsRef<OsStr>) -> Vec<u16> {
    s.as_ref().encode_wide().chain([0]).collect()
}
struct Apt(bool);
impl Apt {
    fn new() -> Result<Self> {
        unsafe {
            let h = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
            if h.is_ok() {
                Ok(Self(true))
            } else if h.0 == 0x80010106u32 as i32 {
                Ok(Self(false))
            } else {
                h.ok()?;
                unreachable!()
            }
        }
    }
}
impl Drop for Apt {
    fn drop(&mut self) {
        if self.0 {
            unsafe { CoUninitialize() }
        }
    }
}
fn known(id: &GUID) -> Result<PathBuf> {
    unsafe {
        let ptr = SHGetKnownFolderPath(id, KF_FLAG_DEFAULT, None)?;
        let len = ptr.len();
        let path = PathBuf::from(OsString::from_wide(std::slice::from_raw_parts(ptr.0, len)));
        CoTaskMemFree(Some(ptr.0.cast()));
        Ok(path)
    }
}
pub fn local_app_data() -> Result<PathBuf> {
    known(&FOLDERID_LocalAppData)
}

pub fn layout() -> Result<crate::deploy::Layout> {
    let dir = registered()?.unwrap_or(
        known(&FOLDERID_LocalAppData)?
            .join("Programs")
            .join("SatisHost"),
    );
    Ok(crate::deploy::Layout {
        dir,
        menu: known(&FOLDERID_Programs)?,
        desk: known(&FOLDERID_Desktop)?,
        register: true,
    })
}
unsafe fn create_link() -> Result<IShellLinkW> {
    Ok(unsafe { CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER)? })
}
pub fn points_to(path: &Path, target: &Path) -> Result<bool> {
    if !path.is_file() {
        return Ok(false);
    }
    let _apt = Apt::new()?;
    unsafe {
        let link = create_link()?;
        let file: IPersistFile = link.cast()?;
        let w = wide(path);
        file.Load(PCWSTR(w.as_ptr()), STGM_READ)?;
        let mut b = vec![0u16; 32768];
        link.GetPath(&mut b, null_mut(), 0)?;
        let n = b.iter().position(|x| *x == 0).unwrap_or(b.len());
        Ok(PathBuf::from(OsString::from_wide(&b[..n]))
            .as_os_str()
            .to_string_lossy()
            .replace(std::path::MAIN_SEPARATOR, "/")
            .eq_ignore_ascii_case(
                &target
                    .to_string_lossy()
                    .replace(std::path::MAIN_SEPARATOR, "/"),
            ))
    }
}
pub fn shortcut(dir: &Path, target: &Path) -> Result<()> {
    std::fs::create_dir_all(dir)?;
    let path = dir.join("SatisHost.lnk");
    if path.exists() {
        ensure!(
            points_to(&path, target)?,
            "An unrelated SatisHost shortcut already exists; it was preserved."
        );
    }
    let _apt = Apt::new()?;
    unsafe {
        let link = create_link()?;
        let w = wide(target);
        link.SetPath(PCWSTR(w.as_ptr()))?;
        link.SetIconLocation(PCWSTR(w.as_ptr()), 0)?;
        let args = wide("--show");
        link.SetArguments(PCWSTR(args.as_ptr()))?;
        let wd = wide(target.parent().context("No install folder")?);
        link.SetWorkingDirectory(PCWSTR(wd.as_ptr()))?;
        let file: IPersistFile = link.cast()?;
        let w = wide(&path);
        file.Save(PCWSTR(w.as_ptr()), true)?;
    }
    Ok(())
}
pub fn remove_our_link(dir: &Path, target: &Path) -> Result<()> {
    let p = dir.join("SatisHost.lnk");
    if points_to(&p, target)? {
        std::fs::remove_file(p)?;
    }
    Ok(())
}
const KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Uninstall\SatisHost.Native";
struct Key(HKEY);
impl Drop for Key {
    fn drop(&mut self) {
        unsafe {
            RegCloseKey(self.0);
        }
    }
}
fn reg_ok(x: u32) -> Result<()> {
    if x != 0 {
        Err(std::io::Error::from_raw_os_error(x as i32).into())
    } else {
        Ok(())
    }
}
fn rw(key: &Key, name: &str, text: &OsStr) -> Result<()> {
    let d = wide(text);
    unsafe {
        reg_ok(RegSetValueExW(
            key.0,
            wide(name).as_ptr(),
            0,
            REG_SZ,
            d.as_ptr().cast(),
            (d.len() * 2) as u32,
        ))
    }
}
fn dw(key: &Key, name: &str, v: u32) -> Result<()> {
    unsafe {
        reg_ok(RegSetValueExW(
            key.0,
            wide(name).as_ptr(),
            0,
            REG_DWORD,
            (&v as *const u32).cast(),
            4,
        ))
    }
}
pub fn registered() -> Result<Option<PathBuf>> {
    let mut k = null_mut();
    let res = unsafe {
        RegOpenKeyExW(
            HKEY_CURRENT_USER,
            wide(KEY).as_ptr(),
            0,
            KEY_QUERY_VALUE,
            &mut k,
        )
    };
    if res == 2 {
        return Ok(None);
    }
    reg_ok(res)?;
    let k = Key(k);
    let mut b = vec![0u16; 32768];
    let mut bytes = (b.len() * 2) as u32;
    unsafe {
        reg_ok(RegGetValueW(
            k.0,
            null(),
            wide("InstallLocation").as_ptr(),
            RRF_RT_REG_SZ,
            null_mut(),
            b.as_mut_ptr().cast(),
            &mut bytes,
        ))?;
    }
    b.truncate((bytes as usize / 2).saturating_sub(1));
    Ok(Some(PathBuf::from(OsString::from_wide(&b))))
}
pub fn register(dir: &Path, size: u64) -> Result<()> {
    let mut k = null_mut();
    unsafe {
        reg_ok(RegCreateKeyExW(
            HKEY_CURRENT_USER,
            wide(KEY).as_ptr(),
            0,
            null(),
            0,
            KEY_SET_VALUE,
            null(),
            &mut k,
            null_mut(),
        ))?
    };
    let k = Key(k);
    rw(&k, "DisplayName", OsStr::new("SatisHost"))?;
    rw(&k, "DisplayVersion", OsStr::new(env!("SATISHOST_VERSION_DISPLAY")))?;
    rw(&k, "Publisher", OsStr::new("DayTia"))?;
    rw(&k, "InstallLocation", dir.as_os_str())?;
    rw(&k, "DisplayIcon", dir.join("SatisHost.exe").as_os_str())?;
    rw(
        &k,
        "UninstallString",
        OsStr::new(&format!(
            "\"{}\" --uninstall",
            dir.join("Uninstall SatisHost.exe").display()
        )),
    )?;
    dw(&k, "NoModify", 1)?;
    dw(&k, "NoRepair", 1)?;
    dw(&k, "EstimatedSize", (size / 1024) as u32)
}
pub fn unregister(dir: &Path) -> Result<()> {
    if registered()?.as_deref() == Some(dir) {
        unsafe { reg_ok(RegDeleteKeyW(HKEY_CURRENT_USER, wide(KEY).as_ptr()))? }
    }
    Ok(())
}
pub fn select_parent() -> Result<Option<PathBuf>> {
    let _apt = Apt::new()?;
    unsafe {
        let f: IFileOpenDialog = CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER)?;
        f.SetOptions(f.GetOptions()? | FOS_PICKFOLDERS | FOS_FORCEFILESYSTEM)?;
        let title = wide("Choose where to install SatisHost");
        f.SetTitle(PCWSTR(title.as_ptr()))?;
        if let Err(e) = f.Show(None) {
            if e.code().0 == 0x800704C7u32 as i32 {
                return Ok(None);
            } else {
                return Err(e.into());
            }
        }
        let item = f.GetResult()?;
        let p = item.GetDisplayName(SIGDN_FILESYSPATH)?;
        let path = PathBuf::from(OsString::from_wide(std::slice::from_raw_parts(
            p.0,
            p.len(),
        )));
        CoTaskMemFree(Some(p.0.cast()));
        Ok(Some(
            if path
                .file_name()
                .is_some_and(|f| f.eq_ignore_ascii_case("SatisHost"))
            {
                path
            } else {
                path.join("SatisHost")
            },
        ))
    }
}
