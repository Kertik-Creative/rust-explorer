use std::collections::hash_map::RandomState;
use std::collections::HashMap;
use std::fmt;
use std::fs::{self, File, OpenOptions};
use std::hash::{BuildHasher, Hasher};
use std::io::{self, Read, Write};
use std::net::{Ipv4Addr, SocketAddr, TcpListener, TcpStream, UdpSocket};
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

#[cfg(windows)]
use std::os::windows::fs::MetadataExt;

use serde::{Deserialize, Serialize};

use crate::core::config::SharedFolderConfig;
use crate::core::snapshot::validate_filename;

pub const LAN_DISCOVERY_PORT: u16 = 45777;
pub const LAN_DEFAULT_TCP_PORT: u16 = 45778;
pub const LAN_MULTICAST_ADDR: Ipv4Addr = Ipv4Addr::new(239, 255, 77, 88);
pub const LAN_MAGIC: &str = "rust-explorer-lan-v1";
pub const MAX_HEADER_BYTES: usize = 64 * 1024;
pub const MAX_CONCURRENT_CONNS: usize = 32;
const IO_CHUNK_BYTES: usize = 64 * 1024;
const METADATA_TIMEOUT: Duration = Duration::from_secs(10);
const STREAM_TIMEOUT: Duration = Duration::from_secs(30);
const PEER_TTL: Duration = Duration::from_secs(8);
const BEACON_INTERVAL: Duration = Duration::from_secs(2);

/// Public summary of a shared folder advertised by a `rust-explorer` peer.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PublishedShareInfo {
    pub share_id: String,
    pub name: String,
    pub writable: bool,
    pub pin_required: bool,
}

impl From<&SharedFolderConfig> for PublishedShareInfo {
    fn from(cfg: &SharedFolderConfig) -> Self {
        Self {
            share_id: cfg.share_id.clone(),
            name: cfg.name.clone(),
            writable: cfg.writable,
            pin_required: cfg.pin.as_deref().is_some_and(|p| !p.is_empty()),
        }
    }
}

/// Discovered or manually connected remote `rust-explorer` peer on the local network.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DiscoveredPeer {
    pub peer_id: String,
    pub host_name: String,
    pub addr: String,
    pub shares: Vec<PublishedShareInfo>,
    pub manual: bool,
}

/// Directory entry metadata returned over the LAN protocol.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RemoteEntry {
    pub name: String,
    pub size: u64,
    pub modified_ft: u64,
    pub created_ft: u64,
    pub is_dir: bool,
    pub readonly: bool,
}

/// Errors produced by the LAN share client or server.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LanError {
    PinRequired,
    InvalidPin,
    ReadOnly,
    NotFound,
    InvalidPath,
    Io(String),
    Protocol(String),
}

impl fmt::Display for LanError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::PinRequired => write!(f, "A PIN is required to access this shared folder."),
            Self::InvalidPin => write!(f, "The entered PIN is incorrect."),
            Self::ReadOnly => write!(f, "This shared folder is read-only."),
            Self::NotFound => write!(f, "The requested shared folder or item was not found."),
            Self::InvalidPath => write!(f, "The requested relative path is invalid."),
            Self::Io(msg) => write!(f, "Network/file I/O error: {msg}"),
            Self::Protocol(msg) => write!(f, "LAN protocol error: {msg}"),
        }
    }
}

impl std::error::Error for LanError {}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
enum LanErrorCode {
    PinRequired,
    InvalidPin,
    ReadOnly,
    NotFound,
    InvalidPath,
    Io,
    Protocol,
}

impl LanError {
    fn code(&self) -> LanErrorCode {
        match self {
            Self::PinRequired => LanErrorCode::PinRequired,
            Self::InvalidPin => LanErrorCode::InvalidPin,
            Self::ReadOnly => LanErrorCode::ReadOnly,
            Self::NotFound => LanErrorCode::NotFound,
            Self::InvalidPath => LanErrorCode::InvalidPath,
            Self::Io(_) => LanErrorCode::Io,
            Self::Protocol(_) => LanErrorCode::Protocol,
        }
    }

    fn from_code(code: LanErrorCode, message: String) -> Self {
        match code {
            LanErrorCode::PinRequired => Self::PinRequired,
            LanErrorCode::InvalidPin => Self::InvalidPin,
            LanErrorCode::ReadOnly => Self::ReadOnly,
            LanErrorCode::NotFound => Self::NotFound,
            LanErrorCode::InvalidPath => Self::InvalidPath,
            LanErrorCode::Io => Self::Io(message),
            LanErrorCode::Protocol => Self::Protocol(message),
        }
    }
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(tag = "op")]
enum LanRequest {
    Hello,
    ListDir {
        share_id: String,
        rel_path: String,
        pin: Option<String>,
    },
    DownloadFile {
        share_id: String,
        rel_path: String,
        pin: Option<String>,
    },
    UploadFile {
        share_id: String,
        rel_path: String,
        size: u64,
        pin: Option<String>,
    },
    CreateDir {
        share_id: String,
        rel_path: String,
        pin: Option<String>,
    },
    Rename {
        share_id: String,
        rel_path: String,
        new_name: String,
        pin: Option<String>,
    },
    Delete {
        share_id: String,
        rel_path: String,
        pin: Option<String>,
    },
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(tag = "status")]
enum LanResponse {
    Hello {
        peer_id: String,
        host_name: String,
        shares: Vec<PublishedShareInfo>,
    },
    DirList {
        entries: Vec<RemoteEntry>,
        writable: bool,
    },
    FileStream {
        size: u64,
    },
    Ready,
    Ok,
    Error {
        code: LanErrorCode,
        message: String,
    },
}

#[derive(Debug, Serialize, Deserialize)]
struct DiscoveryBeacon {
    magic: String,
    peer_id: String,
    host_name: String,
    tcp_port: u16,
    shares: Vec<PublishedShareInfo>,
}

struct PeerRecord {
    peer: DiscoveredPeer,
    last_seen: Instant,
}

struct ActiveConnGuard(Arc<AtomicUsize>);

impl Drop for ActiveConnGuard {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::AcqRel);
    }
}

/// Generates a random 16-hex-char identifier using OS-seeded `RandomState` + timestamp + PID.
pub fn generate_random_hex_id() -> String {
    let rs = RandomState::new();
    let mut h = rs.build_hasher();
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    h.write_u128(nanos);
    h.write_u32(std::process::id());
    let hi = h.finish();

    let rs2 = RandomState::new();
    let mut h2 = rs2.build_hasher();
    h2.write_u64(hi.rotate_left(17));
    let lo = h2.finish();

    format!("{hi:08x}{lo:08x}")
}

/// Generates a random 6-digit numeric PIN (`"000000"`..=`"999999"`).
pub fn generate_six_digit_pin() -> String {
    let rs = RandomState::new();
    let mut h = rs.build_hasher();
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    h.write_u128(nanos);
    h.write_u32(std::process::id());
    let val = (h.finish() % 1_000_000) as u32;
    format!("{val:06}")
}

/// Constant-time byte-slice comparison for PIN verification.
pub fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    let mut diff = a.len() ^ b.len();
    let max_len = a.len().max(b.len());
    for i in 0..max_len {
        let ba = a.get(i).copied().unwrap_or(0);
        let bb = b.get(i).copied().unwrap_or(0);
        diff |= usize::from(ba ^ bb);
    }
    diff == 0
}

/// Joins a relative path string with a single child entry name cleanly using `/` separators.
pub fn join_rel_path(base: &str, child: &str) -> String {
    let trimmed_base = base.trim_matches(['/', '\\']);
    let trimmed_child = child.trim_matches(['/', '\\']);
    if trimmed_base.is_empty() {
        trimmed_child.to_string()
    } else if trimmed_child.is_empty() {
        trimmed_base.to_string()
    } else {
        format!("{trimmed_base}/{trimmed_child}")
    }
}

/// Returns the parent relative path of `rel_path`, or `None` when already at the share root.
pub fn pop_rel_path(rel_path: &str) -> Option<String> {
    let trimmed = rel_path.trim_matches(['/', '\\']);
    if trimmed.is_empty() {
        return None;
    }
    match trimmed.rfind(['/', '\\']) {
        Some(idx) => Some(trimmed[..idx].to_string()),
        None => Some(String::new()),
    }
}

/// Safely resolves `rel_path` strictly inside `root`, rejecting traversal, prefixes, NULs, and
/// symlink/junction escapes outside the canonicalized `root`.
pub fn resolve_jailed_path(root: &Path, rel_path: &str, must_exist: bool) -> Result<PathBuf, LanError> {
    if rel_path.contains('\0') {
        return Err(LanError::InvalidPath);
    }
    let trimmed = rel_path.trim_matches(['/', '\\']);
    if rel_path.starts_with('/') || rel_path.starts_with('\\') {
        return Err(LanError::InvalidPath);
    }

    let canon_root = fs::canonicalize(root).map_err(|_| LanError::NotFound)?;

    if trimmed.is_empty() {
        if must_exist {
            return Ok(canon_root);
        }
        return Err(LanError::InvalidPath);
    }

    let mut clean_parts: Vec<String> = Vec::new();
    for raw_seg in trimmed.split(['/', '\\']) {
        if raw_seg.is_empty() || raw_seg == "." || raw_seg == ".." {
            return Err(LanError::InvalidPath);
        }
        if validate_filename(raw_seg).is_err() {
            return Err(LanError::InvalidPath);
        }
        let seg_path = Path::new(raw_seg);
        let mut comps = seg_path.components();
        match (comps.next(), comps.next()) {
            (Some(Component::Normal(_)), None) => clean_parts.push(raw_seg.to_string()),
            _ => return Err(LanError::InvalidPath),
        }
    }

    let mut candidate = canon_root.clone();
    for seg in &clean_parts {
        candidate.push(seg);
    }

    if must_exist {
        let meta = fs::symlink_metadata(&candidate).map_err(|e| {
            if e.kind() == io::ErrorKind::NotFound {
                LanError::NotFound
            } else {
                LanError::Io(e.to_string())
            }
        })?;
        if meta.file_type().is_symlink() {
            return Err(LanError::InvalidPath);
        }
        let canon = fs::canonicalize(&candidate).map_err(|e| {
            if e.kind() == io::ErrorKind::NotFound {
                LanError::NotFound
            } else {
                LanError::Io(e.to_string())
            }
        })?;
        if !canon.starts_with(&canon_root) {
            return Err(LanError::InvalidPath);
        }
        Ok(canon)
    } else {
        let parent = candidate.parent().ok_or(LanError::InvalidPath)?;
        let file_name = candidate.file_name().ok_or(LanError::InvalidPath)?;
        let canon_parent = fs::canonicalize(parent).map_err(|e| {
            if e.kind() == io::ErrorKind::NotFound {
                LanError::NotFound
            } else {
                LanError::Io(e.to_string())
            }
        })?;
        if !canon_parent.starts_with(&canon_root) {
            return Err(LanError::InvalidPath);
        }
        if let Ok(meta) = fs::symlink_metadata(&candidate) {
            if meta.file_type().is_symlink() {
                return Err(LanError::InvalidPath);
            }
        }
        Ok(canon_parent.join(file_name))
    }
}

/// Probes the local IPv4 address used for LAN communication without sending packets.
pub fn detect_local_ipv4() -> Ipv4Addr {
    if let Ok(sock) = UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 0)) {
        if sock.connect((Ipv4Addr::new(192, 0, 2, 1), 80)).is_ok() {
            if let Ok(SocketAddr::V4(v4)) = sock.local_addr() {
                let ip = *v4.ip();
                if !ip.is_unspecified() && !ip.is_loopback() {
                    return ip;
                }
            }
        }
    }
    Ipv4Addr::LOCALHOST
}

fn local_host_name() -> String {
    std::env::var("COMPUTERNAME")
        .or_else(|_| std::env::var("HOSTNAME"))
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "Windows PC".to_string())
}

fn normalize_manual_addr(input: &str) -> Result<String, LanError> {
    let trimmed = input
        .trim()
        .trim_start_matches("lan://")
        .trim_end_matches('/');
    let host_port = trimmed.split('/').next().unwrap_or("").trim();
    if host_port.is_empty() {
        return Err(LanError::Protocol("Address cannot be empty.".to_string()));
    }
    if host_port.contains(':') {
        Ok(host_port.to_string())
    } else {
        Ok(format!("{host_port}:{LAN_DEFAULT_TCP_PORT}"))
    }
}

fn write_json_frame<T: Serialize>(stream: &mut TcpStream, msg: &T) -> Result<(), LanError> {
    let json = serde_json::to_vec(msg).map_err(|e| LanError::Protocol(e.to_string()))?;
    if json.len() > MAX_HEADER_BYTES {
        return Err(LanError::Protocol("Header exceeds maximum frame size.".to_string()));
    }
    let len_bytes = (json.len() as u32).to_be_bytes();
    stream
        .write_all(&len_bytes)
        .and_then(|_| stream.write_all(&json))
        .and_then(|_| stream.flush())
        .map_err(|e| LanError::Io(e.to_string()))
}

fn read_json_frame<T: for<'de> Deserialize<'de>>(stream: &mut TcpStream) -> Result<T, LanError> {
    let mut len_buf = [0u8; 4];
    stream
        .read_exact(&mut len_buf)
        .map_err(|e| LanError::Io(e.to_string()))?;
    let len = u32::from_be_bytes(len_buf) as usize;
    if len == 0 || len > MAX_HEADER_BYTES {
        return Err(LanError::Protocol(format!("Invalid frame length: {len}")));
    }
    let mut buf = vec![0u8; len];
    stream
        .read_exact(&mut buf)
        .map_err(|e| LanError::Io(e.to_string()))?;
    serde_json::from_slice(&buf).map_err(|e| LanError::Protocol(e.to_string()))
}

fn metadata_times_and_attrs(meta: &fs::Metadata) -> (u64, u64, bool) {
    #[cfg(windows)]
    {
        let mod_ft = meta.last_write_time();
        let crt_ft = meta.creation_time();
        let ro = (meta.file_attributes() & 0x0000_0001) != 0;
        (mod_ft, crt_ft, ro)
    }
    #[cfg(not(windows))]
    {
        let _ = meta;
        (0, 0, meta.permissions().readonly())
    }
}

fn verify_share_access(
    shares: &[SharedFolderConfig],
    share_id: &str,
    pin: Option<&str>,
    require_write: bool,
) -> Result<SharedFolderConfig, LanError> {
    let share = shares
        .iter()
        .find(|s| s.share_id == share_id)
        .cloned()
        .ok_or(LanError::NotFound)?;
    if let Some(ref expected) = share.pin {
        if !expected.is_empty() {
            let provided = pin.ok_or(LanError::PinRequired)?;
            if !constant_time_eq(expected.as_bytes(), provided.as_bytes()) {
                return Err(LanError::InvalidPin);
            }
        }
    }
    if require_write && !share.writable {
        return Err(LanError::ReadOnly);
    }
    Ok(share)
}

fn send_error(stream: &mut TcpStream, err: LanError) {
    let resp = LanResponse::Error {
        code: err.code(),
        message: err.to_string(),
    };
    let _ = write_json_frame(stream, &resp);
}

fn handle_client_connection(
    mut stream: TcpStream,
    peer_id: &str,
    host_name: &str,
    shares_lock: &Mutex<Vec<SharedFolderConfig>>,
    _guard: ActiveConnGuard,
) {
    let _ = stream.set_read_timeout(Some(METADATA_TIMEOUT));
    let _ = stream.set_write_timeout(Some(METADATA_TIMEOUT));

    let req: LanRequest = match read_json_frame(&mut stream) {
        Ok(r) => r,
        Err(e) => {
            send_error(&mut stream, e);
            return;
        }
    };

    let shares = match shares_lock.lock() {
        Ok(s) => s.clone(),
        Err(_) => {
            send_error(&mut stream, LanError::Io("Share state lock poisoned".to_string()));
            return;
        }
    };

    match req {
        LanRequest::Hello => {
            let published: Vec<PublishedShareInfo> =
                shares.iter().map(PublishedShareInfo::from).collect();
            let _ = write_json_frame(
                &mut stream,
                &LanResponse::Hello {
                    peer_id: peer_id.to_string(),
                    host_name: host_name.to_string(),
                    shares: published,
                },
            );
        }
        LanRequest::ListDir {
            share_id,
            rel_path,
            pin,
        } => {
            let share = match verify_share_access(&shares, &share_id, pin.as_deref(), false) {
                Ok(s) => s,
                Err(e) => {
                    send_error(&mut stream, e);
                    return;
                }
            };
            let dir_path = match resolve_jailed_path(&share.path, &rel_path, true) {
                Ok(p) => p,
                Err(e) => {
                    send_error(&mut stream, e);
                    return;
                }
            };
            let read_dir = match fs::read_dir(&dir_path) {
                Ok(rd) => rd,
                Err(e) => {
                    send_error(&mut stream, LanError::Io(e.to_string()));
                    return;
                }
            };
            let mut entries = Vec::new();
            for item in read_dir.flatten() {
                let name = item.file_name().to_string_lossy().into_owned();
                if let Ok(meta) = fs::symlink_metadata(item.path()) {
                    if meta.file_type().is_symlink() {
                        continue;
                    }
                    let is_dir = meta.is_dir();
                    let size = if is_dir { 0 } else { meta.len() };
                    let (modified_ft, created_ft, readonly) = metadata_times_and_attrs(&meta);
                    entries.push(RemoteEntry {
                        name,
                        size,
                        modified_ft,
                        created_ft,
                        is_dir,
                        readonly,
                    });
                }
            }
            let _ = write_json_frame(
                &mut stream,
                &LanResponse::DirList {
                    entries,
                    writable: share.writable,
                },
            );
        }
        LanRequest::DownloadFile {
            share_id,
            rel_path,
            pin,
        } => {
            let share = match verify_share_access(&shares, &share_id, pin.as_deref(), false) {
                Ok(s) => s,
                Err(e) => {
                    send_error(&mut stream, e);
                    return;
                }
            };
            let file_path = match resolve_jailed_path(&share.path, &rel_path, true) {
                Ok(p) => p,
                Err(e) => {
                    send_error(&mut stream, e);
                    return;
                }
            };
            let meta = match fs::metadata(&file_path) {
                Ok(m) if m.is_file() => m,
                Ok(_) => {
                    send_error(&mut stream, LanError::InvalidPath);
                    return;
                }
                Err(e) => {
                    send_error(&mut stream, LanError::Io(e.to_string()));
                    return;
                }
            };
            let mut file = match File::open(&file_path) {
                Ok(f) => f,
                Err(e) => {
                    send_error(&mut stream, LanError::Io(e.to_string()));
                    return;
                }
            };
            let size = meta.len();
            if write_json_frame(&mut stream, &LanResponse::FileStream { size }).is_err() {
                return;
            }
            let _ = stream.set_write_timeout(Some(STREAM_TIMEOUT));
            let mut remaining = size;
            let mut buf = vec![0u8; IO_CHUNK_BYTES];
            while remaining > 0 {
                let to_read = (remaining as usize).min(buf.len());
                let n = match file.read(&mut buf[..to_read]) {
                    Ok(0) => break,
                    Ok(n) => n,
                    Err(_) => return,
                };
                if stream.write_all(&buf[..n]).is_err() {
                    return;
                }
                remaining -= n as u64;
            }
            let _ = stream.flush();
        }
        LanRequest::UploadFile {
            share_id,
            rel_path,
            size,
            pin,
        } => {
            let share = match verify_share_access(&shares, &share_id, pin.as_deref(), true) {
                Ok(s) => s,
                Err(e) => {
                    send_error(&mut stream, e);
                    return;
                }
            };
            let dest_path = match resolve_jailed_path(&share.path, &rel_path, false) {
                Ok(p) => p,
                Err(e) => {
                    send_error(&mut stream, e);
                    return;
                }
            };
            let part_name = format!(
                ".{}.{}.part",
                dest_path
                    .file_name()
                    .and_then(|n| n.to_str())
                    .unwrap_or("upload"),
                generate_random_hex_id()
            );
            let part_path = dest_path.with_file_name(part_name);
            let mut out_file = match OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&part_path)
            {
                Ok(f) => f,
                Err(e) => {
                    send_error(&mut stream, LanError::Io(e.to_string()));
                    return;
                }
            };

            if write_json_frame(&mut stream, &LanResponse::Ready).is_err() {
                let _ = fs::remove_file(&part_path);
                return;
            }
            let _ = stream.set_read_timeout(Some(STREAM_TIMEOUT));

            let mut remaining = size;
            let mut buf = vec![0u8; IO_CHUNK_BYTES];
            let mut write_err = None;
            while remaining > 0 {
                let to_read = (remaining as usize).min(buf.len());
                match stream.read_exact(&mut buf[..to_read]) {
                    Ok(()) => {
                        if let Err(e) = out_file.write_all(&buf[..to_read]) {
                            write_err = Some(e.to_string());
                            break;
                        }
                        remaining -= to_read as u64;
                    }
                    Err(e) => {
                        write_err = Some(e.to_string());
                        break;
                    }
                }
            }

            if let Some(msg) = write_err {
                drop(out_file);
                let _ = fs::remove_file(&part_path);
                send_error(&mut stream, LanError::Io(msg));
                return;
            }

            if let Err(e) = out_file.flush() {
                drop(out_file);
                let _ = fs::remove_file(&part_path);
                send_error(&mut stream, LanError::Io(e.to_string()));
                return;
            }
            drop(out_file);

            if let Err(e) = fs::rename(&part_path, &dest_path) {
                let _ = fs::remove_file(&part_path);
                send_error(&mut stream, LanError::Io(e.to_string()));
                return;
            }
            let _ = write_json_frame(&mut stream, &LanResponse::Ok);
        }
        LanRequest::CreateDir {
            share_id,
            rel_path,
            pin,
        } => {
            let share = match verify_share_access(&shares, &share_id, pin.as_deref(), true) {
                Ok(s) => s,
                Err(e) => {
                    send_error(&mut stream, e);
                    return;
                }
            };
            let target = match resolve_jailed_path(&share.path, &rel_path, false) {
                Ok(p) => p,
                Err(e) => {
                    send_error(&mut stream, e);
                    return;
                }
            };
            match fs::create_dir(&target) {
                Ok(()) => {
                    let _ = write_json_frame(&mut stream, &LanResponse::Ok);
                }
                Err(e) => send_error(&mut stream, LanError::Io(e.to_string())),
            }
        }
        LanRequest::Rename {
            share_id,
            rel_path,
            new_name,
            pin,
        } => {
            if validate_filename(&new_name).is_err() {
                send_error(&mut stream, LanError::InvalidPath);
                return;
            }
            let share = match verify_share_access(&shares, &share_id, pin.as_deref(), true) {
                Ok(s) => s,
                Err(e) => {
                    send_error(&mut stream, e);
                    return;
                }
            };
            let src = match resolve_jailed_path(&share.path, &rel_path, true) {
                Ok(p) => p,
                Err(e) => {
                    send_error(&mut stream, e);
                    return;
                }
            };
            let parent_rel = pop_rel_path(&rel_path).unwrap_or_default();
            let dst_rel = join_rel_path(&parent_rel, &new_name);
            let dst = match resolve_jailed_path(&share.path, &dst_rel, false) {
                Ok(p) => p,
                Err(e) => {
                    send_error(&mut stream, e);
                    return;
                }
            };
            match fs::rename(&src, &dst) {
                Ok(()) => {
                    let _ = write_json_frame(&mut stream, &LanResponse::Ok);
                }
                Err(e) => send_error(&mut stream, LanError::Io(e.to_string())),
            }
        }
        LanRequest::Delete {
            share_id,
            rel_path,
            pin,
        } => {
            let share = match verify_share_access(&shares, &share_id, pin.as_deref(), true) {
                Ok(s) => s,
                Err(e) => {
                    send_error(&mut stream, e);
                    return;
                }
            };
            if rel_path.trim_matches(['/', '\\']).is_empty() {
                send_error(&mut stream, LanError::InvalidPath);
                return;
            }
            let target = match resolve_jailed_path(&share.path, &rel_path, true) {
                Ok(p) => p,
                Err(e) => {
                    send_error(&mut stream, e);
                    return;
                }
            };
            let res = if target.is_dir() {
                fs::remove_dir_all(&target)
            } else {
                fs::remove_file(&target)
            };
            match res {
                Ok(()) => {
                    let _ = write_json_frame(&mut stream, &LanResponse::Ok);
                }
                Err(e) => send_error(&mut stream, LanError::Io(e.to_string())),
            }
        }
    }
}

/// Manages local shared folders, the LAN TCP file-share server, UDP LAN discovery beacons, and
/// discovered/manual peer tracking.
pub struct LanShareService {
    peer_id: String,
    host_name: String,
    local_ip: Ipv4Addr,
    tcp_port: u16,
    local_shares: Arc<Mutex<Vec<SharedFolderConfig>>>,
    peers: Arc<Mutex<HashMap<String, PeerRecord>>>,
    on_peers_changed: Arc<dyn Fn() + Send + Sync>,
    stop: Arc<AtomicBool>,
    beacon_dirty: Arc<AtomicBool>,
    threads: Mutex<Vec<JoinHandle<()>>>,
}

impl LanShareService {
    /// Starts the LAN server (preferring TCP `45778`, falling back to ephemeral) and UDP
    /// discovery (`239.255.77.88:45777`).
    pub fn start(
        initial_shares: Vec<SharedFolderConfig>,
        on_peers_changed: Arc<dyn Fn() + Send + Sync>,
    ) -> Result<Self, String> {
        Self::start_inner(false, LAN_DEFAULT_TCP_PORT, true, initial_shares, on_peers_changed)
    }

    /// Starts an isolated loopback-friendly instance for unit/integration tests.
    pub fn start_for_test(
        tcp_port: u16,
        enable_discovery: bool,
        initial_shares: Vec<SharedFolderConfig>,
        on_peers_changed: Arc<dyn Fn() + Send + Sync>,
    ) -> Result<Self, String> {
        Self::start_inner(true, tcp_port, enable_discovery, initial_shares, on_peers_changed)
    }

    fn start_inner(
        loopback_only: bool,
        preferred_port: u16,
        enable_discovery: bool,
        initial_shares: Vec<SharedFolderConfig>,
        on_peers_changed: Arc<dyn Fn() + Send + Sync>,
    ) -> Result<Self, String> {
        let bind_ip = if loopback_only {
            Ipv4Addr::LOCALHOST
        } else {
            Ipv4Addr::UNSPECIFIED
        };
        let listener = TcpListener::bind((bind_ip, preferred_port))
            .or_else(|_| TcpListener::bind((bind_ip, 0)))
            .map_err(|e| format!("Failed to bind LAN share TCP listener: {e}"))?;
        let _ = listener.set_nonblocking(true);
        let tcp_port = listener
            .local_addr()
            .map_err(|e| format!("local_addr failed: {e}"))?
            .port();

        let local_ip = if loopback_only {
            Ipv4Addr::LOCALHOST
        } else {
            detect_local_ipv4()
        };
        let peer_id = generate_random_hex_id();
        let host_name = local_host_name();
        let local_shares = Arc::new(Mutex::new(initial_shares));
        let peers = Arc::new(Mutex::new(HashMap::new()));
        let stop = Arc::new(AtomicBool::new(false));
        let beacon_dirty = Arc::new(AtomicBool::new(true));
        let active_conns = Arc::new(AtomicUsize::new(0));

        let mut threads = Vec::new();

        // TCP Accept thread
        {
            let stop_tcp = Arc::clone(&stop);
            let shares_tcp = Arc::clone(&local_shares);
            let peer_id_tcp = peer_id.clone();
            let host_tcp = host_name.clone();
            let active_tcp = Arc::clone(&active_conns);
            if let Ok(h) = thread::Builder::new()
                .name("lan-tcp-accept".to_string())
                .spawn(move || {
                    while !stop_tcp.load(Ordering::Acquire) {
                        match listener.accept() {
                            Ok((stream, _addr)) => {
                                let prev = active_tcp.fetch_add(1, Ordering::AcqRel);
                                if prev >= MAX_CONCURRENT_CONNS {
                                    active_tcp.fetch_sub(1, Ordering::AcqRel);
                                    drop(stream);
                                    continue;
                                }
                                let _ = stream.set_nonblocking(false);
                                let guard = ActiveConnGuard(Arc::clone(&active_tcp));
                                let shares_conn = Arc::clone(&shares_tcp);
                                let pid = peer_id_tcp.clone();
                                let hname = host_tcp.clone();
                                let _ = thread::Builder::new()
                                    .name("lan-tcp-worker".to_string())
                                    .spawn(move || {
                                        handle_client_connection(
                                            stream,
                                            &pid,
                                            &hname,
                                            &shares_conn,
                                            guard,
                                        );
                                    });
                            }
                            Err(ref e) if e.kind() == io::ErrorKind::WouldBlock => {
                                thread::sleep(Duration::from_millis(50));
                            }
                            Err(_) => {
                                thread::sleep(Duration::from_millis(100));
                            }
                        }
                    }
                })
            {
                threads.push(h);
            }
        }

        // UDP Discovery thread
        if enable_discovery {
            let stop_udp = Arc::clone(&stop);
            let dirty_udp = Arc::clone(&beacon_dirty);
            let shares_udp = Arc::clone(&local_shares);
            let peers_udp = Arc::clone(&peers);
            let cb_udp = Arc::clone(&on_peers_changed);
            let pid_udp = peer_id.clone();
            let host_udp = host_name.clone();
            if let Ok(h) = thread::Builder::new()
                .name("lan-udp-discovery".to_string())
                .spawn(move || {
                    run_discovery_loop(
                        stop_udp,
                        dirty_udp,
                        shares_udp,
                        peers_udp,
                        cb_udp,
                        pid_udp,
                        host_udp,
                        tcp_port,
                    );
                })
            {
                threads.push(h);
            }
        }

        Ok(Self {
            peer_id,
            host_name,
            local_ip,
            tcp_port,
            local_shares,
            peers,
            on_peers_changed,
            stop,
            beacon_dirty,
            threads: Mutex::new(threads),
        })
    }

    pub fn peer_id(&self) -> &str {
        &self.peer_id
    }

    pub fn host_name(&self) -> &str {
        &self.host_name
    }

    pub fn tcp_port(&self) -> u16 {
        self.tcp_port
    }

    pub fn local_addr_display(&self) -> String {
        format!("{}:{}", self.local_ip, self.tcp_port)
    }

    pub fn share_lan_uri(&self, share_id: &str) -> String {
        format!("lan://{}/{share_id}", self.local_addr_display())
    }

    pub fn local_shares(&self) -> Vec<SharedFolderConfig> {
        self.local_shares
            .lock()
            .map(|g| g.clone())
            .unwrap_or_default()
    }

    pub fn set_local_shares(&self, shares: Vec<SharedFolderConfig>) {
        if let Ok(mut g) = self.local_shares.lock() {
            *g = shares;
        }
        self.beacon_dirty.store(true, Ordering::Release);
    }

    pub fn find_share_by_path(&self, path: &Path) -> Option<SharedFolderConfig> {
        let key = path.to_string_lossy().to_ascii_lowercase();
        self.local_shares.lock().ok().and_then(|g| {
            g.iter()
                .find(|s| s.path.to_string_lossy().to_ascii_lowercase() == key)
                .cloned()
        })
    }

    pub fn upsert_share(
        &self,
        path: PathBuf,
        writable: bool,
        pin: Option<String>,
    ) -> SharedFolderConfig {
        let key = path.to_string_lossy().to_ascii_lowercase();
        let folder_name = path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| path.to_string_lossy().into_owned());

        let mut updated = None;
        if let Ok(mut g) = self.local_shares.lock() {
            if let Some(existing) = g
                .iter_mut()
                .find(|s| s.path.to_string_lossy().to_ascii_lowercase() == key)
            {
                existing.writable = writable;
                existing.pin = pin.clone();
                updated = Some(existing.clone());
            } else {
                let cfg = SharedFolderConfig {
                    share_id: generate_random_hex_id(),
                    path,
                    name: folder_name,
                    writable,
                    pin,
                };
                g.push(cfg.clone());
                updated = Some(cfg);
            }
        }
        self.beacon_dirty.store(true, Ordering::Release);
        updated.unwrap()
    }

    pub fn remove_share_by_path(&self, path: &Path) -> bool {
        let key = path.to_string_lossy().to_ascii_lowercase();
        let mut removed = false;
        if let Ok(mut g) = self.local_shares.lock() {
            let before = g.len();
            g.retain(|s| s.path.to_string_lossy().to_ascii_lowercase() != key);
            removed = g.len() != before;
        }
        if removed {
            self.beacon_dirty.store(true, Ordering::Release);
        }
        removed
    }

    pub fn peers(&self) -> Vec<DiscoveredPeer> {
        let mut list: Vec<DiscoveredPeer> = self
            .peers
            .lock()
            .map(|g| g.values().map(|r| r.peer.clone()).collect())
            .unwrap_or_default();
        list.sort_by(|a, b| {
            a.host_name
                .to_ascii_lowercase()
                .cmp(&b.host_name.to_ascii_lowercase())
                .then_with(|| a.addr.cmp(&b.addr))
        });
        list
    }

    /// Probes a peer at `addr_input` (`IP` or `IP:port` or `lan://IP:port/...`) via TCP `Hello`
    /// and stores it in the active peer list as a manually connected peer.
    pub fn connect_manual_peer(&self, addr_input: &str) -> Result<DiscoveredPeer, LanError> {
        let addr = normalize_manual_addr(addr_input)?;
        let mut peer = lan_hello(&addr)?;
        peer.manual = true;
        if let Ok(mut g) = self.peers.lock() {
            g.insert(
                peer.peer_id.clone(),
                PeerRecord {
                    peer: peer.clone(),
                    last_seen: Instant::now(),
                },
            );
        }
        (self.on_peers_changed)();
        Ok(peer)
    }

    pub fn shutdown(&self) {
        self.stop.store(true, Ordering::Release);
        if let Ok(mut g) = self.threads.lock() {
            for h in g.drain(..) {
                let _ = h.join();
            }
        }
    }
}

impl Drop for LanShareService {
    fn drop(&mut self) {
        self.shutdown();
    }
}

#[allow(clippy::too_many_arguments)]
fn run_discovery_loop(
    stop: Arc<AtomicBool>,
    beacon_dirty: Arc<AtomicBool>,
    local_shares: Arc<Mutex<Vec<SharedFolderConfig>>>,
    peers: Arc<Mutex<HashMap<String, PeerRecord>>>,
    on_peers_changed: Arc<dyn Fn() + Send + Sync>,
    peer_id: String,
    host_name: String,
    tcp_port: u16,
) {
    let sock = match UdpSocket::bind((Ipv4Addr::UNSPECIFIED, LAN_DISCOVERY_PORT)) {
        Ok(s) => {
            let _ = s.join_multicast_v4(&LAN_MULTICAST_ADDR, &Ipv4Addr::UNSPECIFIED);
            s
        }
        Err(_) => match UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 0)) {
            Ok(s) => s,
            Err(_) => return,
        },
    };
    let _ = sock.set_broadcast(true);
    let _ = sock.set_multicast_loop_v4(true);
    let _ = sock.set_read_timeout(Some(Duration::from_millis(250)));

    let mut recv_buf = [0u8; 32 * 1024];
    let mut last_beacon = Instant::now() - BEACON_INTERVAL;

    while !stop.load(Ordering::Acquire) {
        if beacon_dirty.swap(false, Ordering::AcqRel) || last_beacon.elapsed() >= BEACON_INTERVAL {
            let published: Vec<PublishedShareInfo> = local_shares
                .lock()
                .map(|g| g.iter().map(PublishedShareInfo::from).collect())
                .unwrap_or_default();
            let beacon = DiscoveryBeacon {
                magic: LAN_MAGIC.to_string(),
                peer_id: peer_id.clone(),
                host_name: host_name.clone(),
                tcp_port,
                shares: published,
            };
            if let Ok(bytes) = serde_json::to_vec(&beacon) {
                let _ = sock.send_to(&bytes, (LAN_MULTICAST_ADDR, LAN_DISCOVERY_PORT));
                let _ = sock.send_to(&bytes, (Ipv4Addr::BROADCAST, LAN_DISCOVERY_PORT));
            }
            last_beacon = Instant::now();
        }

        if let Ok((n, src)) = sock.recv_from(&mut recv_buf) {
            if let Ok(beacon) = serde_json::from_slice::<DiscoveryBeacon>(&recv_buf[..n]) {
                if beacon.magic == LAN_MAGIC && beacon.peer_id != peer_id {
                    let addr = format!("{}:{}", src.ip(), beacon.tcp_port);
                    let incoming = DiscoveredPeer {
                        peer_id: beacon.peer_id.clone(),
                        host_name: beacon.host_name,
                        addr,
                        shares: beacon.shares,
                        manual: false,
                    };
                    let changed = if let Ok(mut g) = peers.lock() {
                        let was_same = g
                            .get(&beacon.peer_id)
                            .is_some_and(|rec| rec.peer == incoming);
                        let preserved_manual = g
                            .get(&beacon.peer_id)
                            .is_some_and(|rec| rec.peer.manual);
                        let mut stored = incoming;
                        stored.manual = preserved_manual;
                        g.insert(
                            beacon.peer_id,
                            PeerRecord {
                                peer: stored,
                                last_seen: Instant::now(),
                            },
                        );
                        !was_same
                    } else {
                        false
                    };
                    if changed {
                        on_peers_changed();
                    }
                }
            }
        }

        // Expire stale auto-discovered peers.
        let expired_any = if let Ok(mut g) = peers.lock() {
            let before = g.len();
            g.retain(|_, rec| rec.peer.manual || rec.last_seen.elapsed() <= PEER_TTL);
            g.len() != before
        } else {
            false
        };
        if expired_any {
            on_peers_changed();
        }
    }
}

fn connect_client_stream(addr: &str, timeout: Duration) -> Result<TcpStream, LanError> {
    let sock_addr: SocketAddr = addr
        .parse()
        .or_else(|_| {
            std::net::ToSocketAddrs::to_socket_addrs(&addr)
                .ok()
                .and_then(|mut it| it.next())
                .ok_or_else(|| LanError::Io(format!("Invalid peer address: {addr}")))
        })?;
    let stream =
        TcpStream::connect_timeout(&sock_addr, timeout).map_err(|e| LanError::Io(e.to_string()))?;
    let _ = stream.set_read_timeout(Some(timeout));
    let _ = stream.set_write_timeout(Some(timeout));
    Ok(stream)
}

/// Queries a remote `rust-explorer` peer for its identity and shared folders.
pub fn lan_hello(addr: &str) -> Result<DiscoveredPeer, LanError> {
    let mut stream = connect_client_stream(addr, Duration::from_secs(5))?;
    write_json_frame(&mut stream, &LanRequest::Hello)?;
    match read_json_frame::<LanResponse>(&mut stream)? {
        LanResponse::Hello {
            peer_id,
            host_name,
            shares,
        } => Ok(DiscoveredPeer {
            peer_id,
            host_name,
            addr: addr.to_string(),
            shares,
            manual: false,
        }),
        LanResponse::Error { code, message } => Err(LanError::from_code(code, message)),
        _ => Err(LanError::Protocol("Unexpected response to Hello".to_string())),
    }
}

/// Lists a directory inside a remote shared folder, returning entries and share writability.
pub fn lan_list_dir(
    addr: &str,
    share_id: &str,
    rel_path: &str,
    pin: Option<&str>,
) -> Result<(Vec<RemoteEntry>, bool), LanError> {
    let mut stream = connect_client_stream(addr, METADATA_TIMEOUT)?;
    write_json_frame(
        &mut stream,
        &LanRequest::ListDir {
            share_id: share_id.to_string(),
            rel_path: rel_path.to_string(),
            pin: pin.map(str::to_string),
        },
    )?;
    match read_json_frame::<LanResponse>(&mut stream)? {
        LanResponse::DirList { entries, writable } => Ok((entries, writable)),
        LanResponse::Error { code, message } => Err(LanError::from_code(code, message)),
        _ => Err(LanError::Protocol("Unexpected response to ListDir".to_string())),
    }
}

/// Downloads a remote shared file cleanly via `.part` staging and returns downloaded byte count.
pub fn lan_download_file(
    addr: &str,
    share_id: &str,
    rel_path: &str,
    pin: Option<&str>,
    dest_path: &Path,
) -> Result<u64, LanError> {
    if let Some(parent) = dest_path.parent() {
        fs::create_dir_all(parent).map_err(|e| LanError::Io(e.to_string()))?;
    }
    let mut stream = connect_client_stream(addr, STREAM_TIMEOUT)?;
    write_json_frame(
        &mut stream,
        &LanRequest::DownloadFile {
            share_id: share_id.to_string(),
            rel_path: rel_path.to_string(),
            pin: pin.map(str::to_string),
        },
    )?;
    let size = match read_json_frame::<LanResponse>(&mut stream)? {
        LanResponse::FileStream { size } => size,
        LanResponse::Error { code, message } => return Err(LanError::from_code(code, message)),
        _ => return Err(LanError::Protocol("Unexpected response to DownloadFile".to_string())),
    };

    let part_name = format!(
        ".{}.{}.part",
        dest_path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("dl"),
        generate_random_hex_id()
    );
    let part_path = dest_path.with_file_name(part_name);
    let mut out = File::create(&part_path).map_err(|e| LanError::Io(e.to_string()))?;

    let mut remaining = size;
    let mut buf = vec![0u8; IO_CHUNK_BYTES];
    while remaining > 0 {
        let to_read = (remaining as usize).min(buf.len());
        if let Err(e) = stream.read_exact(&mut buf[..to_read]) {
            drop(out);
            let _ = fs::remove_file(&part_path);
            return Err(LanError::Io(e.to_string()));
        }
        if let Err(e) = out.write_all(&buf[..to_read]) {
            drop(out);
            let _ = fs::remove_file(&part_path);
            return Err(LanError::Io(e.to_string()));
        }
        remaining -= to_read as u64;
    }

    if let Err(e) = out.flush() {
        drop(out);
        let _ = fs::remove_file(&part_path);
        return Err(LanError::Io(e.to_string()));
    }
    drop(out);

    fs::rename(&part_path, dest_path).map_err(|e| {
        let _ = fs::remove_file(&part_path);
        LanError::Io(e.to_string())
    })?;
    Ok(size)
}

/// Uploads a local file into a writable remote shared folder.
pub fn lan_upload_file(
    addr: &str,
    share_id: &str,
    rel_path: &str,
    pin: Option<&str>,
    src_path: &Path,
) -> Result<(), LanError> {
    let mut src_file = File::open(src_path).map_err(|e| LanError::Io(e.to_string()))?;
    let size = src_file
        .metadata()
        .map_err(|e| LanError::Io(e.to_string()))?
        .len();
    let mut stream = connect_client_stream(addr, STREAM_TIMEOUT)?;
    write_json_frame(
        &mut stream,
        &LanRequest::UploadFile {
            share_id: share_id.to_string(),
            rel_path: rel_path.to_string(),
            size,
            pin: pin.map(str::to_string),
        },
    )?;

    match read_json_frame::<LanResponse>(&mut stream)? {
        LanResponse::Ready => {}
        LanResponse::Error { code, message } => return Err(LanError::from_code(code, message)),
        _ => return Err(LanError::Protocol("Unexpected response before upload".to_string())),
    }

    let mut remaining = size;
    let mut buf = vec![0u8; IO_CHUNK_BYTES];
    while remaining > 0 {
        let to_read = (remaining as usize).min(buf.len());
        let n = src_file
            .read(&mut buf[..to_read])
            .map_err(|e| LanError::Io(e.to_string()))?;
        if n == 0 {
            return Err(LanError::Io("Source file truncated during upload".to_string()));
        }
        stream
            .write_all(&buf[..n])
            .map_err(|e| LanError::Io(e.to_string()))?;
        remaining -= n as u64;
    }
    stream.flush().map_err(|e| LanError::Io(e.to_string()))?;

    match read_json_frame::<LanResponse>(&mut stream)? {
        LanResponse::Ok => Ok(()),
        LanResponse::Error { code, message } => Err(LanError::from_code(code, message)),
        _ => Err(LanError::Protocol("Unexpected response after upload".to_string())),
    }
}

/// Uploads either a single local file or a local directory tree recursively to a remote share.
pub fn lan_upload_path_recursive(
    addr: &str,
    share_id: &str,
    dest_rel_dir: &str,
    pin: Option<&str>,
    local_path: &Path,
) -> Result<(), LanError> {
    let name = local_path
        .file_name()
        .and_then(|n| n.to_str())
        .ok_or(LanError::InvalidPath)?;
    let target_rel = join_rel_path(dest_rel_dir, name);
    if local_path.is_dir() {
        match lan_create_dir(addr, share_id, &target_rel, pin) {
            Ok(()) => {}
            Err(LanError::Io(_)) => {
                // Allow continuing if directory already exists cleanly on destination.
            }
            Err(e) => return Err(e),
        }
        let entries = fs::read_dir(local_path).map_err(|e| LanError::Io(e.to_string()))?;
        for entry in entries.flatten() {
            lan_upload_path_recursive(addr, share_id, &target_rel, pin, &entry.path())?;
        }
        Ok(())
    } else {
        lan_upload_file(addr, share_id, &target_rel, pin, local_path)
    }
}

/// Creates a subdirectory in a writable remote share.
pub fn lan_create_dir(
    addr: &str,
    share_id: &str,
    rel_path: &str,
    pin: Option<&str>,
) -> Result<(), LanError> {
    let mut stream = connect_client_stream(addr, METADATA_TIMEOUT)?;
    write_json_frame(
        &mut stream,
        &LanRequest::CreateDir {
            share_id: share_id.to_string(),
            rel_path: rel_path.to_string(),
            pin: pin.map(str::to_string),
        },
    )?;
    match read_json_frame::<LanResponse>(&mut stream)? {
        LanResponse::Ok => Ok(()),
        LanResponse::Error { code, message } => Err(LanError::from_code(code, message)),
        _ => Err(LanError::Protocol("Unexpected response to CreateDir".to_string())),
    }
}

/// Renames an item in a writable remote share.
pub fn lan_rename(
    addr: &str,
    share_id: &str,
    rel_path: &str,
    new_name: &str,
    pin: Option<&str>,
) -> Result<(), LanError> {
    let mut stream = connect_client_stream(addr, METADATA_TIMEOUT)?;
    write_json_frame(
        &mut stream,
        &LanRequest::Rename {
            share_id: share_id.to_string(),
            rel_path: rel_path.to_string(),
            new_name: new_name.to_string(),
            pin: pin.map(str::to_string),
        },
    )?;
    match read_json_frame::<LanResponse>(&mut stream)? {
        LanResponse::Ok => Ok(()),
        LanResponse::Error { code, message } => Err(LanError::from_code(code, message)),
        _ => Err(LanError::Protocol("Unexpected response to Rename".to_string())),
    }
}

/// Deletes a file or directory tree in a writable remote share.
pub fn lan_delete(
    addr: &str,
    share_id: &str,
    rel_path: &str,
    pin: Option<&str>,
) -> Result<(), LanError> {
    let mut stream = connect_client_stream(addr, METADATA_TIMEOUT)?;
    write_json_frame(
        &mut stream,
        &LanRequest::Delete {
            share_id: share_id.to_string(),
            rel_path: rel_path.to_string(),
            pin: pin.map(str::to_string),
        },
    )?;
    match read_json_frame::<LanResponse>(&mut stream)? {
        LanResponse::Ok => Ok(()),
        LanResponse::Error { code, message } => Err(LanError::from_code(code, message)),
        _ => Err(LanError::Protocol("Unexpected response to Delete".to_string())),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_resolve_jailed_path_blocks_traversal_and_prefixes() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let root = tmp.path().join("share_root");
        let sub = root.join("docs");
        fs::create_dir_all(&sub).unwrap();
        let file = sub.join("note.txt");
        fs::write(&file, b"ok").unwrap();

        assert!(resolve_jailed_path(&root, "", true).is_ok());
        assert!(resolve_jailed_path(&root, "docs/note.txt", true).is_ok());
        assert_eq!(
            resolve_jailed_path(&root, "../secret.txt", false),
            Err(LanError::InvalidPath)
        );
        assert_eq!(
            resolve_jailed_path(&root, "/etc/passwd", false),
            Err(LanError::InvalidPath)
        );
        assert_eq!(
            resolve_jailed_path(&root, r"\Windows\System32", false),
            Err(LanError::InvalidPath)
        );
        assert_eq!(
            resolve_jailed_path(&root, r"C:\Windows", false),
            Err(LanError::InvalidPath)
        );
        assert_eq!(
            resolve_jailed_path(&root, "docs\0evil", false),
            Err(LanError::InvalidPath)
        );
        assert_eq!(
            resolve_jailed_path(&root, "docs/missing.txt", true),
            Err(LanError::NotFound)
        );
        assert!(resolve_jailed_path(&root, "docs/new_file.txt", false).is_ok());
    }

    #[test]
    fn test_two_nodes_readonly_browse_and_download() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let share_dir = tmp.path().join("public_share");
        fs::create_dir_all(share_dir.join("sub")).unwrap();
        fs::write(share_dir.join("hello.txt"), b"hello over lan!").unwrap();

        let server = LanShareService::start_for_test(
            0,
            false,
            vec![SharedFolderConfig {
                share_id: "pub1".to_string(),
                path: share_dir.clone(),
                name: "public_share".to_string(),
                writable: false,
                pin: None,
            }],
            Arc::new(|| {}),
        )
        .expect("start server");

        let client = LanShareService::start_for_test(0, false, Vec::new(), Arc::new(|| {}))
            .expect("start client");

        let peer = client
            .connect_manual_peer(&server.local_addr_display())
            .expect("connect manual peer");
        assert!(peer.manual);
        assert_eq!(peer.shares.len(), 1);
        assert_eq!(peer.shares[0].name, "public_share");
        assert!(!peer.shares[0].writable);
        assert!(!peer.shares[0].pin_required);

        let (entries, writable) =
            lan_list_dir(&peer.addr, "pub1", "", None).expect("list root");
        assert!(!writable);
        assert_eq!(entries.len(), 2);

        let dl_dest = tmp.path().join("downloaded.txt");
        let bytes = lan_download_file(&peer.addr, "pub1", "hello.txt", None, &dl_dest)
            .expect("download file");
        assert_eq!(bytes, 15);
        assert_eq!(fs::read(&dl_dest).unwrap(), b"hello over lan!");

        // Write ops must be blocked on read-only shares.
        assert_eq!(
            lan_create_dir(&peer.addr, "pub1", "blocked_dir", None),
            Err(LanError::ReadOnly)
        );
        assert_eq!(
            lan_upload_file(&peer.addr, "pub1", "up.txt", None, &dl_dest),
            Err(LanError::ReadOnly)
        );
        assert_eq!(
            lan_delete(&peer.addr, "pub1", "hello.txt", None),
            Err(LanError::ReadOnly)
        );
    }

    #[test]
    fn test_two_nodes_pin_auth_and_readwrite_crud() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let share_dir = tmp.path().join("rw_share");
        fs::create_dir_all(&share_dir).unwrap();

        let server = LanShareService::start_for_test(
            0,
            false,
            vec![SharedFolderConfig {
                share_id: "rw1".to_string(),
                path: share_dir.clone(),
                name: "rw_share".to_string(),
                writable: true,
                pin: Some("123456".to_string()),
            }],
            Arc::new(|| {}),
        )
        .expect("start server");

        let addr = server.local_addr_display();
        assert_eq!(lan_list_dir(&addr, "rw1", "", None), Err(LanError::PinRequired));
        assert_eq!(
            lan_list_dir(&addr, "rw1", "", Some("000000")),
            Err(LanError::InvalidPin)
        );

        let (entries, writable) =
            lan_list_dir(&addr, "rw1", "", Some("123456")).expect("list with pin");
        assert!(writable);
        assert!(entries.is_empty());

        let local_bundle = tmp.path().join("bundle");
        fs::create_dir_all(&local_bundle).unwrap();
        fs::write(local_bundle.join("data.bin"), b"payload-123").unwrap();

        lan_upload_path_recursive(&addr, "rw1", "", Some("123456"), &local_bundle)
            .expect("recursive upload");
        assert_eq!(
            fs::read(share_dir.join("bundle").join("data.bin")).unwrap(),
            b"payload-123"
        );

        lan_rename(
            &addr,
            "rw1",
            "bundle/data.bin",
            "renamed.bin",
            Some("123456"),
        )
        .expect("rename");
        assert!(share_dir.join("bundle").join("renamed.bin").is_file());

        lan_delete(&addr, "rw1", "bundle", Some("123456")).expect("delete dir");
        assert!(!share_dir.join("bundle").exists());
    }
}
