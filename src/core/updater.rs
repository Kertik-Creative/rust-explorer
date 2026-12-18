use std::ffi::OsStr;
use std::fs::{self, File};
use std::io::Write;
use std::os::windows::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::process::Command;

use serde::Deserialize;
use windows::core::{w, PCWSTR};
use windows::Win32::Networking::WinHttp::{
    WinHttpCloseHandle, WinHttpConnect, WinHttpOpen, WinHttpOpenRequest, WinHttpQueryHeaders,
    WinHttpReadData, WinHttpReceiveResponse, WinHttpSendRequest, WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY,
    WINHTTP_ACCESS_TYPE_DEFAULT_PROXY, WINHTTP_FLAG_SECURE, WINHTTP_QUERY_FLAG_NUMBER,
    WINHTTP_QUERY_STATUS_CODE,
};

pub const GITHUB_LATEST_RELEASE_URL: &str =
    "https://api.github.com/repos/Kertik-Creative/rust-explorer/releases/latest";
pub const GITHUB_RELEASES_PAGE: &str =
    "https://github.com/Kertik-Creative/rust-explorer/releases";
pub const SETUP_ASSET_NAME: &str = "rust-explorer-setup.exe";
pub const CURRENT_VERSION: &str = env!("CARGO_PKG_VERSION");

const MAX_RELEASE_JSON_BYTES: usize = 1024 * 1024;
const MAX_INSTALLER_BYTES: usize = 128 * 1024 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct SemVer {
    pub major: u64,
    pub minor: u64,
    pub patch: u64,
}

/// Parses `"v0.2.0"` or `"0.3.0-rc1"` into a `SemVer` triple.
pub fn parse_semver(raw: &str) -> Option<SemVer> {
    let trimmed = raw.trim().trim_start_matches(['v', 'V']);
    let core = trimmed.split(['-', '+']).next()?.trim();
    if core.is_empty() {
        return None;
    }
    let mut parts = core.split('.');
    let major = parts.next()?.parse::<u64>().ok()?;
    let minor = parts.next().unwrap_or("0").parse::<u64>().ok()?;
    let patch = parts.next().unwrap_or("0").parse::<u64>().ok()?;
    if parts.next().is_some() {
        return None;
    }
    Some(SemVer {
        major,
        minor,
        patch,
    })
}

/// Returns `true` when `remote_tag` represents a strictly newer version than `current`,
/// treating pre-releases of the same numeric version as not newer.
pub fn is_newer_version(current: &str, remote_tag: &str) -> bool {
    let Some(cur) = parse_semver(current) else {
        return false;
    };
    let Some(rem) = parse_semver(remote_tag) else {
        return false;
    };
    if rem > cur {
        true
    } else if rem == cur {
        let cur_pre = current.contains('-');
        let rem_pre = remote_tag.contains('-');
        cur_pre && !rem_pre
    } else {
        false
    }
}

/// Parsed metadata for a published GitHub release.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReleaseInfo {
    pub tag_name: String,
    pub name: String,
    pub html_url: String,
    pub setup_download_url: Option<String>,
    pub setup_size_bytes: Option<u64>,
    pub body: String,
}

/// Outcome of checking GitHub Releases against `CURRENT_VERSION`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UpdateCheckResult {
    UpToDate {
        current: String,
        latest_tag: String,
    },
    Available {
        current: String,
        release: ReleaseInfo,
    },
}

#[derive(Deserialize)]
struct GhAsset {
    name: String,
    browser_download_url: String,
    size: u64,
}

#[derive(Deserialize)]
struct GhRelease {
    tag_name: String,
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    html_url: String,
    #[serde(default)]
    body: Option<String>,
    #[serde(default)]
    draft: bool,
    #[serde(default)]
    prerelease: bool,
    #[serde(default)]
    assets: Vec<GhAsset>,
}

/// Parses GitHub's `/releases/latest` JSON payload into [`ReleaseInfo`].
pub fn parse_github_release_json(json_str: &str) -> Result<ReleaseInfo, String> {
    let parsed: GhRelease = serde_json::from_str(json_str)
        .map_err(|e| format!("Failed to parse GitHub release JSON: {e}"))?;
    if parsed.draft || parsed.prerelease {
        return Err("Latest release is marked draft or prerelease.".to_string());
    }
    if parsed.tag_name.trim().is_empty() {
        return Err("Release metadata is missing tag_name.".to_string());
    }

    let setup_asset = parsed
        .assets
        .iter()
        .find(|a| a.name.eq_ignore_ascii_case(SETUP_ASSET_NAME))
        .filter(|a| a.browser_download_url.starts_with("https://"));

    Ok(ReleaseInfo {
        tag_name: parsed.tag_name.clone(),
        name: parsed
            .name
            .filter(|s| !s.trim().is_empty())
            .unwrap_or(parsed.tag_name),
        html_url: if parsed.html_url.starts_with("https://") {
            parsed.html_url
        } else {
            GITHUB_RELEASES_PAGE.to_string()
        },
        setup_download_url: setup_asset.map(|a| a.browser_download_url.clone()),
        setup_size_bytes: setup_asset.map(|a| a.size),
        body: parsed.body.unwrap_or_default(),
    })
}

fn to_wide_null(s: &OsStr) -> Vec<u16> {
    s.encode_wide().chain(std::iter::once(0)).collect()
}

fn split_https_url(url: &str) -> Result<(String, u16, String), String> {
    let rest = url
        .strip_prefix("https://")
        .ok_or_else(|| "Only HTTPS URLs are permitted for updates.".to_string())?;
    let (host_port, path_and_query) = match rest.find('/') {
        Some(idx) => (&rest[..idx], &rest[idx..]),
        None => (rest, "/"),
    };
    if host_port.is_empty() {
        return Err("URL missing host.".to_string());
    }
    let (host, port) = if let Some((h, p)) = host_port.rsplit_once(':') {
        let port_num = p
            .parse::<u16>()
            .map_err(|_| format!("Invalid HTTPS port in URL: {p}"))?;
        (h.to_string(), port_num)
    } else {
        (host_port.to_string(), 443u16)
    };
    Ok((host, port, path_and_query.to_string()))
}

struct WinHttpHandleGuard(*mut core::ffi::c_void);

impl Drop for WinHttpHandleGuard {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe {
                let _ = WinHttpCloseHandle(self.0);
            }
        }
    }
}

fn winhttp_get(url: &str, headers: &str, dest_file: Option<&Path>, max_bytes: usize) -> Result<Vec<u8>, String> {
    let (host, port, object_name) = split_https_url(url)?;
    let agent = format!("rust-explorer/{CURRENT_VERSION}");
    let agent_w = to_wide_null(OsStr::new(&agent));

    let mut session = unsafe {
        WinHttpOpen(
            PCWSTR(agent_w.as_ptr()),
            WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY,
            PCWSTR::null(),
            PCWSTR::null(),
            0,
        )
    };
    if session.is_null() {
        session = unsafe {
            WinHttpOpen(
                PCWSTR(agent_w.as_ptr()),
                WINHTTP_ACCESS_TYPE_DEFAULT_PROXY,
                PCWSTR::null(),
                PCWSTR::null(),
                0,
            )
        };
    }
    if session.is_null() {
        return Err(format!(
            "WinHttpOpen failed: {:?}",
            std::io::Error::last_os_error()
        ));
    }
    let _session_guard = WinHttpHandleGuard(session);

    let host_w = to_wide_null(OsStr::new(&host));
    let conn = unsafe { WinHttpConnect(session, PCWSTR(host_w.as_ptr()), port, 0) };
    if conn.is_null() {
        return Err(format!(
            "WinHttpConnect({host}) failed: {:?}",
            std::io::Error::last_os_error()
        ));
    }
    let _conn_guard = WinHttpHandleGuard(conn);

    let path_w = to_wide_null(OsStr::new(&object_name));
    let accept_all = w!("*/*");
    let accept_arr = [accept_all, PCWSTR::null()];
    let req = unsafe {
        WinHttpOpenRequest(
            conn,
            w!("GET"),
            PCWSTR(path_w.as_ptr()),
            PCWSTR::null(),
            PCWSTR::null(),
            accept_arr.as_ptr(),
            WINHTTP_FLAG_SECURE,
        )
    };
    if req.is_null() {
        return Err(format!(
            "WinHttpOpenRequest failed: {:?}",
            std::io::Error::last_os_error()
        ));
    }
    let _req_guard = WinHttpHandleGuard(req);

    let headers_w: Vec<u16> = headers.encode_utf16().collect();
    let header_slice = (!headers_w.is_empty()).then_some(headers_w.as_slice());
    unsafe { WinHttpSendRequest(req, header_slice, None, 0, 0, 0) }
        .map_err(|e| format!("Network request failed: {e}"))?;
    unsafe { WinHttpReceiveResponse(req, std::ptr::null_mut()) }
        .map_err(|e| format!("Network response failed: {e}"))?;

    let mut status_code: u32 = 0;
    let mut status_size = std::mem::size_of::<u32>() as u32;
    let mut header_idx = 0u32;
    unsafe {
        WinHttpQueryHeaders(
            req,
            WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER,
            PCWSTR::null(),
            Some((&mut status_code as *mut u32).cast()),
            &mut status_size,
            &mut header_idx,
        )
    }
    .map_err(|e| format!("WinHttpQueryHeaders failed: {e}"))?;

    if !(200..=299).contains(&status_code) {
        return Err(format!("GitHub returned HTTP {status_code}"));
    }

    let mut out_file = if let Some(path) = dest_file {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).map_err(|e| format!("Failed to create dir: {e}"))?;
        }
        Some(File::create(path).map_err(|e| format!("Failed to create file: {e}"))?)
    } else {
        None
    };

    let mut total_read = 0usize;
    let mut mem_buf = Vec::new();
    let mut chunk = vec![0u8; 64 * 1024];
    loop {
        let mut read_now = 0u32;
        unsafe {
            WinHttpReadData(
                req,
                chunk.as_mut_ptr().cast(),
                chunk.len() as u32,
                &mut read_now,
            )
        }
        .map_err(|e| format!("WinHttpReadData failed: {e}"))?;
        if read_now == 0 {
            break;
        }
        let n = read_now as usize;
        total_read = total_read.saturating_add(n);
        if total_read > max_bytes {
            return Err("Downloaded payload exceeded maximum allowed size.".to_string());
        }
        if let Some(ref mut f) = out_file {
            f.write_all(&chunk[..n])
                .map_err(|e| format!("Failed to write update file: {e}"))?;
        } else {
            mem_buf.extend_from_slice(&chunk[..n]);
        }
    }

    if let Some(ref mut f) = out_file {
        f.flush()
            .map_err(|e| format!("Failed to flush update file: {e}"))?;
    }
    Ok(mem_buf)
}

/// Checks GitHub Releases (`releases/latest`) for a newer version than [`CURRENT_VERSION`].
pub fn check_latest_release() -> Result<UpdateCheckResult, String> {
    let bytes = winhttp_get(
        GITHUB_LATEST_RELEASE_URL,
        "Accept: application/vnd.github+json\r\nX-GitHub-Api-Version: 2022-11-28\r\n",
        None,
        MAX_RELEASE_JSON_BYTES,
    )?;
    let json_str = String::from_utf8(bytes)
        .map_err(|e| format!("GitHub API response was not valid UTF-8: {e}"))?;
    let release = parse_github_release_json(&json_str)?;

    if is_newer_version(CURRENT_VERSION, &release.tag_name) {
        Ok(UpdateCheckResult::Available {
            current: CURRENT_VERSION.to_string(),
            release,
        })
    } else {
        Ok(UpdateCheckResult::UpToDate {
            current: CURRENT_VERSION.to_string(),
            latest_tag: release.tag_name,
        })
    }
}

/// Downloads `rust-explorer-setup.exe` for `release` into `%TEMP%\rust-explorer-update\`.
pub fn download_installer(release: &ReleaseInfo) -> Result<PathBuf, String> {
    let url = release.setup_download_url.as_deref().ok_or_else(|| {
        format!(
            "Release {} does not contain an HTTPS {SETUP_ASSET_NAME} asset.",
            release.tag_name
        )
    })?;
    let safe_tag: String = release
        .tag_name
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() || c == '.' || c == '-' { c } else { '_' })
        .collect();
    let dir = std::env::temp_dir().join("rust-explorer-update");
    let final_path = dir.join(format!("rust-explorer-setup-{safe_tag}.exe"));
    let part_path = dir.join(format!("rust-explorer-setup-{safe_tag}.part"));

    if let Err(err) = winhttp_get(url, "Accept: application/octet-stream\r\n", Some(&part_path), MAX_INSTALLER_BYTES) {
        let _ = fs::remove_file(&part_path);
        return Err(err);
    }

    let meta = fs::metadata(&part_path).map_err(|e| format!("Failed to inspect download: {e}"))?;
    if let Some(expected_size) = release.setup_size_bytes {
        if expected_size > 0 && meta.len() != expected_size {
            let _ = fs::remove_file(&part_path);
            return Err(format!(
                "Downloaded installer size mismatch (expected {expected_size} bytes, got {}).",
                meta.len()
            ));
        }
    }

    let mut header = [0u8; 2];
    {
        use std::io::Read;
        let mut f = File::open(&part_path).map_err(|e| format!("Failed to open download: {e}"))?;
        f.read_exact(&mut header)
            .map_err(|e| format!("Downloaded file was too small: {e}"))?;
    }
    if &header != b"MZ" {
        let _ = fs::remove_file(&part_path);
        return Err("Downloaded installer is not a valid Windows executable.".to_string());
    }

    if final_path.exists() {
        let _ = fs::remove_file(&final_path);
    }
    fs::rename(&part_path, &final_path).map_err(|e| {
        let _ = fs::remove_file(&part_path);
        format!("Failed to finalize update download: {e}")
    })?;
    Ok(final_path)
}

/// Returns the CLI arguments passed to the downloaded installer for clean silent self-update.
pub fn installer_restart_args(pid: u32) -> [String; 4] {
    [
        "--silent".to_string(),
        "--launch".to_string(),
        "--wait-pid".to_string(),
        pid.to_string(),
    ]
}

/// Spawns the downloaded `rust-explorer-setup.exe` waiting on the current PID to exit, then
/// upgrading and relaunching `rust-explorer.exe`.
pub fn spawn_installer_for_restart(setup_path: &Path) -> Result<(), String> {
    let args = installer_restart_args(std::process::id());
    Command::new(setup_path)
        .args(&args)
        .spawn()
        .map(|_| ())
        .map_err(|e| format!("Failed to launch updater {}: {e}", setup_path.display()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_semver_parsing_and_comparison() {
        assert_eq!(
            parse_semver("v0.2.0"),
            Some(SemVer {
                major: 0,
                minor: 2,
                patch: 0
            })
        );
        assert_eq!(
            parse_semver("V1.12.3-beta.1+build5"),
            Some(SemVer {
                major: 1,
                minor: 12,
                patch: 3
            })
        );
        assert_eq!(parse_semver("not-a-version"), None);

        assert!(is_newer_version("0.2.0", "v0.3.0"));
        assert!(is_newer_version("0.2.0", "v0.2.10"));
        assert!(is_newer_version("0.2.0", "v1.0.0"));
        assert!(is_newer_version("0.3.0-rc1", "v0.3.0"));
        assert!(!is_newer_version("0.3.0", "v0.3.0"));
        assert!(!is_newer_version("0.3.0", "v0.2.9"));
        assert!(!is_newer_version("0.3.0", "v0.3.0-rc1"));
    }

    #[test]
    fn test_parse_github_release_json_extracts_setup_asset_and_rejects_http() {
        let json = r#"{
            "tag_name": "v0.3.0",
            "name": "v0.3.0 - Updater",
            "html_url": "https://github.com/Kertik-Creative/rust-explorer/releases/tag/v0.3.0",
            "body": "Adds check for updates.",
            "draft": false,
            "prerelease": false,
            "assets": [
                {
                    "name": "rust-explorer.exe",
                    "browser_download_url": "https://github.com/Kertik-Creative/rust-explorer/releases/download/v0.3.0/rust-explorer.exe",
                    "size": 2100000
                },
                {
                    "name": "rust-explorer-setup.exe",
                    "browser_download_url": "https://github.com/Kertik-Creative/rust-explorer/releases/download/v0.3.0/rust-explorer-setup.exe",
                    "size": 2400000
                }
            ]
        }"#;
        let info = parse_github_release_json(json).expect("parse release");
        assert_eq!(info.tag_name, "v0.3.0");
        assert_eq!(
            info.setup_download_url.as_deref(),
            Some("https://github.com/Kertik-Creative/rust-explorer/releases/download/v0.3.0/rust-explorer-setup.exe")
        );
        assert_eq!(info.setup_size_bytes, Some(2_400_000));

        // Plain http:// asset URLs must be rejected.
        let insecure_json = json.replace("https://github.com/Kertik-Creative/rust-explorer/releases/download", "http://github.com/Kertik-Creative/rust-explorer/releases/download");
        let insecure = parse_github_release_json(&insecure_json).expect("parse release");
        assert!(insecure.setup_download_url.is_none());
    }

    #[test]
    fn test_parse_github_release_json_rejects_draft() {
        let json = r#"{"tag_name": "v0.9.0", "draft": true, "prerelease": false, "assets": []}"#;
        assert!(parse_github_release_json(json).is_err());
    }
}
