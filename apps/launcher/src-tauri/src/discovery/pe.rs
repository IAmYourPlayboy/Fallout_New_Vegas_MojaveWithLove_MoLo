use std::fs::File;
use std::io::Read;
use std::path::Path;

use sha2::{Digest, Sha256};

use crate::error::MoLoError;

const IMAGE_FILE_LARGE_ADDRESS_AWARE: u16 = 0x0020;
const PE32_MAGIC: u16 = 0x010B;
const PE32_PLUS_MAGIC: u16 = 0x020B;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PeInfo {
    pub is_laa_4gb: bool,
    pub timestamp: u32,
    pub size_bytes: u64,
    pub sha256_hex: String,
    pub file_version: Option<String>,
}

fn read_u16_le(bytes: &[u8], off: usize) -> Option<u16> {
    let slice = bytes.get(off..off.checked_add(2)?)?;
    Some(u16::from_le_bytes([slice[0], slice[1]]))
}

fn read_u32_le(bytes: &[u8], off: usize) -> Option<u32> {
    let slice = bytes.get(off..off.checked_add(4)?)?;
    Some(u32::from_le_bytes([slice[0], slice[1], slice[2], slice[3]]))
}

pub fn parse_pe_laa(bytes: &[u8]) -> Result<(bool, u32), MoLoError> {
    if bytes.len() < 0x40 {
        return Err(MoLoError::InvalidExecutable(
            "file too small for DOS header".to_string(),
        ));
    }
    if bytes[0] != b'M' || bytes[1] != b'Z' {
        return Err(MoLoError::InvalidExecutable(
            "missing MZ signature".to_string(),
        ));
    }

    let pe_off = read_u32_le(bytes, 0x3C)
        .ok_or_else(|| MoLoError::InvalidExecutable("unable to read e_lfanew offset".to_string()))?
        as usize;

    let sig = bytes.get(pe_off..pe_off.saturating_add(4));
    if sig != Some(b"PE\0\0") {
        return Err(MoLoError::InvalidExecutable(
            "missing or out-of-bounds PE signature".to_string(),
        ));
    }

    let coff = pe_off
        .checked_add(4)
        .ok_or_else(|| MoLoError::InvalidExecutable("PE offset overflow".to_string()))?;
    let timestamp = read_u32_le(bytes, coff.saturating_add(4))
        .ok_or_else(|| MoLoError::InvalidExecutable("truncated COFF timestamp".to_string()))?;
    let opt_size = read_u16_le(bytes, coff.saturating_add(16))
        .ok_or_else(|| MoLoError::InvalidExecutable("truncated COFF header".to_string()))?
        as usize;
    let characteristics = read_u16_le(bytes, coff.saturating_add(18)).ok_or_else(|| {
        MoLoError::InvalidExecutable("truncated COFF characteristics".to_string())
    })?;

    let opt = coff
        .checked_add(20)
        .ok_or_else(|| MoLoError::InvalidExecutable("optional header overflow".to_string()))?;
    if opt_size < 2 || bytes.get(opt..opt.saturating_add(opt_size)).is_none() {
        return Err(MoLoError::InvalidExecutable(
            "optional header truncated".to_string(),
        ));
    }

    let magic = read_u16_le(bytes, opt)
        .ok_or_else(|| MoLoError::InvalidExecutable("missing optional header magic".to_string()))?;
    if magic != PE32_MAGIC && magic != PE32_PLUS_MAGIC {
        return Err(MoLoError::InvalidExecutable(format!(
            "unsupported PE optional header magic 0x{magic:04X}"
        )));
    }

    let is_laa = (characteristics & IMAGE_FILE_LARGE_ADDRESS_AWARE) != 0;
    Ok((is_laa, timestamp))
}

#[cfg(windows)]
pub fn read_win32_file_version(path: &Path) -> Option<String> {
    use std::ffi::c_void;
    use std::os::windows::ffi::OsStrExt;
    use windows::core::PCWSTR;
    use windows::Win32::Storage::FileSystem::{
        GetFileVersionInfoSizeW, GetFileVersionInfoW, VerQueryValueW, VS_FIXEDFILEINFO,
    };

    let wide: Vec<u16> = path
        .as_os_str()
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();
    let mut handle = 0u32;
    let size = unsafe { GetFileVersionInfoSizeW(PCWSTR(wide.as_ptr()), Some(&mut handle)) };
    if size == 0 {
        return None;
    }

    let mut buffer = vec![0u8; size as usize];
    let ok = unsafe {
        GetFileVersionInfoW(
            PCWSTR(wide.as_ptr()),
            0,
            size,
            buffer.as_mut_ptr().cast::<c_void>(),
        )
    };
    if ok.is_err() {
        return None;
    }

    let subblock: Vec<u16> = "\\\0".encode_utf16().collect();
    let mut ptr: *mut c_void = std::ptr::null_mut();
    let mut len = 0u32;
    let queried = unsafe {
        VerQueryValueW(
            buffer.as_ptr().cast::<c_void>(),
            PCWSTR(subblock.as_ptr()),
            &mut ptr,
            &mut len,
        )
    };
    if !queried.as_bool()
        || ptr.is_null()
        || (len as usize) < std::mem::size_of::<VS_FIXEDFILEINFO>()
    {
        return None;
    }

    let info = unsafe { std::ptr::read_unaligned(ptr as *const VS_FIXEDFILEINFO) };
    let major = (info.dwFileVersionMS >> 16) & 0xFFFF;
    let minor = info.dwFileVersionMS & 0xFFFF;
    let build = (info.dwFileVersionLS >> 16) & 0xFFFF;
    let rev = info.dwFileVersionLS & 0xFFFF;
    Some(format!("{major}.{minor}.{build}.{rev}"))
}

#[cfg(not(windows))]
pub fn read_win32_file_version(_path: &Path) -> Option<String> {
    None
}

pub fn inspect_exe(path: &Path) -> Result<PeInfo, MoLoError> {
    let mut file = File::open(path)?;
    let size_bytes = file.metadata()?.len();

    let mut header_buf = vec![0u8; 4096.min(size_bytes as usize)];
    if !header_buf.is_empty() {
        file.read_exact(&mut header_buf)?;
    }
    let (is_laa_4gb, timestamp) = parse_pe_laa(&header_buf)?;

    let mut hasher = Sha256::new();
    hasher.update(&header_buf);
    let mut chunk = [0u8; 65536];
    loop {
        let n = file.read(&mut chunk)?;
        if n == 0 {
            break;
        }
        hasher.update(&chunk[..n]);
    }
    let digest = hasher.finalize();
    let mut sha256_hex = String::with_capacity(64);
    for b in digest {
        use std::fmt::Write;
        let _ = write!(&mut sha256_hex, "{b:02x}");
    }

    let file_version = read_win32_file_version(path);

    Ok(PeInfo {
        is_laa_4gb,
        timestamp,
        size_bytes,
        sha256_hex,
        file_version,
    })
}

#[cfg(test)]
pub(crate) fn build_synthetic_pe32(laa_enabled: bool) -> Vec<u8> {
    let mut buf = vec![0u8; 0x200];
    buf[0] = b'M';
    buf[1] = b'Z';
    let pe_off: u32 = 0x80;
    buf[0x3C..0x40].copy_from_slice(&pe_off.to_le_bytes());

    let p = pe_off as usize;
    buf[p] = b'P';
    buf[p + 1] = b'E';
    let coff = p + 4;
    buf[coff..coff + 2].copy_from_slice(&0x014Cu16.to_le_bytes());
    buf[coff + 4..coff + 8].copy_from_slice(&0x4E1B2C3Du32.to_le_bytes());
    buf[coff + 16..coff + 18].copy_from_slice(&0xE0u16.to_le_bytes());
    let mut chars: u16 = 0x0102;
    if laa_enabled {
        chars |= 0x0020;
    }
    buf[coff + 18..coff + 20].copy_from_slice(&chars.to_le_bytes());
    let opt = coff + 20;
    buf[opt..opt + 2].copy_from_slice(&0x010Bu16.to_le_bytes());
    buf
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_synthetic_pe32_laa_flag() {
        let pe_off = build_synthetic_pe32(false);
        let (laa, ts) = parse_pe_laa(&pe_off).expect("valid synthetic PE32");
        assert!(!laa);
        assert_eq!(ts, 0x4E1B2C3D);

        let pe_on = build_synthetic_pe32(true);
        let (laa_on, _) = parse_pe_laa(&pe_on).expect("valid synthetic PE32 LAA");
        assert!(laa_on);
    }

    #[test]
    fn rejects_corrupt_and_truncated_pe_without_panicking() {
        assert!(matches!(
            parse_pe_laa(&[]),
            Err(MoLoError::InvalidExecutable(_))
        ));
        assert!(matches!(
            parse_pe_laa(b"NOT_A_PE_FILE_AT_ALL_0123456789"),
            Err(MoLoError::InvalidExecutable(_))
        ));
        let mut bad_lfanew = build_synthetic_pe32(false);
        bad_lfanew[0x3C..0x40].copy_from_slice(&0xFFFF_FFF0u32.to_le_bytes());
        assert!(matches!(
            parse_pe_laa(&bad_lfanew),
            Err(MoLoError::InvalidExecutable(_))
        ));
    }
}
