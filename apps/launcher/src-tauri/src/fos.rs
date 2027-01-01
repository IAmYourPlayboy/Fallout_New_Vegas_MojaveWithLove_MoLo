use std::fs::{self, OpenOptions};
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};
use std::sync::{Arc, Mutex as StdMutex};
use std::time::{Duration, Instant, SystemTime};

use sha2::{Digest, Sha256};

use crate::config::atomic_write_bytes;
use crate::error::MoLoError;
use crate::net::{ActivitySnapshot, ActivitySource};

pub const FOS_MAGIC: &[u8; 11] = b"FO3SAVEGAME";
pub const MAX_FOS_HEADER_SIZE: usize = 4096;
pub const MAX_FOS_PREVIEW_DIM: u32 = 4096;
pub const MAX_FOS_PREVIEW_RGB_BYTES: usize = 48 * 1024 * 1024;
const FOS_PREFIX_LEN: usize = 15; // 11-byte magic + 4-byte LE header size
const FOS_POLL_INTERVAL: Duration = Duration::from_secs(20);
const FOS_DEBOUNCE: Duration = Duration::from_millis(500);

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FosHeader {
    pub version: u32,
    pub width: u32,
    pub height: u32,
    pub save_number: u32,
    pub player_name: String,
    pub player_title: String,
    pub player_level: i32,
    pub location: String,
    pub playtime: String,
    pub header_end_offset: usize,
}

/// Maps Windows LANGID (from `GetUserDefaultUILanguage`) to legacy FNV `.fos` codepage.
pub fn codepage_from_lang_id(lang_id: u16) -> u32 {
    let primary = lang_id & 0x03FF;
    let sublang = lang_id >> 10;
    match primary {
        // Russian, Ukrainian, Belarusian, Bulgarian
        0x19 | 0x22 | 0x23 | 0x02 => 1251,
        // Serbian Cyrillic vs Croatian/Latin
        0x1A => {
            if matches!(sublang, 0x03 | 0x07 | 0x0A | 0x0C) {
                1251
            } else {
                1250
            }
        }
        // Polish, Czech, Slovak, Hungarian
        0x15 | 0x05 | 0x1B | 0x0E => 1250,
        _ => 1252,
    }
}

pub fn codepage_from_pref(pref: Option<&str>) -> u32 {
    if let Some(raw) = pref.map(str::trim) {
        if raw.eq_ignore_ascii_case("CP1251") {
            return 1251;
        }
        if raw.eq_ignore_ascii_case("CP1250") {
            return 1250;
        }
        if raw.eq_ignore_ascii_case("CP1252") {
            return 1252;
        }
    }

    #[cfg(windows)]
    {
        use windows::Win32::Globalization::GetUserDefaultUILanguage;
        let lang_id = unsafe { GetUserDefaultUILanguage() };
        codepage_from_lang_id(lang_id)
    }

    #[cfg(not(windows))]
    {
        1252
    }
}

fn decode_codepage(bytes: &[u8], codepage: u32) -> String {
    if bytes.is_empty() {
        return String::new();
    }

    #[cfg(windows)]
    {
        use windows::Win32::Globalization::{MultiByteToWideChar, MULTI_BYTE_TO_WIDE_CHAR_FLAGS};

        let needed =
            unsafe { MultiByteToWideChar(codepage, MULTI_BYTE_TO_WIDE_CHAR_FLAGS(0), bytes, None) };
        if needed > 0 {
            let mut wide = vec![0u16; needed as usize];
            let written = unsafe {
                MultiByteToWideChar(
                    codepage,
                    MULTI_BYTE_TO_WIDE_CHAR_FLAGS(0),
                    bytes,
                    Some(&mut wide),
                )
            };
            if written > 0 {
                wide.truncate(written as usize);
                return String::from_utf16_lossy(&wide);
            }
        }
    }

    let _ = codepage;
    String::from_utf8_lossy(bytes).into_owned()
}

struct HeaderReader<'a> {
    data: &'a [u8],
    pos: usize,
}

impl<'a> HeaderReader<'a> {
    fn new(data: &'a [u8]) -> Self {
        Self { data, pos: 0 }
    }

    fn take(&mut self, n: usize) -> Result<&'a [u8], String> {
        let end = self
            .pos
            .checked_add(n)
            .ok_or_else(|| "FOS header offset overflow".to_string())?;
        if end > self.data.len() {
            return Err("FOS header truncated".to_string());
        }
        let slice = &self.data[self.pos..end];
        self.pos = end;
        Ok(slice)
    }

    fn expect_pipe(&mut self) -> Result<(), String> {
        let b = self.take(1)?[0];
        if b != b'|' {
            return Err(format!(
                "expected '|' delimiter in FOS header, got 0x{b:02X}"
            ));
        }
        Ok(())
    }

    fn read_u16(&mut self) -> Result<u16, String> {
        let b = self.take(2)?;
        Ok(u16::from_le_bytes([b[0], b[1]]))
    }

    fn read_u32(&mut self) -> Result<u32, String> {
        let b = self.take(4)?;
        Ok(u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
    }

    fn read_i32(&mut self) -> Result<i32, String> {
        let b = self.take(4)?;
        Ok(i32::from_le_bytes([b[0], b[1], b[2], b[3]]))
    }

    fn read_piped_string(&mut self, codepage: u32) -> Result<String, String> {
        let len = usize::from(self.read_u16()?);
        self.expect_pipe()?;
        let raw = self.take(len)?;
        self.expect_pipe()?;
        Ok(decode_codepage(raw, codepage))
    }
}

pub fn parse_fos_header_bytes(buf: &[u8], codepage: u32) -> Result<FosHeader, String> {
    if buf.len() < FOS_PREFIX_LEN {
        return Err("FOS buffer smaller than 15-byte header prefix".to_string());
    }
    if &buf[0..11] != FOS_MAGIC {
        return Err("invalid FOS magic (expected FO3SAVEGAME)".to_string());
    }
    let header_size = u32::from_le_bytes([buf[11], buf[12], buf[13], buf[14]]) as usize;
    if header_size == 0 || header_size > MAX_FOS_HEADER_SIZE {
        return Err(format!(
            "FOS saveHeaderSize {header_size} out of bounds (1..={MAX_FOS_HEADER_SIZE})"
        ));
    }
    let header_end_offset = FOS_PREFIX_LEN + header_size;
    if buf.len() < header_end_offset {
        return Err("FOS buffer shorter than declared saveHeaderSize".to_string());
    }

    let mut r = HeaderReader::new(&buf[FOS_PREFIX_LEN..header_end_offset]);
    let version = r.read_u32()?;
    r.expect_pipe()?;
    let _engine_lang = r.take(64)?;
    r.expect_pipe()?;
    let width = r.read_u32()?;
    r.expect_pipe()?;
    let height = r.read_u32()?;
    r.expect_pipe()?;
    let save_number = r.read_u32()?;
    r.expect_pipe()?;
    let player_name = r.read_piped_string(codepage)?;
    let player_title = r.read_piped_string(codepage)?;
    let player_level = r.read_i32()?;
    r.expect_pipe()?;
    let location = r.read_piped_string(codepage)?;
    let playtime = r.read_piped_string(codepage)?;

    Ok(FosHeader {
        version,
        width,
        height,
        save_number,
        player_name,
        player_title,
        player_level,
        location,
        playtime,
        header_end_offset,
    })
}

pub fn read_fos_header_file(path: &Path, codepage: u32) -> Result<FosHeader, String> {
    let mut opts = OpenOptions::new();
    opts.read(true);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        // FILE_SHARE_READ (1) | FILE_SHARE_WRITE (2) | FILE_SHARE_DELETE (4) = 7
        opts.share_mode(7);
    }

    let mut file = opts
        .open(path)
        .map_err(|e| format!("failed to open FOS file {}: {e}", path.display()))?;

    let mut buf = vec![0u8; FOS_PREFIX_LEN + MAX_FOS_HEADER_SIZE];
    let mut total = 0usize;
    while total < buf.len() {
        match file.read(&mut buf[total..]) {
            Ok(0) => break,
            Ok(n) => total += n,
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(format!("failed to read FOS file {}: {e}", path.display())),
        }
    }
    buf.truncate(total);
    parse_fos_header_bytes(&buf, codepage)
}

/// Validates RGB24 preview dimensions and remaining file size strictly before allocation.
pub fn validate_fos_preview_bounds(
    header: &FosHeader,
    total_file_len: u64,
) -> Result<usize, String> {
    if header.width == 0
        || header.height == 0
        || header.width > MAX_FOS_PREVIEW_DIM
        || header.height > MAX_FOS_PREVIEW_DIM
    {
        return Err(format!(
            "FOS preview dimensions {}x{} out of bounds (1..={MAX_FOS_PREVIEW_DIM})",
            header.width, header.height
        ));
    }
    let declared_bytes = (header.width as usize)
        .checked_mul(header.height as usize)
        .and_then(|px| px.checked_mul(3))
        .ok_or_else(|| "FOS preview byte size overflow".to_string())?;
    if declared_bytes > MAX_FOS_PREVIEW_RGB_BYTES {
        return Err(format!(
            "FOS preview size {declared_bytes} exceeds cap {MAX_FOS_PREVIEW_RGB_BYTES}"
        ));
    }
    let remaining = total_file_len
        .checked_sub(header.header_end_offset as u64)
        .ok_or_else(|| "FOS file shorter than header_end_offset".to_string())?;
    if (declared_bytes as u64) > remaining {
        return Err(format!(
            "FOS declared preview bytes {declared_bytes} exceed remaining file size {remaining}"
        ));
    }
    Ok(declared_bytes)
}

/// Opens a `.fos` file with `FILE_SHARE_READ | WRITE | DELETE` and extracts both the parsed header
/// and validated RGB24 preview pixels.
pub fn read_fos_header_and_rgb24(
    path: &Path,
    codepage: u32,
) -> Result<(FosHeader, Vec<u8>), String> {
    let mut opts = OpenOptions::new();
    opts.read(true);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        opts.share_mode(7);
    }

    let mut file = opts
        .open(path)
        .map_err(|e| format!("failed to open FOS file {}: {e}", path.display()))?;
    let file_len = file
        .metadata()
        .map_err(|e| format!("failed to stat FOS file {}: {e}", path.display()))?
        .len();

    let mut hdr_buf = vec![0u8; FOS_PREFIX_LEN + MAX_FOS_HEADER_SIZE];
    let mut total = 0usize;
    while total < hdr_buf.len() {
        match file.read(&mut hdr_buf[total..]) {
            Ok(0) => break,
            Ok(n) => total += n,
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(format!("failed to read FOS header {}: {e}", path.display())),
        }
    }
    hdr_buf.truncate(total);
    let header = parse_fos_header_bytes(&hdr_buf, codepage)?;
    let declared_bytes = validate_fos_preview_bounds(&header, file_len)?;

    file.seek(SeekFrom::Start(header.header_end_offset as u64))
        .map_err(|e| format!("failed to seek FOS preview {}: {e}", path.display()))?;
    let mut rgb = vec![0u8; declared_bytes];
    file.read_exact(&mut rgb)
        .map_err(|e| format!("failed to read FOS RGB24 preview {}: {e}", path.display()))?;
    Ok((header, rgb))
}

fn crc32_ieee(bytes: &[u8]) -> u32 {
    let mut crc = 0xFFFF_FFFFu32;
    for &b in bytes {
        crc ^= u32::from(b);
        for _ in 0..8 {
            let mask = (crc & 1).wrapping_neg();
            crc = (crc >> 1) ^ (0xEDB8_8320u32 & mask);
        }
    }
    !crc
}

fn adler32(bytes: &[u8]) -> u32 {
    const MOD_ADLER: u32 = 65521;
    let mut s1 = 1u32;
    let mut s2 = 0u32;
    for &b in bytes {
        s1 = (s1 + u32::from(b)) % MOD_ADLER;
        s2 = (s2 + s1) % MOD_ADLER;
    }
    (s2 << 16) | s1
}

fn push_png_chunk(out: &mut Vec<u8>, chunk_type: &[u8; 4], payload: &[u8]) {
    out.extend_from_slice(&(payload.len() as u32).to_be_bytes());
    let crc_start = out.len();
    out.extend_from_slice(chunk_type);
    out.extend_from_slice(payload);
    let crc = crc32_ieee(&out[crc_start..]);
    out.extend_from_slice(&crc.to_be_bytes());
}

/// Pure safe Rust RFC-2083 PNG encoder (stored zlib blocks, RGB24 color type 2) with zero extra crates.
pub fn encode_rgb24_to_png(width: u32, height: u32, rgb24: &[u8]) -> Result<Vec<u8>, String> {
    let expected = (width as usize)
        .checked_mul(height as usize)
        .and_then(|p| p.checked_mul(3))
        .ok_or_else(|| "PNG dimension overflow".to_string())?;
    if width == 0 || height == 0 || rgb24.len() != expected {
        return Err("Invalid RGB24 buffer dimensions for PNG encoding".to_string());
    }

    let stride = (width as usize) * 3;
    let raw_len = (height as usize) * (stride + 1);
    let mut raw = Vec::with_capacity(raw_len);
    for row in 0..(height as usize) {
        raw.push(0u8); // Filter type 0 (None)
        let start = row * stride;
        raw.extend_from_slice(&rgb24[start..start + stride]);
    }

    // Wrap raw scanlines in valid zlib stored blocks (max 65535 B per block)
    let mut zlib = Vec::with_capacity(raw.len() + 64);
    zlib.push(0x78); // CMF: deflate, 32K window
    zlib.push(0x01); // FLG: no dict, check bits valid (0x7801 % 31 == 0)
    let mut offset = 0usize;
    while offset < raw.len() {
        let chunk_len = (raw.len() - offset).min(65535);
        let is_final = offset + chunk_len == raw.len();
        zlib.push(if is_final { 0x01 } else { 0x00 });
        let len_u16 = chunk_len as u16;
        zlib.extend_from_slice(&len_u16.to_le_bytes());
        zlib.extend_from_slice(&(!len_u16).to_le_bytes());
        zlib.extend_from_slice(&raw[offset..offset + chunk_len]);
        offset += chunk_len;
    }
    zlib.extend_from_slice(&adler32(&raw).to_be_bytes());

    let mut png = Vec::with_capacity(zlib.len() + 64);
    png.extend_from_slice(b"\x89PNG\r\n\x1a\n");

    let mut ihdr = [0u8; 13];
    ihdr[0..4].copy_from_slice(&width.to_be_bytes());
    ihdr[4..8].copy_from_slice(&height.to_be_bytes());
    ihdr[8] = 8; // bit depth
    ihdr[9] = 2; // color type = Truecolor RGB
    ihdr[10] = 0;
    ihdr[11] = 0;
    ihdr[12] = 0;
    push_png_chunk(&mut png, b"IHDR", &ihdr);
    push_png_chunk(&mut png, b"IDAT", &zlib);
    push_png_chunk(&mut png, b"IEND", &[]);
    Ok(png)
}

/// Extracts and caches a `.fos` RGB24 preview thumbnail at `<thumb_cache_dir>/<sha256>.png`.
pub fn extract_fos_preview_png(
    fos_path: &Path,
    thumb_cache_dir: &Path,
    codepage: u32,
) -> Result<PathBuf, MoLoError> {
    let mut opts = OpenOptions::new();
    opts.read(true);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        opts.share_mode(7);
    }
    let mut f = opts.open(fos_path)?;
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 65_536];
    loop {
        let n = f.read(&mut buf)?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    let sha_hex = format!("{:x}", hasher.finalize());
    drop(f);

    let out_path = thumb_cache_dir.join(format!("{sha_hex}.png"));
    if out_path.is_file() {
        return Ok(out_path);
    }

    let (header, rgb24) =
        read_fos_header_and_rgb24(fos_path, codepage).map_err(MoLoError::Validation)?;
    let png_bytes =
        encode_rgb24_to_png(header.width, header.height, &rgb24).map_err(MoLoError::Validation)?;
    atomic_write_bytes(&out_path, &png_bytes, true)?;
    Ok(out_path)
}

fn is_valid_fos_filename(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    lower.ends_with(".fos") && !lower.ends_with(".bak") && !lower.ends_with(".tmp")
}

pub fn poll_latest_fos_in_dir(saves_dir: &Path, codepage: u32) -> Option<FosHeader> {
    let entries = fs::read_dir(saves_dir).ok()?;
    let mut latest: Option<(SystemTime, PathBuf)> = None;

    for entry in entries.flatten() {
        let path = entry.path();
        let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        if !is_valid_fos_filename(name) {
            continue;
        }
        let Ok(meta) = entry.metadata() else {
            continue;
        };
        if !meta.is_file() {
            continue;
        }
        let modified = meta.modified().unwrap_or(SystemTime::UNIX_EPOCH);
        if latest
            .as_ref()
            .is_none_or(|(prev_mod, _)| modified > *prev_mod)
        {
            latest = Some((modified, path));
        }
    }

    let (_, newest_path) = latest?;
    read_fos_header_file(&newest_path, codepage).ok()
}

pub async fn poll_latest_fos_async(saves_dir: PathBuf, pref: Option<String>) -> Option<FosHeader> {
    tokio::task::spawn_blocking(move || {
        let cp = codepage_from_pref(pref.as_deref());
        poll_latest_fos_in_dir(&saves_dir, cp)
    })
    .await
    .ok()
    .flatten()
}

pub fn default_saves_dir() -> Option<PathBuf> {
    crate::discovery::resolve_documents_dir()
        .map(|docs| docs.join("My Games").join("FalloutNV").join("Saves"))
}

struct CachedFosState {
    header: Option<FosHeader>,
    last_polled_at: Option<Instant>,
    last_changed_at: Option<Instant>,
    encoding_pref: Option<String>,
}

/// Non-blocking `ActivitySource` backed by debounced `spawn_blocking` `.fos` reads.
pub struct FosActivitySource {
    in_game: Arc<AtomicBool>,
    edition: Arc<AtomicU8>,
    saves_dir: Option<PathBuf>,
    state: StdMutex<CachedFosState>,
}

impl FosActivitySource {
    pub fn new(
        in_game: Arc<AtomicBool>,
        edition: Arc<AtomicU8>,
        saves_dir: Option<PathBuf>,
        encoding_pref: Option<String>,
    ) -> Self {
        Self {
            in_game,
            edition,
            saves_dir,
            state: StdMutex::new(CachedFosState {
                header: None,
                last_polled_at: None,
                last_changed_at: None,
                encoding_pref,
            }),
        }
    }

    pub fn set_encoding_pref(&self, pref: Option<String>) {
        if let Ok(mut guard) = self.state.lock() {
            if guard.encoding_pref != pref {
                guard.encoding_pref = pref;
                guard.last_polled_at = None;
                guard.last_changed_at = None;
            }
        }
    }

    pub fn set_in_game(&self, in_game: bool, edition: u8) {
        self.edition.store(edition, Ordering::Release);
        let prev = self.in_game.swap(in_game, Ordering::AcqRel);
        if !in_game {
            if let Ok(mut guard) = self.state.lock() {
                guard.header = None;
                guard.last_polled_at = None;
            }
        } else if !prev {
            if let Ok(mut guard) = self.state.lock() {
                guard.last_polled_at = None;
            }
        }
    }

    /// Lazily refreshes `.fos` header off the Tokio executor (`spawn_blocking`) every 20s while `in_game`.
    pub async fn refresh_if_due(&self, force: bool) -> bool {
        if !self.in_game.load(Ordering::Acquire) {
            return false;
        }
        let Some(saves_dir) = self.saves_dir.clone() else {
            return false;
        };

        let (should_poll, pref) = {
            let Ok(guard) = self.state.lock() else {
                return false;
            };
            let due = force
                || guard
                    .last_polled_at
                    .is_none_or(|t| t.elapsed() >= FOS_POLL_INTERVAL);
            let debounced = guard
                .last_changed_at
                .is_none_or(|t| t.elapsed() >= FOS_DEBOUNCE);
            (due && debounced, guard.encoding_pref.clone())
        };

        if !should_poll {
            return false;
        }

        let parsed = poll_latest_fos_async(saves_dir, pref).await;
        if let Ok(mut guard) = self.state.lock() {
            guard.last_polled_at = Some(Instant::now());
            if guard.header != parsed {
                guard.header = parsed;
                guard.last_changed_at = Some(Instant::now());
                return true;
            }
        }
        false
    }
}

impl ActivitySource for FosActivitySource {
    fn poll_activity(&self) -> ActivitySnapshot {
        let in_game = self.in_game.load(Ordering::Acquire);
        let edition = self.edition.load(Ordering::Acquire);
        if !in_game {
            return ActivitySnapshot {
                in_game: false,
                edition,
                location: None,
                player_name: None,
                level: None,
            };
        }
        let header = self.state.lock().ok().and_then(|g| g.header.clone());
        match header {
            Some(h) => ActivitySnapshot {
                in_game: true,
                edition,
                location: Some(h.location),
                player_name: Some(h.player_name),
                level: u32::try_from(h.player_level).ok(),
            },
            None => ActivitySnapshot {
                in_game: true,
                edition,
                location: None,
                player_name: None,
                level: None,
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use molo_net_proto::sanitize::sanitize_optional_location;

    fn build_synthetic_fos(
        name: &[u8],
        title: &[u8],
        level: i32,
        loc: &[u8],
        playtime: &[u8],
    ) -> Vec<u8> {
        let mut hdr = Vec::new();
        hdr.extend_from_slice(&48u32.to_le_bytes());
        hdr.push(b'|');
        let mut lang = [0u8; 64];
        lang[..7].copy_from_slice(b"ENGLISH");
        hdr.extend_from_slice(&lang);
        hdr.push(b'|');
        hdr.extend_from_slice(&512u32.to_le_bytes());
        hdr.push(b'|');
        hdr.extend_from_slice(&288u32.to_le_bytes());
        hdr.push(b'|');
        hdr.extend_from_slice(&31u32.to_le_bytes());
        hdr.push(b'|');
        for field in [name, title] {
            hdr.extend_from_slice(&(field.len() as u16).to_le_bytes());
            hdr.push(b'|');
            hdr.extend_from_slice(field);
            hdr.push(b'|');
        }
        hdr.extend_from_slice(&level.to_le_bytes());
        hdr.push(b'|');
        for field in [loc, playtime] {
            hdr.extend_from_slice(&(field.len() as u16).to_le_bytes());
            hdr.push(b'|');
            hdr.extend_from_slice(field);
            hdr.push(b'|');
        }
        let mut file = Vec::new();
        file.extend_from_slice(b"FO3SAVEGAME");
        file.extend_from_slice(&(hdr.len() as u32).to_le_bytes());
        file.extend_from_slice(&hdr);
        file.extend_from_slice(&[0x11, 0x22, 0x33]); // RGB24 pixels start
        file
    }

    #[test]
    fn parses_real_fnv_cp1251_and_cp1250_headers_and_ignores_bak_tmp() {
        let loc_cp1251: &[u8] = &[
            0xD0, 0xC5, 0xCF, 0xCA, 0xCE, 0xCD, 0xCD, 0x20, 0x2D, 0x20, 0xEE, 0xF4, 0xE8, 0xF1,
            0xFB, 0x20, 0x31, 0x2D, 0xE3, 0xEE, 0x20, 0xFD, 0xF2, 0xE0, 0xE6, 0xE0,
        ];
        let raw = build_synthetic_fos(
            b"\xC3\xE8\xF4",
            b"\xC8\xE7\xE3\xED\xE0\xED\xED\xE8\xEA",
            2,
            loc_cp1251,
            b"005.07.51",
        );
        let parsed = parse_fos_header_bytes(&raw, 1251).expect("parse cp1251");
        assert_eq!(parsed.player_name, "Гиф");
        assert_eq!(parsed.player_title, "Изгнанник");
        assert_eq!(parsed.player_level, 2);
        assert_eq!(parsed.location, "РЕПКОНН - офисы 1-го этажа");
        assert_eq!(parsed.playtime, "005.07.51");
        assert_eq!(parsed.width, 512);
        assert_eq!(parsed.height, 288);
        assert!(sanitize_optional_location(&parsed.location).is_ok());

        // CP1250 Polish bytes: "Łódź" -> 0xA3, 0xF3, 0x64, 0x9F
        let raw_pl = build_synthetic_fos(
            b"Jan",
            b"Kurier",
            5,
            &[0xA3, 0xF3, 0x64, 0x9F],
            b"001.00.00",
        );
        let parsed_pl = parse_fos_header_bytes(&raw_pl, 1250).expect("parse cp1250");
        assert_eq!(parsed_pl.location, "Łódź");

        // File polling ignores .tmp and .bak and FILE_SHARE_DELETE allows deleting file
        let tmp = tempfile::tempdir().expect("tmp");
        let fos_path = tmp.path().join("save1.fos");
        std::fs::write(&fos_path, &raw).expect("w");
        std::fs::write(tmp.path().join("save2.fos.tmp"), &raw_pl).expect("w tmp");
        std::fs::write(tmp.path().join("save3.fos.bak"), &raw_pl).expect("w bak");

        // Keep an open share_mode(7) handle while verifying delete succeeds on Windows
        #[cfg(windows)]
        {
            use std::os::windows::fs::OpenOptionsExt;
            let _held = OpenOptions::new()
                .read(true)
                .share_mode(7)
                .open(&fos_path)
                .expect("open share_mode 7");
            let parsed_while_open = read_fos_header_file(&fos_path, 1251).expect("read while open");
            assert_eq!(parsed_while_open.location, "РЕПКОНН - офисы 1-го этажа");
            std::fs::remove_file(&fos_path).expect("delete while held with FILE_SHARE_DELETE");
        }
        std::fs::write(&fos_path, &raw).expect("rewrite");
        let latest = poll_latest_fos_in_dir(tmp.path(), 1251).expect("latest");
        assert_eq!(latest.location, "РЕПКОНН - офисы 1-го этажа");
    }

    #[test]
    fn rejects_oversized_header_and_url_location() {
        let mut bad = Vec::new();
        bad.extend_from_slice(FOS_MAGIC);
        bad.extend_from_slice(&5000u32.to_le_bytes());
        bad.resize(5020, b'|');
        assert!(parse_fos_header_bytes(&bad, 1251).is_err());

        let url_fos = build_synthetic_fos(
            b"Test",
            b"Title",
            1,
            b"https://evil.example/phish",
            b"000.01.00",
        );
        let parsed = parse_fos_header_bytes(&url_fos, 1252).expect("parsed");
        assert!(sanitize_optional_location(&parsed.location).is_err());
    }

    #[test]
    fn lang_id_maps_expected_codepages() {
        assert_eq!(codepage_from_lang_id(0x0419), 1251); // ru-RU
        assert_eq!(codepage_from_lang_id(0x0415), 1250); // pl-PL
        assert_eq!(codepage_from_lang_id(0x0405), 1250); // cs-CZ
        assert_eq!(codepage_from_lang_id(0x0409), 1252); // en-US
    }
}
