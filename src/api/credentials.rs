use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use std::{
    fs,
    path::{Path, PathBuf},
};
use zeroize::Zeroizing;

#[derive(Serialize, Deserialize)]
struct Record {
    installation: String,
    pin: String,
    token: String,
}

fn record_path(root: &Path, port: u16) -> PathBuf {
    root.join(format!("api-auth-{port}.bin"))
}

pub fn valid_token(value: &str) -> bool {
    (1..=8192).contains(&value.len()) && value.bytes().all(|byte| byte.is_ascii_graphic())
}

pub fn save(root: &Path, port: u16, installation: &Path, pin: &str, token: &str) -> Result<()> {
    use std::io::Write;
    let installation = canonical_name(installation)?;
    ensure!(valid_token(token), "Invalid app token received");
    let payload = Zeroizing::new(serde_json::to_vec(&serde_json::json!({
        "installation": installation, "pin": pin, "token": token
    }))?);
    let bytes = protect(&payload, true)?;
    let mut file = tempfile::NamedTempFile::new_in(root)?;
    file.write_all(&bytes)?;
    file.as_file().sync_all()?;
    file.persist(record_path(root, port))?;
    Ok(())
}

pub fn load(
    root: &Path,
    port: u16,
    installation: &Path,
    pin: &str,
) -> Result<Option<Zeroizing<String>>> {
    let bytes = match fs::read(record_path(root, port)) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error.into()),
    };
    ensure!(
        bytes.len() <= 65536,
        "Saved connection credential is invalid"
    );
    let payload = protect(&bytes, false)?;
    let Record {
        installation: saved,
        pin: saved_pin,
        token,
    } = serde_json::from_slice(&payload)?;
    let token = Zeroizing::new(token);
    if !saved.eq_ignore_ascii_case(&canonical_name(installation)?)
        || saved_pin != pin
        || !valid_token(&token)
    {
        return Ok(None);
    }
    Ok(Some(token))
}

pub fn clear(root: &Path, port: u16) -> Result<()> {
    match fs::remove_file(record_path(root, port)) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error.into()),
    }
}

fn canonical_name(path: &Path) -> Result<String> {
    Ok(path
        .canonicalize()
        .context("Verify the selected server installation")?
        .to_string_lossy()
        .into_owned())
}

#[cfg(windows)]
fn protect(bytes: &[u8], encrypt: bool) -> Result<Zeroizing<Vec<u8>>> {
    use std::{ptr, slice};
    use windows_sys::Win32::{
        Foundation::LocalFree,
        Security::Cryptography::{
            CRYPT_INTEGER_BLOB, CRYPTPROTECT_UI_FORBIDDEN, CryptProtectData, CryptUnprotectData,
        },
    };
    let input = CRYPT_INTEGER_BLOB {
        cbData: u32::try_from(bytes.len())?,
        pbData: bytes.as_ptr() as *mut u8,
    };
    let mut output = CRYPT_INTEGER_BLOB {
        cbData: 0,
        pbData: ptr::null_mut(),
    };
    // DPAPI borrows the input; Windows owns the returned buffer until LocalFree.
    let ok = unsafe {
        if encrypt {
            CryptProtectData(
                &input,
                ptr::null(),
                ptr::null(),
                ptr::null(),
                ptr::null(),
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut output,
            )
        } else {
            CryptUnprotectData(
                &input,
                ptr::null_mut(),
                ptr::null(),
                ptr::null(),
                ptr::null(),
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut output,
            )
        }
    };
    if ok == 0 {
        return Err(std::io::Error::last_os_error())
            .context("Open Windows-protected SatisHost credentials");
    }
    ensure!(
        !output.pbData.is_null(),
        "Windows did not return a credential buffer"
    );
    let result = unsafe {
        use zeroize::Zeroize;
        let buffer = slice::from_raw_parts_mut(output.pbData, output.cbData as usize);
        let result = Zeroizing::new(buffer.to_vec());
        buffer.zeroize();
        LocalFree(output.pbData.cast());
        result
    };
    Ok(result)
}

#[cfg(not(windows))]
fn protect(_bytes: &[u8], _encrypt: bool) -> Result<Zeroizing<Vec<u8>>> {
    anyhow::bail!("This build does not have Windows credential protection")
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;

    #[test]
    fn stored_token_round_trips_only_for_matching_install_and_pin() -> Result<()> {
        let data = tempfile::tempdir()?;
        let first = tempfile::tempdir()?;
        let other = tempfile::tempdir()?;
        let secret = "unit-test-fixture-no-real-secret";
        save(data.path(), 31465, first.path(), "fixed-pin", secret)?;
        assert!(
            !fs::read(record_path(data.path(), 31465))?
                .windows(secret.len())
                .any(|window| window == secret.as_bytes())
        );
        assert_eq!(
            load(data.path(), 31465, first.path(), "fixed-pin")?
                .as_deref()
                .map(String::as_str),
            Some(secret)
        );
        assert!(load(data.path(), 31465, other.path(), "fixed-pin")?.is_none());
        assert!(load(data.path(), 31465, first.path(), "changed-pin")?.is_none());
        clear(data.path(), 31465)?;
        assert!(load(data.path(), 31465, first.path(), "fixed-pin")?.is_none());
        Ok(())
    }
}
