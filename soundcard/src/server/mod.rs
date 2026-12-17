//! Axum HTTP + 30fps WebSocket Soundcard Console Server.

pub mod lyrics;
pub mod stage_bridge;
pub mod yt_search;

use std::path::PathBuf;
use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::time::Duration;

use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
use axum::extract::{DefaultBodyLimit, Multipart, Path as AxumPath, Query, State};
use axum::http::{StatusCode, header};
use axum::response::{Html, IntoResponse, Json};
use axum::routing::{get, post};
use axum::Router;
use futures_util::StreamExt;
use serde::{Deserialize, Serialize};
use tokio::time::interval;

use crate::dsp::{SoundcardParams, VocalFilterMode, VocalStrip};
use crate::engine::audio_io::{
    AudioCommand, RoutingConfig, SoundcardRuntime, current_platform, enumerate_devices,
    open_os_sound_settings, recommended_virtual_driver,
};
use crate::engine::neural_stem::{MdxModelKind, ensure_model_downloaded};
use crate::provenance::provenance_info;
use crate::system::mic_brand::{apply_sonaire_mic_branding, inspect_mic_branding};
use crate::system::updater::{
    UpdaterConfig, check_for_update_now, download_and_install_update, save_updater_config,
};

const UI_HTML: &str = include_str!("ui.html");
const APP_ICON_PNG: &[u8] = include_bytes!("../../assets/app_icon_256.png");
const BRAND_LOGO_H_DARK: &[u8] = include_bytes!("../../assets/brand/logo-horizontal-dark.svg");
const BRAND_LOGO_H_LIGHT: &[u8] = include_bytes!("../../assets/brand/logo-horizontal-light.svg");
const BRAND_LOGO_S_DARK: &[u8] = include_bytes!("../../assets/brand/logo-stacked-dark.svg");
const BRAND_LOGO_S_LIGHT: &[u8] = include_bytes!("../../assets/brand/logo-stacked-light.svg");
const BRAND_SYMBOL_GOLD: &[u8] = include_bytes!("../../assets/brand/symbol-champagne.svg");
const BG_AI_VOICE: &[u8] = include_bytes!("../../assets/bg/ai_voice.jpg");
const BG_MEETING: &[u8] = include_bytes!("../../assets/bg/meeting.jpg");
const BG_KARAOKE_HEADPHONE: &[u8] = include_bytes!("../../assets/bg/karaoke_headphone.jpg");
const BG_KARAOKE_SPEAKER: &[u8] = include_bytes!("../../assets/bg/karaoke_speaker.jpg");

#[derive(Debug, Clone)]
pub enum AppControlCmd {
    ShowWindow,
    HideWindow,
    QuitApp,
    SyncTray,
    StageNavigate(String),
    StageBounds {
        visible: bool,
        x: f64,
        y: f64,
        width: f64,
        height: f64,
    },
    StageSetCapture(bool),
    StageEval(String),
    StageDestroy,
}

#[derive(Deserialize)]
struct LyricsQuery {
    q: String,
    artist: Option<String>,
    video_id: Option<String>,
    duration: Option<f32>,
}

#[derive(Deserialize)]
struct LyricsAutoSyncReq {
    text: String,
    title: Option<String>,
    artist: Option<String>,
    duration: Option<f32>,
}

#[derive(Deserialize)]
struct StageNavReq {
    url: Option<String>,
    platform: Option<String>,
    query: Option<String>,
}

#[derive(Deserialize)]
struct StageBoundsReq {
    visible: bool,
    x: f64,
    y: f64,
    width: f64,
    height: f64,
}

#[derive(Deserialize)]
struct StageActionReq {
    action: String,
    value: Option<f32>,
}

#[derive(Deserialize)]
struct KaraokeSearchQuery {
    q: String,
}

#[derive(Deserialize)]
struct PlayYoutubeReq {
    video_id: String,
    title: Option<String>,
    artist: Option<String>,
    thumbnail: Option<String>,
    hq_mode: Option<bool>,
}

#[derive(Deserialize)]
struct ModelPrepareReq {
    hq_mode: Option<bool>,
}

#[derive(Deserialize)]
struct StageLoginReq {
    open: bool,
    platform: Option<String>,
    x: Option<f64>,
    y: Option<f64>,
    width: Option<f64>,
    height: Option<f64>,
}

pub type AppControlFn = Arc<dyn Fn(AppControlCmd) + Send + Sync>;

#[derive(Clone)]
struct AppState {
    rt: Arc<SoundcardRuntime>,
    control: Option<AppControlFn>,
}

impl AppState {
    fn emit(&self, cmd: AppControlCmd) {
        if let Some(cb) = &self.control {
            cb(cmd);
        }
    }
}

#[derive(Deserialize)]
struct AutostartReq {
    enabled: bool,
}

#[derive(Serialize)]
struct PresetItem {
    id: &'static str,
    name: &'static str,
    desc: &'static str,
}

#[derive(Deserialize)]
struct KaraokeControlReq {
    action: String, // "play" | "pause" | "seek"
    position_secs: Option<f32>,
}

pub fn build_router(rt: Arc<SoundcardRuntime>) -> Router {
    build_router_with_control(rt, None)
}

pub fn build_router_with_control(
    rt: Arc<SoundcardRuntime>,
    control: Option<AppControlFn>,
) -> Router {
    let state = AppState { rt, control };
    Router::new()
        .route("/", get(index_handler))
        .route("/assets/app-icon.png", get(icon_handler))
        .route("/assets/brand/{name}", get(brand_svg_handler))
        .route("/assets/bg/{scene}", get(bg_handler))
        .route("/api/health", get(health_handler))
        .route("/api/state", get(get_state))
        .route("/api/params", post(update_params))
        .route("/api/preset/{id}", post(apply_preset))
        .route("/api/routing", post(update_routing))
        .route("/api/devices/refresh", post(refresh_devices))
        .route("/api/system/open-sound-settings", post(open_sound_settings))
        .route("/api/system/autostart", post(set_autostart))
        .route("/api/system/brand-mic", post(brand_virtual_mic))
        .route("/api/updater/status", get(updater_status))
        .route("/api/updater/check", post(updater_check))
        .route("/api/updater/install", post(updater_install))
        .route("/api/updater/config", post(updater_config))
        .route("/api/lyrics/search", get(search_lyrics))
        .route("/api/lyrics/auto-sync", post(auto_sync_lyrics_api))
        .route("/api/karaoke/search", get(search_karaoke_songs))
        .route("/api/karaoke/play-youtube", post(play_youtube_song))
        .route("/api/karaoke/model/prepare", post(prepare_neural_model))
        .route("/api/stage/login", post(stage_login_modal))
        .route("/api/stage/navigate", post(stage_navigate))
        .route("/api/stage/bounds", post(stage_bounds))
        .route("/api/stage/action", post(stage_action))
        .route("/api/window/show", post(window_show))
        .route("/api/window/hide", post(window_hide))
        .route("/api/app/quit", post(app_quit))
        .route("/api/voicelock/enroll", post(enroll_voicelock))
        .route("/api/voicelock/clear", post(clear_voicelock))
        .route("/api/karaoke/upload", post(upload_karaoke))
        .route("/api/karaoke/control", post(control_karaoke))
        .route("/api/record/start", post(start_record))
        .route("/api/record/stop", post(stop_record))
        .route("/api/fx/reset", post(reset_fx))
        .route("/api/feedback/clear", post(clear_feedback_notches))
        .route("/ws", get(ws_handler))
        // Allow uploading full FLAC/WAV karaoke songs up to 150 MB locally
        .layer(DefaultBodyLimit::max(150 * 1024 * 1024))
        .with_state(state)
}

async fn index_handler() -> Html<&'static str> {
    Html(UI_HTML)
}

async fn icon_handler() -> impl IntoResponse {
    (
        [
            (header::CONTENT_TYPE, "image/png"),
            (header::CACHE_CONTROL, "public, max-age=86400"),
        ],
        APP_ICON_PNG,
    )
}

async fn brand_svg_handler(AxumPath(name): AxumPath<String>) -> impl IntoResponse {
    let bytes: &'static [u8] = match name.as_str() {
        "logo-horizontal-dark.svg" => BRAND_LOGO_H_DARK,
        "logo-horizontal-light.svg" => BRAND_LOGO_H_LIGHT,
        "logo-stacked-dark.svg" => BRAND_LOGO_S_DARK,
        "logo-stacked-light.svg" => BRAND_LOGO_S_LIGHT,
        "symbol-champagne.svg" => BRAND_SYMBOL_GOLD,
        _ => return StatusCode::NOT_FOUND.into_response(),
    };
    (
        [
            (header::CONTENT_TYPE, "image/svg+xml; charset=utf-8"),
            (header::CACHE_CONTROL, "public, max-age=86400"),
        ],
        bytes,
    )
        .into_response()
}

async fn bg_handler(AxumPath(scene): AxumPath<String>) -> impl IntoResponse {
    let bytes: &'static [u8] = match scene.as_str() {
        "ai_voice.jpg" | "ai_voice" => BG_AI_VOICE,
        "meeting.jpg" | "meeting" => BG_MEETING,
        "karaoke_headphone.jpg" | "karaoke_headphone" => BG_KARAOKE_HEADPHONE,
        "karaoke_speaker.jpg" | "karaoke_speaker" => BG_KARAOKE_SPEAKER,
        _ => return StatusCode::NOT_FOUND.into_response(),
    };
    (
        [
            (header::CONTENT_TYPE, "image/jpeg"),
            (header::CACHE_CONTROL, "public, max-age=86400"),
        ],
        bytes,
    )
        .into_response()
}

async fn health_handler() -> impl IntoResponse {
    let prov = provenance_info(UI_HTML);
    Json(serde_json::json!({
        "ok": true,
        "app": "sonaire_ok",
        "product": prov.full_name,
        "author": prov.author,
        "version": prov.version,
        "seal": prov.seal_code,
        "verified": prov.verified,
    }))
}

async fn window_show(State(st): State<AppState>) -> impl IntoResponse {
    st.emit(AppControlCmd::ShowWindow);
    Json(serde_json::json!({ "ok": true, "app": "sonaire_ok" }))
}

async fn window_hide(State(st): State<AppState>) -> impl IntoResponse {
    st.emit(AppControlCmd::HideWindow);
    Json(serde_json::json!({ "ok": true }))
}

async fn app_quit(State(st): State<AppState>) -> impl IntoResponse {
    let st_bg = st.clone();
    tokio::spawn(async move {
        tokio::time::sleep(Duration::from_millis(80)).await;
        st_bg.emit(AppControlCmd::QuitApp);
    });
    Json(serde_json::json!({ "ok": true }))
}

#[cfg(target_os = "windows")]
pub fn is_autostart_enabled() -> bool {
    use std::os::windows::process::CommandExt;
    std::process::Command::new("reg")
        .args([
            "query",
            r"HKCU\Software\Microsoft\Windows\CurrentVersion\Run",
            "/v",
            "SONAIREbyBenniX",
        ])
        .creation_flags(0x08000000)
        .output()
        .map(|o| o.status.success())
        .unwrap_or(false)
}

#[cfg(not(target_os = "windows"))]
pub fn is_autostart_enabled() -> bool {
    false
}

#[cfg(target_os = "windows")]
pub fn set_autostart_enabled(enable: bool) -> anyhow::Result<()> {
    use std::os::windows::process::CommandExt;

    if enable {
        let cur = std::env::current_exe()?;
        let target = if cur
            .file_name()
            .and_then(|s| s.to_str())
            .map(|s| s.eq_ignore_ascii_case("SONAIRE.exe"))
            .unwrap_or(false)
        {
            cur
        } else if let Some(sib) = cur.parent().map(|d| d.join("SONAIRE.exe")) {
            if sib.is_file() { sib } else { cur }
        } else {
            cur
        };
        let cmd_val = format!("\"{}\" --minimized", target.display());
        let out = std::process::Command::new("reg")
            .args([
                "add",
                r"HKCU\Software\Microsoft\Windows\CurrentVersion\Run",
                "/v",
                "SONAIREbyBenniX",
                "/t",
                "REG_SZ",
                "/d",
                &cmd_val,
                "/f",
            ])
            .creation_flags(0x08000000)
            .output()?;
        if !out.status.success() {
            return Err(anyhow::anyhow!(
                "reg add failed: {}",
                String::from_utf8_lossy(&out.stderr)
            ));
        }
    } else {
        let _ = std::process::Command::new("reg")
            .args([
                "delete",
                r"HKCU\Software\Microsoft\Windows\CurrentVersion\Run",
                "/v",
                "SONAIREbyBenniX",
                "/f",
            ])
            .creation_flags(0x08000000)
            .output();
    }
    Ok(())
}

#[cfg(not(target_os = "windows"))]
pub fn set_autostart_enabled(_enable: bool) -> anyhow::Result<()> {
    Ok(())
}

async fn set_autostart(Json(req): Json<AutostartReq>) -> impl IntoResponse {
    match set_autostart_enabled(req.enabled) {
        Ok(()) => Json(serde_json::json!({ "ok": true, "enabled": is_autostart_enabled() })),
        Err(e) => Json(serde_json::json!({ "ok": false, "enabled": is_autostart_enabled(), "error": e.to_string() })),
    }
}

async fn open_sound_settings() -> impl IntoResponse {
    match open_os_sound_settings() {
        Ok(()) => Json(serde_json::json!({ "ok": true })),
        Err(e) => Json(serde_json::json!({ "ok": false, "error": e.to_string() })),
    }
}

async fn updater_status(State(st): State<AppState>) -> impl IntoResponse {
    let upd = st.rt.updater.read().unwrap().clone();
    Json(serde_json::json!({ "ok": true, "updater": upd }))
}

async fn updater_check(State(st): State<AppState>) -> impl IntoResponse {
    let lock = Arc::clone(&st.rt.updater);
    let upd = tokio::task::spawn_blocking(move || check_for_update_now(&lock))
        .await
        .unwrap_or_else(|_| st.rt.updater.read().unwrap().clone());
    st.emit(AppControlCmd::SyncTray);
    Json(serde_json::json!({ "ok": true, "updater": upd }))
}

async fn updater_install(State(st): State<AppState>) -> impl IntoResponse {
    let lock = Arc::clone(&st.rt.updater);
    let st_bg = st.clone();
    std::thread::spawn(move || {
        download_and_install_update(lock, move || {
            st_bg.emit(AppControlCmd::QuitApp);
        });
    });
    let upd = st.rt.updater.read().unwrap().clone();
    Json(serde_json::json!({ "ok": true, "updater": upd }))
}

async fn updater_config(
    State(st): State<AppState>,
    Json(req): Json<UpdaterConfig>,
) -> impl IntoResponse {
    let clean = UpdaterConfig {
        feed_url: req.feed_url.trim().to_string(),
        auto_check: req.auto_check,
    };
    if let Err(e) = save_updater_config(&clean) {
        return Json(serde_json::json!({ "ok": false, "error": e.to_string() }));
    }
    if let Ok(mut u) = st.rt.updater.write() {
        u.feed_url = clean.feed_url.clone();
        u.auto_check = clean.auto_check;
    }
    let upd = st.rt.updater.read().unwrap().clone();
    Json(serde_json::json!({ "ok": true, "updater": upd }))
}

async fn brand_virtual_mic(State(st): State<AppState>) -> impl IntoResponse {
    let res = tokio::task::spawn_blocking(|| apply_sonaire_mic_branding(true))
        .await
        .unwrap_or_else(|e| Err(anyhow::anyhow!(e)));
    match res {
        Ok(status) => {
            // Re-sync Bus A virtual mic name cleanly after rename
            let devs = enumerate_devices();
            let mut need_restart = false;
            {
                let mut r = st.rt.routing.write().unwrap();
                if let Some(vb) = devs.outputs.iter().find(|d| d.is_vb_cable) {
                    if r.virtual_mic_device.as_deref() != Some(vb.name.as_str()) {
                        r.virtual_mic_device = Some(vb.name.clone());
                        need_restart = true;
                    }
                }
            }
            if need_restart {
                let _ = st.rt.start_or_restart_audio();
            }
            let routing = st.rt.routing.read().unwrap().clone();
            Json(serde_json::json!({
                "ok": true,
                "mic_branding": status,
                "devices": devs,
                "routing": routing,
            }))
        }
        Err(e) => Json(serde_json::json!({
            "ok": false,
            "error": e.to_string(),
            "mic_branding": inspect_mic_branding(),
        })),
    }
}

async fn search_karaoke_songs(Query(q): Query<KaraokeSearchQuery>) -> impl IntoResponse {
    let query = q.q;
    let res = tokio::task::spawn_blocking(move || yt_search::search_youtube_tracks(&query))
        .await
        .unwrap_or_else(|e| Err(anyhow::anyhow!(e)));
    match res {
        Ok(items) => Json(serde_json::json!({ "ok": true, "items": items })),
        Err(e) => Json(serde_json::json!({ "ok": false, "items": [], "error": e.to_string() })),
    }
}

async fn play_youtube_song(
    State(st): State<AppState>,
    Json(req): Json<PlayYoutubeReq>,
) -> impl IntoResponse {
    let vid = req.video_id.trim().to_string();
    if vid.len() != 11 {
        return Json(serde_json::json!({ "ok": false, "error": "Mã bài hát YouTube không hợp lệ" }));
    }
    if let Some(hq) = req.hq_mode {
        st.rt.hq_sep_mode.store(hq, Ordering::Relaxed);
    }
    let title = req.title.unwrap_or_default();
    let artist = req.artist.unwrap_or_default();
    let thumb = req
        .thumbnail
        .unwrap_or_else(|| format!("https://i.ytimg.com/vi/{}/hqdefault.jpg", vid));

    if let Ok(mut meta) = st.rt.active_yt_meta.write() {
        *meta = (vid.clone(), title.clone(), artist.clone(), thumb.clone());
    }
    st.rt.clear_stage_audio();

    // Fast path: if this track was already cached locally (`.m4a` or `.wav`), destroy stage WebView & run pure Rust MDX-Net!
    if let Some(cached) = st.rt.find_cached_youtube_track(&vid) {
        st.emit(AppControlCmd::StageDestroy);
        let rt_bg = Arc::clone(&st.rt);
        let t_opt = if title.is_empty() { None } else { Some(title.clone()) };
        let a_opt = if artist.is_empty() { None } else { Some(artist.clone()) };
        let th_opt = Some(thumb.clone());
        let load_res = tokio::task::spawn_blocking(move || {
            rt_bg.load_karaoke_file_with_meta(&cached, t_opt, a_opt, th_opt, true, true)
        })
        .await
        .unwrap_or_else(|e| Err(anyhow::anyhow!(e)));
        if load_res.is_ok() {
            return Json(serde_json::json!({
                "ok": true,
                "mode": "cached_mdx",
                "video_id": vid,
            }));
        }
    }

    // Navigate ephemeral off-screen active WebView2 to regular YouTube watch page (supports 100% of MVs, PBN, Bolero & YTM!)
    // In-browser authenticated fetch downloads full audio with genuine PO Token (0% 403), then destroys WebView immediately!
    let watch_url = format!("https://www.youtube.com/watch?v={}&autoplay=1", vid);
    st.rt.set_stage_download_progress(0.05, "Đang kết nối luồng âm thanh YouTube...");
    if let Ok(mut ks) = st.rt.karaoke_status.write() {
        ks.separating = true;
        ks.separate_progress = 0.05;
        ks.track_name = title;
        ks.track_artist = artist;
        ks.track_thumbnail = thumb;
    }
    st.emit(AppControlCmd::StageNavigate(watch_url));
    st.emit(AppControlCmd::StageSetCapture(true));

    Json(serde_json::json!({
        "ok": true,
        "mode": "hidden_capture",
        "video_id": vid,
    }))
}

async fn prepare_neural_model(
    State(st): State<AppState>,
    Json(req): Json<ModelPrepareReq>,
) -> impl IntoResponse {
    let hq = req.hq_mode.unwrap_or(false);
    st.rt.hq_sep_mode.store(hq, Ordering::Relaxed);
    let kind = if hq {
        MdxModelKind::InstHq3
    } else {
        MdxModelKind::Kara2
    };
    let st_lock = Arc::clone(&st.rt.neural_status);
    std::thread::spawn(move || {
        let _ = ensure_model_downloaded(kind, Some(&st_lock));
    });
    let ns = st.rt.neural_status.read().unwrap().clone();
    Json(serde_json::json!({ "ok": true, "hq_mode": hq, "neural_status": ns }))
}

async fn stage_login_modal(
    State(st): State<AppState>,
    Json(req): Json<StageLoginReq>,
) -> impl IntoResponse {
    if !req.open {
        // Immediately destroy ephemeral stage WebView when closing login modal (cookies stay saved on disk!)
        st.emit(AppControlCmd::StageDestroy);
        return Json(serde_json::json!({ "ok": true, "open": false }));
    }
    let url = match req.platform.as_deref().unwrap_or("ytmusic") {
        "spotify" => "https://accounts.spotify.com/login?continue=https%3A%2F%2Fopen.spotify.com%2F",
        "youtube" => "https://www.youtube.com",
        _ => "https://music.youtube.com",
    };
    st.emit(AppControlCmd::StageNavigate(url.to_string()));
    st.emit(AppControlCmd::StageBounds {
        visible: true,
        x: req.x.unwrap_or(180.0),
        y: req.y.unwrap_or(120.0),
        width: req.width.unwrap_or(820.0),
        height: req.height.unwrap_or(560.0),
    });
    Json(serde_json::json!({ "ok": true, "open": true, "url": url }))
}

async fn search_lyrics(
    State(st): State<AppState>,
    Query(q): Query<LyricsQuery>,
) -> impl IntoResponse {
    let vocal_phrases = st.rt.vocal_phrases.read().map(|v| v.clone()).unwrap_or_default();
    let embedded_lyrics = st.rt.embedded_lyrics.read().map(|v| v.clone()).unwrap_or(None);
    let fallback_dur = st
        .rt
        .karaoke_status
        .read()
        .ok()
        .filter(|k| k.loaded && k.duration_secs > 10.0)
        .map(|k| k.duration_secs);
    let opts = lyrics::LyricsSearchOptions {
        raw_query: q.q,
        artist_hint: q.artist,
        video_id: q.video_id,
        duration_secs: q.duration.filter(|&d| d > 10.0).or(fallback_dur),
        embedded_lyrics,
        vocal_phrases,
    };
    let resp = tokio::task::spawn_blocking(move || lyrics::search_synced_lyrics_rich(&opts))
        .await
        .unwrap_or_else(|_| lyrics::LyricsResponse {
            ok: false,
            synced: false,
            auto_synced: false,
            track_name: String::new(),
            artist_name: String::new(),
            duration_secs: 0.0,
            source: "error".to_string(),
            lines: Vec::new(),
            plain_lyrics: String::new(),
        });
    Json(resp)
}

async fn auto_sync_lyrics_api(
    State(st): State<AppState>,
    Json(req): Json<LyricsAutoSyncReq>,
) -> impl IntoResponse {
    let vocal_phrases = st.rt.vocal_phrases.read().map(|v| v.clone()).unwrap_or_default();
    let dur = req.duration.filter(|&d| d > 10.0).unwrap_or_else(|| {
        st.rt
            .karaoke_status
            .read()
            .ok()
            .filter(|k| k.loaded && k.duration_secs > 10.0)
            .map(|k| k.duration_secs)
            .unwrap_or(240.0)
    });
    let title = req.title.unwrap_or_else(|| "Bài hát đang phát".to_string());
    let artist = req.artist.unwrap_or_default();
    let resp = lyrics::auto_sync_user_lyrics(&req.text, &title, &artist, dur, &vocal_phrases);
    Json(resp)
}

async fn stage_navigate(
    State(st): State<AppState>,
    Json(req): Json<StageNavReq>,
) -> impl IntoResponse {
    let url = if let Some(u) = req.url {
        u
    } else {
        let q_enc = req
            .query
            .as_deref()
            .unwrap_or("")
            .trim()
            .replace(' ', "+");
        match req.platform.as_deref().unwrap_or("ytmusic") {
            "youtube" => {
                if q_enc.is_empty() {
                    "https://www.youtube.com".to_string()
                } else {
                    format!("https://www.youtube.com/results?search_query={}", q_enc)
                }
            }
            "spotify" => {
                if q_enc.is_empty() {
                    "https://open.spotify.com".to_string()
                } else {
                    format!("https://open.spotify.com/search/{}", q_enc)
                }
            }
            _ => {
                if q_enc.is_empty() {
                    "https://music.youtube.com".to_string()
                } else {
                    format!("https://music.youtube.com/search?q={}", q_enc)
                }
            }
        }
    };
    st.rt.clear_stage_audio();
    st.emit(AppControlCmd::StageNavigate(url.clone()));
    Json(serde_json::json!({ "ok": true, "url": url }))
}

async fn stage_bounds(
    State(st): State<AppState>,
    Json(req): Json<StageBoundsReq>,
) -> impl IntoResponse {
    st.emit(AppControlCmd::StageBounds {
        visible: req.visible,
        x: req.x,
        y: req.y,
        width: req.width,
        height: req.height,
    });
    Json(serde_json::json!({ "ok": true }))
}

async fn stage_action(
    State(st): State<AppState>,
    Json(req): Json<StageActionReq>,
) -> impl IntoResponse {
    match req.action.as_str() {
        "back" => st.emit(AppControlCmd::StageEval("window.history.back()".to_string())),
        "reload" => st.emit(AppControlCmd::StageEval("window.location.reload()".to_string())),
        "play_pause" => st.emit(AppControlCmd::StageEval("window.__SONAIRE_PLAY_PAUSE__ && window.__SONAIRE_PLAY_PAUSE__()".to_string())),
        "seek" => {
            if let Some(sec) = req.value {
                st.emit(AppControlCmd::StageEval(format!(
                    "window.__SONAIRE_SEEK__ && window.__SONAIRE_SEEK__({})",
                    sec
                )));
            }
        }
        "capture_on" => st.emit(AppControlCmd::StageSetCapture(true)),
        "capture_off" => {
            st.rt.clear_stage_audio();
            st.emit(AppControlCmd::StageSetCapture(false));
        }
        _ => {}
    }
    Json(serde_json::json!({ "ok": true }))
}

async fn get_state(State(st): State<AppState>) -> impl IntoResponse {
    let rt = &st.rt;
    let params = rt.params.read().unwrap().clone();
    let eq_curve = VocalStrip::eq_curve_points(&params, 48_000.0);
    let routing = rt.routing.read().unwrap().clone();
    let devices = enumerate_devices();
    let karaoke = rt.karaoke_status.read().unwrap().clone();
    let enroll_status = rt.enroll_status.read().unwrap().clone();
    let last_recording = rt.last_recording_path.read().unwrap().clone();
    let compute_engines = vec![(
        "NATIVE".to_string(),
        "SONAIRE Core Rust SIMD 48 kHz (10 ms · 0% GPU)".to_string(),
    )];
    let (vdrv_name, vdrv_cmd) = recommended_virtual_driver();
    let presets: Vec<PresetItem> = SoundcardParams::preset_catalog()
        .into_iter()
        .map(|(id, name, desc)| PresetItem { id, name, desc })
        .collect();

    let prov = provenance_info(UI_HTML);
    let mic_branding = inspect_mic_branding();
    let updater = rt.updater.read().unwrap().clone();
    let neural_status = rt.neural_status.read().unwrap().clone();
    let hq_sep_mode = rt.hq_sep_mode.load(Ordering::Relaxed);
    let mut stage = rt.stage_telemetry.read().unwrap().clone();
    stage.ads_blocked_net = rt.ads_blocked_net.load(Ordering::Relaxed);

    Json(serde_json::json!({
        "version": prov.version,
        "provenance": prov,
        "mic_branding": mic_branding,
        "updater": updater,
        "neural_status": neural_status,
        "hq_sep_mode": hq_sep_mode,
        "stage": stage,
        "desktop_mode": st.control.is_some(),
        "autostart_enabled": is_autostart_enabled(),
        "params_rev": rt.params_rev.load(Ordering::Relaxed),
        "platform": current_platform(),
        "virtual_driver": { "name": vdrv_name, "install_hint": vdrv_cmd },
        "params": params,
        "eq_curve": eq_curve,
        "routing": routing,
        "devices": devices,
        "karaoke": karaoke,
        "enroll_status": enroll_status,
        "last_recording": last_recording,
        "ov_devices": compute_engines,
        "presets": presets,
    }))
}

async fn update_params(
    State(st): State<AppState>,
    Json(new_params): Json<SoundcardParams>,
) -> impl IntoResponse {
    let rt = &st.rt;
    let eq_curve = VocalStrip::eq_curve_points(&new_params, 48_000.0);
    {
        let mut p = rt.params.write().unwrap();
        *p = new_params.clone();
    }
    let rev = rt.bump_params_rev();
    st.emit(AppControlCmd::SyncTray);
    st.emit(AppControlCmd::StageSetCapture(
        new_params.vocal_filter_mode != VocalFilterMode::Off,
    ));
    if new_params.vocal_filter_mode == VocalFilterMode::Off {
        rt.clear_stage_audio();
    }
    Json(serde_json::json!({
        "ok": true,
        "params": new_params,
        "eq_curve": eq_curve,
        "params_rev": rev,
    }))
}

async fn apply_preset(
    State(st): State<AppState>,
    AxumPath(id): AxumPath<String>,
) -> impl IntoResponse {
    let rt = &st.rt;
    let cur = rt.params.read().unwrap().clone();
    let mut next = SoundcardParams::preset(&id);
    // Preserve user's music volume & key when switching vocal presets
    next.music_volume_db = cur.music_volume_db;
    next.music_key_semitones = cur.music_key_semitones;
    next.music_vocal_guide = cur.music_vocal_guide;
    next.vocal_filter_mode = cur.vocal_filter_mode;
    next.vocal_filter_sensitivity = cur.vocal_filter_sensitivity;
    let eq_curve = VocalStrip::eq_curve_points(&next, 48_000.0);
    {
        let mut p = rt.params.write().unwrap();
        *p = next.clone();
    }
    let rev = rt.bump_params_rev();
    st.emit(AppControlCmd::SyncTray);
    st.emit(AppControlCmd::StageSetCapture(
        next.vocal_filter_mode != VocalFilterMode::Off,
    ));
    if next.vocal_filter_mode == VocalFilterMode::Off {
        rt.clear_stage_audio();
    }
    Json(serde_json::json!({
        "ok": true,
        "params": next,
        "eq_curve": eq_curve,
        "params_rev": rev,
    }))
}

async fn update_routing(
    State(st): State<AppState>,
    Json(cfg): Json<RoutingConfig>,
) -> impl IntoResponse {
    let rt = &st.rt;
    {
        let mut r = rt.routing.write().unwrap();
        *r = cfg.clone();
    }
    match rt.start_or_restart_audio() {
        Ok(()) => (StatusCode::OK, Json(serde_json::json!({ "ok": true, "routing": cfg }))),
        Err(e) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(serde_json::json!({ "ok": false, "error": e.to_string() })),
        ),
    }
}

async fn refresh_devices(State(st): State<AppState>) -> impl IntoResponse {
    let rt = &st.rt;
    let devs = enumerate_devices();
    // Auto-attach VB-Cable if user just installed it!
    if devs.vb_cable_installed {
        let mut need_restart = false;
        {
            let mut r = rt.routing.write().unwrap();
            if r.virtual_mic_device.is_none() {
                if let Some(vb) = devs.outputs.iter().find(|d| d.is_vb_cable) {
                    r.virtual_mic_device = Some(vb.name.clone());
                    need_restart = true;
                }
            }
        }
        if need_restart {
            let _ = rt.start_or_restart_audio();
        }
    }
    let routing = rt.routing.read().unwrap().clone();
    Json(serde_json::json!({ "ok": true, "devices": devs, "routing": routing }))
}

async fn enroll_voicelock(State(st): State<AppState>) -> impl IntoResponse {
    st.rt.push_direct_cmd(AudioCommand::StartEnrollCapture);
    Json(serde_json::json!({ "ok": true }))
}

async fn clear_voicelock(State(st): State<AppState>) -> impl IntoResponse {
    let rt = &st.rt;
    rt.push_ai_cmd(AudioCommand::ClearVoiceLock);
    if let Ok(mut st_msg) = rt.enroll_status.write() {
        *st_msg = "Đã xóa mẫu giọng Voice Lock".into();
    }
    if let Ok(mut m) = rt.meters.write() {
        m.voice_lock_enrolled = false;
    }
    Json(serde_json::json!({ "ok": true }))
}

async fn upload_karaoke(
    State(st): State<AppState>,
    mut multipart: Multipart,
) -> impl IntoResponse {
    let rt = Arc::clone(&st.rt);
    let mut saved_path: Option<PathBuf> = None;
    let mut auto_separate = true;

    while let Ok(Some(field)) = multipart.next_field().await {
        let name = field.name().unwrap_or("").to_string();
        if name == "auto_separate" {
            if let Ok(txt) = field.text().await {
                auto_separate = txt == "true" || txt == "1";
            }
        } else if name == "file" {
            let fname = field
                .file_name()
                .map(|s| s.to_string())
                .unwrap_or_else(|| "song.mp3".to_string());
            let clean_name: String = fname
                .chars()
                .map(|c| if c.is_alphanumeric() || c == '.' || c == '-' || c == '_' || c == ' ' { c } else { '_' })
                .collect();
            let dir = std::env::var_os("LOCALAPPDATA")
                .map(|p| PathBuf::from(p).join("SONAIRE by BenniX").join("karaoke_cache"))
                .unwrap_or_else(|| rt.root_dir.join("karaoke_cache"));
            let _ = std::fs::create_dir_all(&dir);
            let dst = dir.join(clean_name);
            match field.bytes().await {
                Ok(bytes) => {
                    if let Err(e) = std::fs::write(&dst, &bytes) {
                        return (
                            StatusCode::INTERNAL_SERVER_ERROR,
                            Json(serde_json::json!({ "ok": false, "error": e.to_string() })),
                        );
                    }
                    saved_path = Some(dst);
                }
                Err(e) => {
                    return (
                        StatusCode::BAD_REQUEST,
                        Json(serde_json::json!({ "ok": false, "error": e.to_string() })),
                    );
                }
            }
        }
    }

    let Some(path) = saved_path else {
        return (
            StatusCode::BAD_REQUEST,
            Json(serde_json::json!({ "ok": false, "error": "Chưa chọn file nhạc (MP3/WAV/FLAC/OGG)" })),
        );
    };

    let rt_bg = Arc::clone(&rt);
    let res = tokio::task::spawn_blocking(move || rt_bg.load_karaoke_file(&path, auto_separate))
        .await
        .unwrap_or_else(|e| Err(anyhow::anyhow!(e)));

    match res {
        Ok(track_name) => (
            StatusCode::OK,
            Json(serde_json::json!({ "ok": true, "track_name": track_name })),
        ),
        Err(e) => (
            StatusCode::BAD_REQUEST,
            Json(serde_json::json!({ "ok": false, "error": e.to_string() })),
        ),
    }
}

async fn control_karaoke(
    State(st): State<AppState>,
    Json(req): Json<KaraokeControlReq>,
) -> impl IntoResponse {
    let rt = &st.rt;
    match req.action.as_str() {
        "play" => rt.push_direct_cmd(AudioCommand::KaraokePlay(true)),
        "pause" => rt.push_direct_cmd(AudioCommand::KaraokePlay(false)),
        "seek" => {
            if let Some(sec) = req.position_secs {
                rt.push_direct_cmd(AudioCommand::KaraokeSeek(sec));
            }
        }
        _ => {}
    }
    Json(serde_json::json!({ "ok": true }))
}

async fn start_record(State(st): State<AppState>) -> impl IntoResponse {
    let p = st.rt.start_recording_now();
    Json(serde_json::json!({ "ok": true, "path": p.display().to_string() }))
}

async fn stop_record(State(st): State<AppState>) -> impl IntoResponse {
    st.rt.push_ai_cmd(AudioCommand::StopRecording);
    let last = st.rt.last_recording_path.read().unwrap().clone();
    Json(serde_json::json!({ "ok": true, "path": last }))
}

async fn reset_fx(State(st): State<AppState>) -> impl IntoResponse {
    st.rt.push_direct_cmd(AudioCommand::ResetFx);
    st.rt.push_ai_cmd(AudioCommand::ResetFx);
    Json(serde_json::json!({ "ok": true }))
}

async fn clear_feedback_notches(State(st): State<AppState>) -> impl IntoResponse {
    st.rt.push_direct_cmd(AudioCommand::ClearFeedbackNotches);
    st.rt.push_ai_cmd(AudioCommand::ClearFeedbackNotches);
    Json(serde_json::json!({ "ok": true }))
}

async fn ws_handler(
    ws: WebSocketUpgrade,
    State(st): State<AppState>,
) -> impl IntoResponse {
    let rt = Arc::clone(&st.rt);
    ws.on_upgrade(move |socket| handle_ws(socket, rt))
}

struct WsClientGuard(Arc<SoundcardRuntime>);
impl Drop for WsClientGuard {
    fn drop(&mut self) {
        self.0.active_ws_clients.fetch_sub(1, Ordering::Relaxed);
    }
}

async fn handle_ws(mut socket: WebSocket, rt: Arc<SoundcardRuntime>) {
    rt.active_ws_clients.fetch_add(1, Ordering::Relaxed);
    let _guard = WsClientGuard(Arc::clone(&rt));
    let mut tick = interval(Duration::from_millis(50)); // 20 fps crisp meters, 33% less CPU/GPU churn!
    loop {
        tokio::select! {
            _ = tick.tick() => {
                let payload = {
                    let meters = rt.meters.read().unwrap().clone();
                    let karaoke = rt.karaoke_status.read().unwrap().clone();
                    let enroll = rt.enroll_status.read().unwrap().clone();
                    let last_rec = rt.last_recording_path.read().unwrap().clone();
                    let params_rev = rt.params_rev.load(Ordering::Relaxed);
                    let updater = rt.updater.read().unwrap().clone();
                    let neural_status = rt.neural_status.read().unwrap().clone();
                    let mut stage = rt.stage_telemetry.read().unwrap().clone();
                    stage.ads_blocked_net = rt.ads_blocked_net.load(Ordering::Relaxed);
                    serde_json::json!({
                        "meters": meters,
                        "karaoke": karaoke,
                        "stage": stage,
                        "updater": updater,
                        "neural_status": neural_status,
                        "enroll_status": enroll,
                        "last_recording": last_rec,
                        "params_rev": params_rev,
                    }).to_string()
                };
                if socket.send(Message::Text(payload.into())).await.is_err() {
                    break;
                }
            }
            msg = socket.next() => {
                match msg {
                    Some(Ok(Message::Close(_))) | None => break,
                    _ => {}
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn embedded_ui_passes_bennix_provenance_check() {
        let prov = provenance_info(UI_HTML);
        assert!(
            prov.verified,
            "Embedded ui.html must pass BenniX provenance verification!"
        );
        assert!(prov.seal_code.starts_with("BNX-"));
    }
}
