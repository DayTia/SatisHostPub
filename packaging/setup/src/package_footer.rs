//! Bounded metadata for old and new self-extracting Windows packages.
//! V1: installer PE | XZ hub | V1 footer. The installer PE was reused for removal.
//! V2: installer PE | separate maintenance PE | XZ hub | V2 footer.
use anyhow::{Result, ensure};
use std::io::{Read, Seek, SeekFrom};

pub(crate) const V1: &[u8; 16] = b"SatisHostSetupV1";
pub(crate) const V2: &[u8; 16] = b"SatisHostSetupV2";
const V1_LEN: i64 = 64;
const V2_LEN: i64 = 104;
const MAX_HUB: u64 = 256 << 20;
const MAX_MAINTENANCE: u64 = 16 << 20;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Maintenance {
    pub offset: u64,
    pub bytes: u64,
    pub sha256: [u8; 32],
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Footer {
    pub payload_offset: u64,
    pub compressed: u64,
    pub plain: u64,
    pub sha256: [u8; 32],
    pub maintenance: Option<Maintenance>,
}

fn le64(slice: &[u8]) -> u64 {
    u64::from_le_bytes(slice.try_into().expect("eight footer bytes"))
}

fn read_at_end<const N: usize>(source: &mut (impl Read + Seek)) -> Result<[u8; N]> {
    let mut footer = [0; N];
    source.seek(SeekFrom::End(-(N as i64)))?;
    source.read_exact(&mut footer)?;
    Ok(footer)
}

pub(crate) fn read_footer(mut source: impl Read + Seek) -> Result<Footer> {
    let n = source.seek(SeekFrom::End(0))?;
    ensure!(n > V1_LEN as u64, "Missing installation payload.");
    if n > V2_LEN as u64 {
        let b = read_at_end::<{ V2_LEN as usize }>(&mut source)?;
        if &b[..16] == V2 {
            let (compressed, plain, bytes) = (le64(&b[16..24]), le64(&b[24..32]), le64(&b[32..40]));
            ensure!(
                (1..=MAX_HUB).contains(&compressed) && (1024..=MAX_HUB).contains(&plain),
                "Invalid payload sizes."
            );
            ensure!(
                (1024..=MAX_MAINTENANCE).contains(&bytes),
                "Invalid uninstaller size."
            );
            let end = n - V2_LEN as u64;
            ensure!(
                end > compressed + bytes + 1023,
                "Invalid packaged uninstaller or hub offsets."
            );
            let payload_offset = end - compressed;
            return Ok(Footer {
                payload_offset,
                compressed,
                plain,
                sha256: b[40..72].try_into()?,
                maintenance: Some(Maintenance {
                    offset: payload_offset - bytes,
                    bytes,
                    sha256: b[72..104].try_into()?,
                }),
            });
        }
    }
    let b = read_at_end::<{ V1_LEN as usize }>(&mut source)?;
    ensure!(
        &b[..16] == V1,
        "This file is the maintenance tool, not the downloadable installer."
    );
    let (compressed, plain) = (le64(&b[16..24]), le64(&b[24..32]));
    ensure!(
        (1..=MAX_HUB).contains(&compressed)
            && (1024..=MAX_HUB).contains(&plain)
            && n > V1_LEN as u64 + compressed,
        "Invalid payload sizes."
    );
    Ok(Footer {
        payload_offset: n - V1_LEN as u64 - compressed,
        compressed,
        plain,
        sha256: b[32..64].try_into()?,
        maintenance: None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    #[test]
    fn legacy_payload_scope_is_preserved() {
        let mut data = vec![0; 1500];
        data.extend(V1);
        data.extend(100u64.to_le_bytes());
        data.extend(1024u64.to_le_bytes());
        data.extend([0x31; 32]);
        let parsed = read_footer(Cursor::new(data)).unwrap();
        assert_eq!(parsed.payload_offset, 1400);
        assert_eq!(parsed.maintenance, None);
        assert_eq!(parsed.sha256, [0x31; 32]);
    }

    fn separate() -> Vec<u8> {
        let mut data = vec![0; 1500 + 1200 + 100];
        data.extend(V2);
        data.extend(100u64.to_le_bytes());
        data.extend(1024u64.to_le_bytes());
        data.extend(1200u64.to_le_bytes());
        data.extend([0x31; 32]);
        data.extend([0x54; 32]);
        data
    }

    #[test]
    fn separates_both_digests_and_rejects_invalid_maintenance_length() {
        let mut data = separate();
        let payload = read_footer(Cursor::new(&data)).unwrap();
        assert_eq!(payload.payload_offset, 2700);
        assert_eq!(payload.sha256, [0x31; 32]);
        assert_eq!(
            payload.maintenance,
            Some(Maintenance {
                offset: 1500,
                bytes: 1200,
                sha256: [0x54; 32]
            })
        );
        let offset = data.len() - V2_LEN as usize + 32;
        for invalid in [0, 1023, 1750, MAX_MAINTENANCE + 1, u64::MAX] {
            data[offset..offset + 8].copy_from_slice(&invalid.to_le_bytes());
            assert!(read_footer(Cursor::new(&data)).is_err(), "{invalid}");
        }
    }
}
