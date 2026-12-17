//! SONAIRE by BenniX — Tailscale Funnel OTA Auto-Updater & Sandboxed Release Server.
//!
//! 1. **Client Auto-Updater (`UpdaterState`)**:
//!    - Queries the configured HTTPS Tailscale Funnel release feed (`latest.json`) on startup (+5s)
//!      and every 30 minutes while running in the System Tray (or manually on demand).
//!    - Compares semantic versions (`major.minor.patch`).
//!    - Downloads updates in streaming background chunks with live progress telemetry (`0..100%`).
//!    - **Mandatory SHA-256 verification** (`provenance::sha256_file_hex`) before executing any installer!
//!    - Launches Inno Setup silently (`/VERYSILENT /NORESTART /CLOSEAPPLICATIONS`) so the app
//!      upgrades and auto-relaunches seamlessly without manual PowerShell commands!
//!
//! 2. **Sandboxed Read-Only OTA Distribution Server (`run_ota_server`)**:
//!    - Runs strictly on `127.0.0.1:7899` (NEVER exposes the user's audio console `:7890`!).
//!    - Exposed cleanly to clients via `tailscale funnel --bg --set-path=/sonaire-updates http://127.0.0.1:7899`.
//!    - Strictly allowlists `latest.json` and `SONAIRE-by-BenniX-Setup-*.exe` (zero path traversal).

use std::path::PathBuf;
use std::sync::{Arc, RwLock};
use std::time::Duration;

use axum::body::{Body, Bytes};
use axum::extract::{Path as AxumPath, State};
use axum::http::{StatusCode, header};
use axum::response::{IntoResponse, Json, Response};
use axum::routing::get;
use axum::Router;
use serde::{Deserialize, Serialize};
use tokio::io::AsyncReadExt;

use crate::provenance::{PRODUCT_FULL_NAME, sha256_file_hex};

/// Official default Tailscale Funnel OTA Release Feed for SONAIRE by BenniX.
pub const DEFAULT_OTA_FEED_URL: &str =
    "https://desktop-6vh4lbn.tailc1f51b.ts.net/sonaire-updates/latest.json";

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ReleaseManifest {
    pub product: String,
    #[serde(default)]
    pub author: String,
    #[serde(default = "default_channel")]
    pub channel: String,
    pub version: String,
    #[serde(default)]
    pub edition: String,
    #[serde(default)]
    pub released_at: String,
    pub filename: String,
    pub download_url: String,
    #[serde(default)]
    pub size_bytes: u64,
    pub sha256: String,
    #[serde(default)]
    pub provenance_seal: String,
    #[serde(default)]
    pub notes: Vec<String>,
}

fn default_channel() -> String {
    "stable".to_string()
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UpdaterConfig {
    pub feed_url: String,
    pub auto_check: bool,
}

impl Default for UpdaterConfig {
    fn default() -> Self {
        Self {
            feed_url: DEFAULT_OTA_FEED_URL.to_string(),
            auto_check: true,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UpdaterStatus {
    pub current_version: String,
    pub feed_url: String,
    pub auto_check: bool,
    /// "idle" | "checking" | "up_to_date" | "available" | "downloading" | "verifying" | "installing" | "error"
    pub state: String,
    pub update_available: bool,
    pub latest: Option<ReleaseManifest>,
    pub progress_pct: f32,
    pub downloaded_bytes: u64,
    pub total_bytes: u64,
    pub message: String,
    pub last_checked_epoch: u64,
}

impl Default for UpdaterStatus {
    fn default() -> Self {
        let cfg = load_updater_config();
        Self {
            current_version: env!("CARGO_PKG_VERSION").to_string(),
            feed_url: cfg.feed_url,
            auto_check: cfg.auto_check,
            state: "idle".to_string(),
            update_available: false,
            latest: None,
            progress_pct: 0.0,
            downloaded_bytes: 0,
            total_bytes: 0,
            message: "Sẵn sàng kiểm tra cập nhật OTA qua Tailscale Funnel".to_string(),
            last_checked_epoch: 0,
        }
    }
}

pub fn parse_semver(v: &str) -> (u32, u32, u32) {
    let clean = v.trim().trim_start_matches(['v', 'V']);
    let mut parts = clean.split('.');
    let major = parts
        .next()
        .and_then(|s| s.split('-').next())
        .and_then(|s| s.parse::<u32>().ok())
        .unwrap_or(0);
    let minor = parts
        .next()
        .and_then(|s| s.split('-').next())
        .and_then(|s| s.parse::<u32>().ok())
        .unwrap_or(0);
    let patch = parts
        .next()
        .and_then(|s| s.split('-').next())
        .and_then(|s| s.parse::<u32>().ok())
        .unwrap_or(0);
    (major, minor, patch)
}

pub fn is_newer_version(current: &str, remote: &str) -> bool {
    parse_semver(remote) > parse_semver(current)
}

fn updater_data_dir() -> PathBuf {
    std::env::var_os("LOCALAPPDATA")
        .or_else(|| std::env::var_os("XDG_DATA_HOME"))
        .or_else(|| {
            std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".local/share").into_os_string())
        })
        .map(PathBuf::from)
        .unwrap_or_else(std::env::temp_dir)
        .join(PRODUCT_FULL_NAME)
}

fn updater_config_path() -> PathBuf {
    updater_data_dir().join("updater.json")
}

pub fn load_updater_config() -> UpdaterConfig {
    let p = updater_config_path();
    if let Ok(bytes) = std::fs::read(&p) {
        if let Ok(cfg) = serde_json::from_slice::<UpdaterConfig>(&bytes) {
            if !cfg.feed_url.trim().is_empty() {
                return cfg;
            }
        }
    }
    UpdaterConfig::default()
}

pub fn save_updater_config(cfg: &UpdaterConfig) -> anyhow::Result<()> {
    let p = updater_config_path();
    if let Some(dir) = p.parent() {
        std::fs::create_dir_all(dir)?;
    }
    std::fs::write(&p, serde_json::to_string_pretty(cfg)?)?;
    Ok(())
}

fn now_epoch() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

fn curl_bin() -> &'static str {
    if cfg!(target_os = "windows") {
        "curl.exe"
    } else {
        "curl"
    }
}

/// Synchronously check the configured Tailscale Funnel `latest.json` feed and update shared status.
pub fn check_for_update_now(status_lock: &Arc<RwLock<UpdaterStatus>>) -> UpdaterStatus {
    let (feed_url, current_ver) = {
        let mut st = status_lock.write().unwrap();
        st.state = "checking".to_string();
        st.message = "Đang kết nối máy chủ cập nhật Tailscale Funnel...".to_string();
        (st.feed_url.clone(), st.current_version.clone())
    };

    if !feed_url.starts_with("https://") && !feed_url.starts_with("http://127.0.0.1") {
        let mut st = status_lock.write().unwrap();
        st.state = "error".to_string();
        st.message = "URL cập nhật phải dùng HTTPS (Tailscale Funnel)".to_string();
        return st.clone();
    }

    let mut cmd = std::process::Command::new(curl_bin());
    cmd.args([
        "-fsSL",
        "-m",
        "8",
        "-H",
        "Cache-Control: no-cache",
        "-A",
        &format!("SONAIRE-by-BenniX/{}", current_ver),
        &feed_url,
    ]);
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x08000000);
    }

    match cmd.output() {
        Ok(out) if out.status.success() => {
            match serde_json::from_slice::<ReleaseManifest>(&out.stdout) {
                Ok(manifest) => {
                    let newer = is_newer_version(&current_ver, &manifest.version);
                    let mut st = status_lock.write().unwrap();
                    st.last_checked_epoch = now_epoch();
                    st.update_available = newer;
                    st.total_bytes = manifest.size_bytes;
                    if newer {
                        st.state = "available".to_string();
                        st.message = format!(
                            "Đã có bản mới v{} (bạn đang dùng v{})",
                            manifest.version, current_ver
                        );
                    } else {
                        st.state = "up_to_date".to_string();
                        st.message = format!("Bạn đang dùng bản mới nhất (v{})", current_ver);
                    }
                    st.latest = Some(manifest);
                    st.clone()
                }
                Err(e) => {
                    let mut st = status_lock.write().unwrap();
                    st.last_checked_epoch = now_epoch();
                    st.state = "error".to_string();
                    st.message = format!("Manifest cập nhật không hợp lệ: {}", e);
                    st.clone()
                }
            }
        }
        Ok(out) => {
            let err_txt = String::from_utf8_lossy(&out.stderr).trim().to_string();
            let mut st = status_lock.write().unwrap();
            st.last_checked_epoch = now_epoch();
            st.state = "error".to_string();
            st.message = if err_txt.is_empty() {
                "Máy chủ cập nhật Tailscale Funnel tạm thời không phản hồi".to_string()
            } else {
                format!("Không thể kết nối máy chủ cập nhật ({})", err_txt)
            };
            st.clone()
        }
        Err(e) => {
            let mut st = status_lock.write().unwrap();
            st.last_checked_epoch = now_epoch();
            st.state = "error".to_string();
            st.message = format!("Lỗi gọi curl kiểm tra cập nhật: {}", e);
            st.clone()
        }
    }
}

/// Download the latest verified release over Tailscale Funnel with live progress,
/// verify exact SHA-256 integrity, and invoke silent Inno Setup upgrade + auto-relaunch!
pub fn download_and_install_update<F>(
    status_lock: Arc<RwLock<UpdaterStatus>>,
    on_ready_to_quit: F,
) where
    F: FnOnce() + Send + 'static,
{
    let manifest = {
        let st = status_lock.read().unwrap();
        if st.state == "downloading" || st.state == "verifying" || st.state == "installing" {
            return;
        }
        st.latest.clone()
    };

    let Some(manifest) = manifest else {
        if let Ok(mut st) = status_lock.write() {
            st.state = "error".to_string();
            st.message = "Chưa có thông tin bản cập nhật để tải".to_string();
        }
        return;
    };

    if !manifest.download_url.starts_with("https://")
        && !manifest.download_url.starts_with("http://127.0.0.1")
    {
        if let Ok(mut st) = status_lock.write() {
            st.state = "error".to_string();
            st.message = "Từ chối tải từ URL không bảo mật (yêu cầu HTTPS)".to_string();
        }
        return;
    }

    let safe_name: String = manifest
        .filename
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_' || *c == '.')
        .collect();
    if !safe_name.starts_with("SONAIRE-by-BenniX-Setup-") || !safe_name.ends_with(".exe") {
        if let Ok(mut st) = status_lock.write() {
            st.state = "error".to_string();
            st.message = "Tên file cài đặt không khớp chuẩn chính hãng SONAIRE".to_string();
        }
        return;
    }

    let updates_dir = updater_data_dir().join("updates");
    let _ = std::fs::create_dir_all(&updates_dir);
    let dst_path = updates_dir.join(&safe_name);
    let part_path = updates_dir.join(format!("{}.part", safe_name));
    let _ = std::fs::remove_file(&part_path);

    {
        let mut st = status_lock.write().unwrap();
        st.state = "downloading".to_string();
        st.progress_pct = 0.0;
        st.downloaded_bytes = 0;
        st.total_bytes = manifest.size_bytes;
        st.message = format!("Đang tải SONAIRE v{}...", manifest.version);
    }

    // Spawn curl in background while polling `.part` file size for smooth real-time progress %
    let mut cmd = std::process::Command::new(curl_bin());
    cmd.args([
        "-fsSL",
        "--retry",
        "2",
        "-o",
        &part_path.to_string_lossy(),
        &manifest.download_url,
    ]);
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x08000000);
    }

    let Ok(mut child) = cmd.spawn() else {
        if let Ok(mut st) = status_lock.write() {
            st.state = "error".to_string();
            st.message = "Không thể khởi chạy tiến trình tải cập nhật".to_string();
        }
        return;
    };

    let expected_size = manifest.size_bytes.max(1);
    loop {
        match child.try_wait() {
            Ok(Some(exit_status)) => {
                if !exit_status.success() {
                    let _ = std::fs::remove_file(&part_path);
                    if let Ok(mut st) = status_lock.write() {
                        st.state = "error".to_string();
                        st.message = "Tải bản cập nhật thất bại, hãy thử lại".to_string();
                    }
                    return;
                }
                break;
            }
            Ok(None) => {
                let dl = std::fs::metadata(&part_path).map(|m| m.len()).unwrap_or(0);
                let pct = ((dl as f64 / expected_size as f64) * 100.0).min(99.5) as f32;
                if let Ok(mut st) = status_lock.write() {
                    st.downloaded_bytes = dl;
                    st.progress_pct = (pct * 10.0).round() / 10.0;
                    st.message = format!(
                        "Đang tải v{} ({:.1} / {:.1} MB · {:.0}%)",
                        manifest.version,
                        dl as f64 / (1024.0 * 1024.0),
                        expected_size as f64 / (1024.0 * 1024.0),
                        pct
                    );
                }
                std::thread::sleep(Duration::from_millis(180));
            }
            Err(_) => {
                let _ = std::fs::remove_file(&part_path);
                return;
            }
        }
    }

    // Mandatory cryptographic SHA-256 verification before launching installer
    {
        let mut st = status_lock.write().unwrap();
        st.state = "verifying".to_string();
        st.progress_pct = 100.0;
        st.message = "Đang xác thực chữ ký SHA-256 chính hãng BenniX...".to_string();
    }

    let computed = match sha256_file_hex(&part_path) {
        Ok(h) => h,
        Err(e) => {
            let _ = std::fs::remove_file(&part_path);
            if let Ok(mut st) = status_lock.write() {
                st.state = "error".to_string();
                st.message = format!("Không thể đọc file cập nhật để kiểm tra SHA-256: {}", e);
            }
            return;
        }
    };

    if !computed.eq_ignore_ascii_case(manifest.sha256.trim()) {
        let _ = std::fs::remove_file(&part_path);
        if let Ok(mut st) = status_lock.write() {
            st.state = "error".to_string();
            st.message = "Cảnh báo bảo mật: SHA-256 không khớp! Đã hủy cài đặt để bảo vệ máy."
                .to_string();
        }
        return;
    }

    let _ = std::fs::remove_file(&dst_path);
    if let Err(e) = std::fs::rename(&part_path, &dst_path) {
        let _ = std::fs::remove_file(&part_path);
        if let Ok(mut st) = status_lock.write() {
            st.state = "error".to_string();
            st.message = format!("Không thể chuẩn bị bộ cài: {}", e);
        }
        return;
    }

    {
        let mut st = status_lock.write().unwrap();
        st.state = "installing".to_string();
        st.message = format!(
            "✓ SHA-256 hợp lệ! Đang tự động nâng cấp lên v{} và khởi chạy lại...",
            manifest.version
        );
    }

    // Launch verified Inno Setup silently via ShellExecute (handles both asInvoker and UAC elevation cleanly!)
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        let ps_cmd = format!(
            "Start-Process -FilePath '{}' -ArgumentList '/VERYSILENT /SUPPRESSMSGBOXES /NORESTART /CLOSEAPPLICATIONS /FORCECLOSEAPPLICATIONS'",
            dst_path.display().to_string().replace('\'', "''")
        );
        let spawn_res = std::process::Command::new("powershell.exe")
            .args(["-NoProfile", "-WindowStyle", "Hidden", "-Command", &ps_cmd])
            .creation_flags(0x08000000)
            .spawn();
        if let Err(e) = spawn_res {
            if let Ok(mut st) = status_lock.write() {
                st.state = "error".to_string();
                st.message = format!("Không thể mở trình cài đặt cập nhật: {}", e);
            }
            return;
        }
    }

    // Give UI 450ms to render "Đang tự động nâng cấp..." then exit gracefully for file replacement
    std::thread::sleep(Duration::from_millis(450));
    on_ready_to_quit();
}

/* ============================================================================
   SANDBOXED READ-ONLY OTA DISTRIBUTION SERVER (EXPOSED VIA TAILSCALE FUNNEL)
   ============================================================================ */

#[derive(Clone)]
struct OtaServerState {
    dist_dir: PathBuf,
}

fn is_allowed_installer_name(name: &str) -> bool {
    !name.contains('/')
        && !name.contains('\\')
        && !name.contains("..")
        && name.starts_with("SONAIRE-by-BenniX-Setup-")
        && name.ends_with(".exe")
}

async fn ota_health(State(st): State<OtaServerState>) -> impl IntoResponse {
    let latest_ver = std::fs::read(st.dist_dir.join("latest.json"))
        .ok()
        .and_then(|b| serde_json::from_slice::<ReleaseManifest>(&b).ok())
        .map(|m| m.version);
    Json(serde_json::json!({
        "ok": true,
        "service": "sonaire-ota-server",
        "product": PRODUCT_FULL_NAME,
        "latest_version": latest_ver,
    }))
}

async fn ota_latest_json(State(st): State<OtaServerState>) -> Response {
    let path = st.dist_dir.join("latest.json");
    match tokio::fs::read(&path).await {
        Ok(bytes) => (
            [
                (header::CONTENT_TYPE, "application/json; charset=utf-8"),
                (header::CACHE_CONTROL, "no-cache, max-age=0"),
                (header::ACCESS_CONTROL_ALLOW_ORIGIN, "*"),
            ],
            bytes,
        )
            .into_response(),
        Err(_) => (
            StatusCode::NOT_FOUND,
            Json(serde_json::json!({ "ok": false, "error": "latest.json not published yet" })),
        )
            .into_response(),
    }
}

async fn ota_download_installer(
    State(st): State<OtaServerState>,
    AxumPath(filename): AxumPath<String>,
) -> Response {
    if !is_allowed_installer_name(&filename) {
        return (StatusCode::FORBIDDEN, "Forbidden file").into_response();
    }
    let path = st.dist_dir.join(&filename);
    let Ok(meta) = tokio::fs::metadata(&path).await else {
        return (StatusCode::NOT_FOUND, "Installer not found").into_response();
    };
    let Ok(file) = tokio::fs::File::open(&path).await else {
        return (StatusCode::INTERNAL_SERVER_ERROR, "Failed to open installer").into_response();
    };

    let stream = futures_util::stream::unfold(file, |mut f| async move {
        let mut buf = vec![0u8; 64 * 1024];
        match f.read(&mut buf).await {
            Ok(0) => None,
            Ok(n) => {
                buf.truncate(n);
                Some((Ok::<_, std::io::Error>(Bytes::from(buf)), f))
            }
            Err(e) => Some((Err(e), f)),
        }
    });

    Response::builder()
        .status(StatusCode::OK)
        .header(header::CONTENT_TYPE, "application/octet-stream")
        .header(header::CONTENT_LENGTH, meta.len().to_string())
        .header(
            header::CONTENT_DISPOSITION,
            format!("attachment; filename=\"{}\"", filename),
        )
        .header(header::CACHE_CONTROL, "public, max-age=3600")
        .body(Body::from_stream(stream))
        .unwrap_or_else(|_| StatusCode::INTERNAL_SERVER_ERROR.into_response())
}

pub fn build_ota_router(dist_dir: PathBuf) -> Router {
    let st = OtaServerState { dist_dir };
    Router::new()
        .route("/health", get(ota_health))
        .route("/latest.json", get(ota_latest_json))
        .route("/downloads/{filename}", get(ota_download_installer))
        // Also accept unstripped `/sonaire-updates/...` paths seamlessly
        .route("/sonaire-updates/health", get(ota_health))
        .route("/sonaire-updates/latest.json", get(ota_latest_json))
        .route(
            "/sonaire-updates/downloads/{filename}",
            get(ota_download_installer),
        )
        .with_state(st)
}

pub async fn run_ota_server(port: u16, dist_dir: PathBuf) -> anyhow::Result<()> {
    let addr = std::net::SocketAddr::from(([127, 0, 0, 1], port));
    let listener = tokio::net::TcpListener::bind(addr).await?;
    println!("\n================================================================");
    println!("  SONAIRE by BenniX — Read-Only OTA Release Server LIVE!");
    println!("  Local   : http://127.0.0.1:{}/latest.json", port);
    println!("  DistDir : {}", dist_dir.display());
    println!("  Funnel  : {}", DEFAULT_OTA_FEED_URL);
    println!("================================================================\n");
    axum::serve(listener, build_ota_router(dist_dir)).await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn semver_comparison_works_accurately() {
        assert!(is_newer_version("2.1.0", "2.2.0"));
        assert!(is_newer_version("2.1.0", "2.1.1"));
        assert!(is_newer_version("2.9.9", "3.0.0"));
        assert!(!is_newer_version("2.2.0", "2.2.0"));
        assert!(!is_newer_version("2.2.0", "2.1.9"));
    }

    #[test]
    fn ota_filename_allowlist_blocks_traversal() {
        assert!(is_allowed_installer_name("SONAIRE-by-BenniX-Setup-2.2.0-x64.exe"));
        assert!(!is_allowed_installer_name("../secret.exe"));
        assert!(!is_allowed_installer_name("SONAIRE-by-BenniX-Setup-2.2.0-x64.exe/../foo"));
        assert!(!is_allowed_installer_name("cmd.exe"));
    }
}
