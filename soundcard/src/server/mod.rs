//! Axum HTTP + 20fps WebSocket Soundcard & Instant Studio KTV Cinema Server (v4.0.0).

pub mod autokey;
pub mod lyrics;
pub mod stage_bridge;
pub mod yt_search;

use std::io::{Read, Seek, SeekFrom};
use std::path::PathBuf;
use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use axum::body::Body;
use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
use axum::extract::{DefaultBodyLimit, Multipart, Path as AxumPath, Query, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{Html, IntoResponse, Json, Response};
use axum::routing::{get, post};
use axum::Router;
use futures_util::StreamExt;
use serde::{Deserialize, Serialize};
use tokio::time::interval;

use crate::dsp::{SoundcardParams, VocalStrip};
use crate::engine::audio_io::{
    AudioCommand, RoutingConfig, SoundcardRuntime, StageTelemetry, current_platform,
    enumerate_devices, open_os_sound_settings, recommended_virtual_driver,
};
use crate::provenance::provenance_info;
use crate::system::mic_brand::{apply_sonaire_mic_branding, inspect_mic_branding};
use crate::system::updater::{
    UpdaterConfig, check_for_update_now, download_and_install_update, save_updater_config,
};
use yt_search::KaraokeFilter;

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
    StageEval(String),
    StageDestroy,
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
    tone: Option<String>,
    style: Option<String>,
    guide: Option<String>,
}

#[derive(Deserialize)]
struct LyricsSearchQuery {
    q: String,
    raw_query: Option<String>,
    duration: Option<f32>,
}

#[derive(Deserialize)]
struct AutoKeyDetectQuery {
    q: String,
    raw_query: Option<String>,
}

#[derive(Deserialize, Default)]
struct AutoKeyListenReq {
    duration_secs: Option<f32>,
}

#[derive(Deserialize)]
struct PlayYoutubeReq {
    video_id: String,
    title: Option<String>,
    artist: Option<String>,
    key_semitones: Option<f32>,
    tempo_rate: Option<f32>,
    volume: Option<f32>,
}

#[derive(Deserialize)]
struct StageLoginReq {
    open: bool,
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
    action: String, // "play" | "pause" | "seek" | "unload"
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
        .route("/api/karaoke/search", get(search_karaoke_songs))
        .route("/api/lyrics/search", get(search_lyrics_api))
        .route("/api/autokey/detect", get(detect_autokey_api))
        .route("/api/autokey/listen", post(listen_autokey_api))
        .route("/api/karaoke/play-youtube", post(play_youtube_song))
        .route("/api/karaoke/upload", post(upload_karaoke_media))
        .route("/api/karaoke/local-media", get(stream_local_media))
        .route("/api/karaoke/control", post(control_karaoke))
        .route("/api/stage/login", post(stage_login_modal))
        .route("/api/stage/bounds", post(stage_bounds))
        .route("/api/stage/action", post(stage_action))
        .route("/api/window/show", post(window_show))
        .route("/api/window/hide", post(window_hide))
        .route("/api/app/quit", post(app_quit))
        .route("/api/voicelock/enroll", post(enroll_voicelock))
        .route("/api/voicelock/clear", post(clear_voicelock))
        .route("/api/record/start", post(start_record))
        .route("/api/record/stop", post(stop_record))
        .route("/api/recordings", get(list_recordings))
        .route("/api/recordings/stream/{name}", get(stream_recording))
        .route("/api/recordings/open-folder", post(open_recordings_folder))
        .route("/api/recordings/rename", post(rename_recording))
        .route("/api/recordings/delete", post(delete_recording))
        .route("/api/fx/reset", post(reset_fx))
        .route("/api/feedback/clear", post(clear_feedback_notches))
        .route("/ws", get(ws_handler))
        // Support uploading full HD local Karaoke videos (.mp4/.mkv/.webm) or FLAC beats up to 1 GB!
        .layer(DefaultBodyLimit::max(1024 * 1024 * 1024))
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
    let filter = KaraokeFilter {
        tone: q.tone.unwrap_or_else(|| "all".to_string()),
        style: q.style.unwrap_or_else(|| "beat_chuan".to_string()),
        guide: q.guide.unwrap_or_else(|| "beat".to_string()),
    };
    let res = tokio::task::spawn_blocking(move || yt_search::search_karaoke_tracks(&query, &filter))
        .await
        .unwrap_or_else(|e| Err(anyhow::anyhow!(e)));
    match res {
        Ok((effective_query, items)) => Json(serde_json::json!({
            "ok": true,
            "effective_query": effective_query,
            "items": items
        })),
        Err(e) => Json(serde_json::json!({
            "ok": false,
            "items": [],
            "error": e.to_string()
        })),
    }
}

async fn search_lyrics_api(Query(q): Query<LyricsSearchQuery>) -> impl IntoResponse {
    let title = q.q;
    let raw_q = q.raw_query;
    let dur = q.duration.unwrap_or(0.0);
    let resp = tokio::task::spawn_blocking(move || {
        lyrics::search_synced_lyrics(&title, raw_q.as_deref(), dur)
    })
    .await
    .unwrap_or_else(|_| lyrics::LyricsResponse {
        ok: false,
        synced: false,
        track_name: String::new(),
        artist_name: String::new(),
        duration_secs: dur,
        source: "Lỗi tìm lời".to_string(),
        lines: Vec::new(),
    });
    Json(resp)
}

async fn detect_autokey_api(Query(q): Query<AutoKeyDetectQuery>) -> impl IntoResponse {
    let title = q.q;
    let raw_q = q.raw_query;
    let resp = tokio::task::spawn_blocking(move || {
        autokey::detect_song_key_sequential(&title, raw_q.as_deref())
    })
    .await
    .unwrap_or_else(|_| {
        crate::dsp::key_detect::DetectedKeyResult::chromatic_fallback("Lỗi dò tone tự động")
    });
    Json(resp)
}

async fn listen_autokey_api(
    State(st): State<AppState>,
    req: Option<Json<AutoKeyListenReq>>,
) -> impl IntoResponse {
    let dur = req.and_then(|r| r.duration_secs).unwrap_or(4.0);
    let pref_render = st
        .rt
        .routing
        .read()
        .ok()
        .and_then(|r| r.monitor_device.clone());
    let resp = tokio::task::spawn_blocking(move || {
        autokey::listen_live_beat_key(pref_render.as_deref(), dur)
    })
    .await
    .unwrap_or_else(|_| {
        crate::dsp::key_detect::DetectedKeyResult::chromatic_fallback("Lỗi nghe beat trực tiếp")
    });
    Json(resp)
}

async fn play_youtube_song(
    State(st): State<AppState>,
    Json(req): Json<PlayYoutubeReq>,
) -> impl IntoResponse {
    let vid = req.video_id.trim().to_string();
    if vid.len() != 11 {
        return Json(serde_json::json!({ "ok": false, "error": "Mã video YouTube không hợp lệ" }));
    }

    // Unload any local audio beat / local video cleanly first
    st.rt.unload_karaoke();
    if let Ok(mut lp) = st.rt.local_media_path.write() {
        *lp = None;
    }

    let key = req.key_semitones.unwrap_or(0.0).clamp(-6.0, 6.0);
    let tempo = req.tempo_rate.unwrap_or(1.0).clamp(0.75, 1.25);
    let vol = req.volume.unwrap_or(0.90).clamp(0.0, 1.0);
    let title = req.title.unwrap_or_default();
    let artist = req.artist.unwrap_or_default();

    if let Ok(mut t) = st.rt.stage_telemetry.write() {
        *t = StageTelemetry {
            platform: "youtube".to_string(),
            video_id: vid.clone(),
            title,
            artist,
            current_time: 0.0,
            duration: 0.0,
            paused: false,
            ended: false,
            key_semitones: key,
            tempo_rate: tempo,
            volume: vol,
            logged_in: t.logged_in,
            ads_blocked_script: t.ads_blocked_script,
            ads_blocked_net: st.rt.ads_blocked_net.load(Ordering::Relaxed),
        };
    }

    let watch_url = format!("https://www.youtube.com/watch?v={}&autoplay=1", vid);
    st.emit(AppControlCmd::StageNavigate(watch_url));
    st.emit(AppControlCmd::StageEval(format!(
        "if(window.__SONAIRE_SET_CINEMA__) window.__SONAIRE_SET_CINEMA__(true); \
         if(window.__SONAIRE_SET_KEY__) window.__SONAIRE_SET_KEY__({}); \
         if(window.__SONAIRE_SET_TEMPO__) window.__SONAIRE_SET_TEMPO__({}); \
         if(window.__SONAIRE_SET_VOLUME__) window.__SONAIRE_SET_VOLUME__({});",
        key, tempo, vol
    )));

    Json(serde_json::json!({
        "ok": true,
        "mode": "youtube_cinema",
        "video_id": vid,
    }))
}

async fn stage_login_modal(
    State(st): State<AppState>,
    Json(req): Json<StageLoginReq>,
) -> impl IntoResponse {
    if !req.open {
        let active_vid = st
            .rt
            .stage_telemetry
            .read()
            .map(|t| (t.platform.clone(), t.video_id.clone()))
            .unwrap_or_default();
        if active_vid.0 == "youtube" && active_vid.1.len() == 11 {
            // Restore Cinema Mode seamlessly back to the active song!
            let watch_url = format!("https://www.youtube.com/watch?v={}&autoplay=1", active_vid.1);
            st.emit(AppControlCmd::StageEval(
                "window.__SONAIRE_SET_CINEMA__ && window.__SONAIRE_SET_CINEMA__(true);".to_string(),
            ));
            st.emit(AppControlCmd::StageNavigate(watch_url));
        } else {
            st.emit(AppControlCmd::StageDestroy);
        }
        return Json(serde_json::json!({ "ok": true, "open": false }));
    }

    // Open full standard YouTube login view inside the Login Modal
    st.emit(AppControlCmd::StageEval(
        "window.__SONAIRE_SET_CINEMA__ && window.__SONAIRE_SET_CINEMA__(false);".to_string(),
    ));
    st.emit(AppControlCmd::StageNavigate("https://www.youtube.com".to_string()));
    st.emit(AppControlCmd::StageBounds {
        visible: true,
        x: req.x.unwrap_or(180.0),
        y: req.y.unwrap_or(120.0),
        width: req.width.unwrap_or(820.0),
        height: req.height.unwrap_or(560.0),
    });
    Json(serde_json::json!({ "ok": true, "open": true }))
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
        "play_pause" => st.emit(AppControlCmd::StageEval(
            "window.__SONAIRE_PLAY_PAUSE__ && window.__SONAIRE_PLAY_PAUSE__()".to_string(),
        )),
        "play" => st.emit(AppControlCmd::StageEval(
            "window.__SONAIRE_PLAY__ && window.__SONAIRE_PLAY__()".to_string(),
        )),
        "pause" => st.emit(AppControlCmd::StageEval(
            "window.__SONAIRE_PAUSE__ && window.__SONAIRE_PAUSE__()".to_string(),
        )),
        "seek" => {
            if let Some(sec) = req.value {
                st.emit(AppControlCmd::StageEval(format!(
                    "window.__SONAIRE_SEEK__ && window.__SONAIRE_SEEK__({})",
                    sec
                )));
            }
        }
        "volume" => {
            if let Some(v) = req.value {
                let vc = v.clamp(0.0, 1.0);
                if let Ok(mut t) = st.rt.stage_telemetry.write() {
                    t.volume = vc;
                }
                st.emit(AppControlCmd::StageEval(format!(
                    "window.__SONAIRE_SET_VOLUME__ && window.__SONAIRE_SET_VOLUME__({})",
                    vc
                )));
            }
        }
        "key" => {
            if let Some(k) = req.value {
                let kc = k.clamp(-6.0, 6.0);
                if let Ok(mut t) = st.rt.stage_telemetry.write() {
                    t.key_semitones = kc;
                }
                st.emit(AppControlCmd::StageEval(format!(
                    "window.__SONAIRE_SET_KEY__ && window.__SONAIRE_SET_KEY__({})",
                    kc
                )));
            }
        }
        "tempo" => {
            if let Some(r) = req.value {
                let rc = r.clamp(0.75, 1.25);
                if let Ok(mut t) = st.rt.stage_telemetry.write() {
                    t.tempo_rate = rc;
                }
                st.emit(AppControlCmd::StageEval(format!(
                    "window.__SONAIRE_SET_TEMPO__ && window.__SONAIRE_SET_TEMPO__({})",
                    rc
                )));
            }
        }
        "cinema_on" => st.emit(AppControlCmd::StageEval(
            "window.__SONAIRE_SET_CINEMA__ && window.__SONAIRE_SET_CINEMA__(true)".to_string(),
        )),
        "cinema_off" => st.emit(AppControlCmd::StageEval(
            "window.__SONAIRE_SET_CINEMA__ && window.__SONAIRE_SET_CINEMA__(false)".to_string(),
        )),
        "stop" => st.emit(AppControlCmd::StageEval(
            "window.__SONAIRE_STOP__ && window.__SONAIRE_STOP__()".to_string(),
        )),
        "destroy" => {
            st.emit(AppControlCmd::StageDestroy);
            if let Ok(mut t) = st.rt.stage_telemetry.write() {
                t.platform = "idle".to_string();
                t.video_id.clear();
                t.paused = true;
            }
        }
        _ => {}
    }
    Json(serde_json::json!({ "ok": true }))
}

async fn upload_karaoke_media(
    State(st): State<AppState>,
    mut multipart: Multipart,
) -> impl IntoResponse {
    let rt = Arc::clone(&st.rt);
    let mut saved_path: Option<PathBuf> = None;
    let mut display_name = String::new();

    while let Ok(Some(mut field)) = multipart.next_field().await {
        if field.name() != Some("file") {
            continue;
        }
        let fname = field
            .file_name()
            .map(|s| s.to_string())
            .unwrap_or_else(|| "karaoke_media.mp4".to_string());
        display_name = fname.clone();
        let ext_lower = PathBuf::from(&fname)
            .extension()
            .and_then(|e| e.to_str())
            .unwrap_or("mp3")
            .to_lowercase();
        let ts = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_millis())
            .unwrap_or(0);
        let dir = rt.local_media_dir();
        let dst = dir.join(format!("media_{}.{}", ts, ext_lower));

        // Stream chunks directly to disk so even 500 MB HD .mp4 Karaoke videos use ~2 MB RAM!
        let mut f = match std::fs::File::create(&dst) {
            Ok(f) => f,
            Err(e) => {
                return (
                    StatusCode::INTERNAL_SERVER_ERROR,
                    Json(serde_json::json!({ "ok": false, "error": e.to_string() })),
                );
            }
        };
        use std::io::Write;
        while let Ok(Some(chunk)) = field.chunk().await {
            if let Err(e) = f.write_all(&chunk) {
                let _ = std::fs::remove_file(&dst);
                return (
                    StatusCode::INTERNAL_SERVER_ERROR,
                    Json(serde_json::json!({ "ok": false, "error": e.to_string() })),
                );
            }
        }
        saved_path = Some(dst);
        break;
    }

    let Some(path) = saved_path else {
        return (
            StatusCode::BAD_REQUEST,
            Json(serde_json::json!({ "ok": false, "error": "Chưa chọn file Video (MP4/MKV/WEBM) hoặc Beat (MP3/WAV/FLAC)" })),
        );
    };

    // Destroy YouTube WebView immediately -> 0% Chromium overhead while playing local files!
    st.emit(AppControlCmd::StageDestroy);

    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_lowercase();
    let is_video = matches!(ext.as_str(), "mp4" | "webm" | "mkv" | "mov" | "m4v");

    if is_video {
        rt.unload_karaoke();
        // Clean up any previous cached local video so disk space stays tidy
        let old_path = {
            let mut guard = rt.local_media_path.write().unwrap();
            guard.replace(path.clone())
        };
        if let Some(old) = old_path {
            if old != path {
                let _ = std::fs::remove_file(old);
            }
        }
        let ts = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_millis())
            .unwrap_or(0);
        if let Ok(mut t) = rt.stage_telemetry.write() {
            t.platform = "local_video".to_string();
            t.video_id.clear();
            t.title = display_name.clone();
            t.artist = "Video Karaoke trên máy".to_string();
            t.paused = false;
            t.ended = false;
        }
        return (
            StatusCode::OK,
            Json(serde_json::json!({
                "ok": true,
                "media_kind": "video",
                "track_name": display_name,
                "stream_url": format!("/api/karaoke/local-media?t={}", ts),
            })),
        );
    }

    // Pure Audio Beat (MP3/WAV/FLAC/OGG/M4A) -> load into SONAIRE Dual-Bus Rust DSP!
    if let Ok(mut lp) = rt.local_media_path.write() {
        *lp = None;
    }
    let rt_bg = Arc::clone(&rt);
    let p_clone = path.clone();
    let res = tokio::task::spawn_blocking(move || rt_bg.load_karaoke_file(&p_clone))
        .await
        .unwrap_or_else(|e| Err(anyhow::anyhow!(e)));

    match res {
        Ok((_, detected_key)) => {
            if let Ok(mut t) = rt.stage_telemetry.write() {
                t.platform = "local_audio".to_string();
                t.video_id.clear();
                t.title = display_name.clone();
                t.artist = "Beat nhạc trên máy".to_string();
                t.paused = false;
                t.ended = false;
            }
            (
                StatusCode::OK,
                Json(serde_json::json!({
                    "ok": true,
                    "media_kind": "audio",
                    "track_name": display_name,
                    "detected_key": detected_key,
                })),
            )
        }
        Err(e) => (
            StatusCode::BAD_REQUEST,
            Json(serde_json::json!({ "ok": false, "error": e.to_string() })),
        ),
    }
}

/// HTTP Range-capable local HD video streamer (206 Partial Content for instant seeking!).
async fn stream_local_media(
    State(st): State<AppState>,
    headers: HeaderMap,
) -> Response {
    let path_opt = st.rt.local_media_path.read().unwrap().clone();
    let Some(path) = path_opt else {
        return StatusCode::NOT_FOUND.into_response();
    };
    let Ok(meta) = std::fs::metadata(&path) else {
        return StatusCode::NOT_FOUND.into_response();
    };
    let file_size = meta.len();
    if file_size == 0 {
        return StatusCode::NOT_FOUND.into_response();
    }

    let mime = match path
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_lowercase()
        .as_str()
    {
        "webm" => "video/webm",
        "mkv" => "video/x-matroska",
        "mov" => "video/quicktime",
        _ => "video/mp4",
    };

    let range_hdr = headers
        .get(header::RANGE)
        .and_then(|v| v.to_str().ok())
        .map(|s| s.to_string());

    let (start, end, is_partial) = if let Some(ref rh) = range_hdr {
        if let Some(spec) = rh.strip_prefix("bytes=") {
            let mut parts = spec.split('-');
            let s = parts.next().and_then(|x| x.parse::<u64>().ok()).unwrap_or(0);
            let e_req = parts.next().and_then(|x| x.parse::<u64>().ok());
            // Cap single range chunk to 4 MB so seeking stays instantaneous & memory stays flat!
            let max_chunk = (s + 4 * 1024 * 1024 - 1).min(file_size - 1);
            let e = e_req.map(|v| v.min(file_size - 1)).unwrap_or(max_chunk);
            if s >= file_size || s > e {
                return StatusCode::RANGE_NOT_SATISFIABLE.into_response();
            }
            (s, e, true)
        } else {
            (0, (4 * 1024 * 1024 - 1).min(file_size - 1), false)
        }
    } else {
        (0, (4 * 1024 * 1024 - 1).min(file_size - 1), file_size > 4 * 1024 * 1024)
    };

    let len = (end - start + 1) as usize;
    let p_read = path.clone();
    let bytes = tokio::task::spawn_blocking(move || -> std::io::Result<Vec<u8>> {
        let mut f = std::fs::File::open(&p_read)?;
        f.seek(SeekFrom::Start(start))?;
        let mut buf = vec![0u8; len];
        let mut read_total = 0usize;
        while read_total < len {
            let n = f.read(&mut buf[read_total..])?;
            if n == 0 {
                break;
            }
            read_total += n;
        }
        buf.truncate(read_total);
        Ok(buf)
    })
    .await;

    let Ok(Ok(buf)) = bytes else {
        return StatusCode::INTERNAL_SERVER_ERROR.into_response();
    };
    let actual_end = start + buf.len().saturating_sub(1) as u64;

    if is_partial {
        Response::builder()
            .status(StatusCode::PARTIAL_CONTENT)
            .header(header::CONTENT_TYPE, mime)
            .header(header::ACCEPT_RANGES, "bytes")
            .header(header::CONTENT_LENGTH, buf.len())
            .header(
                header::CONTENT_RANGE,
                format!("bytes {}-{}/{}", start, actual_end, file_size),
            )
            .header(header::CACHE_CONTROL, "no-store")
            .body(Body::from(buf))
            .unwrap_or_else(|_| StatusCode::INTERNAL_SERVER_ERROR.into_response())
    } else {
        Response::builder()
            .status(StatusCode::OK)
            .header(header::CONTENT_TYPE, mime)
            .header(header::ACCEPT_RANGES, "bytes")
            .header(header::CONTENT_LENGTH, buf.len())
            .header(header::CACHE_CONTROL, "no-store")
            .body(Body::from(buf))
            .unwrap_or_else(|_| StatusCode::INTERNAL_SERVER_ERROR.into_response())
    }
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
    let mut stage = rt.stage_telemetry.read().unwrap().clone();
    stage.ads_blocked_net = rt.ads_blocked_net.load(Ordering::Relaxed);

    Json(serde_json::json!({
        "version": prov.version,
        "provenance": prov,
        "mic_branding": mic_branding,
        "updater": updater,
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
    // Preserve user's music volume, key & tempo when switching vocal presets
    next.music_volume_db = cur.music_volume_db;
    next.music_key_semitones = cur.music_key_semitones;
    next.music_tempo_rate = cur.music_tempo_rate;
    let eq_curve = VocalStrip::eq_curve_points(&next, 48_000.0);
    {
        let mut p = rt.params.write().unwrap();
        *p = next.clone();
    }
    let rev = rt.bump_params_rev();
    st.emit(AppControlCmd::SyncTray);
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
        "unload" => rt.unload_karaoke(),
        _ => {}
    }
    Json(serde_json::json!({ "ok": true }))
}

async fn start_record(State(st): State<AppState>) -> impl IntoResponse {
    let p = st.rt.start_recording_now();
    let fname = p
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("")
        .to_string();
    Json(serde_json::json!({
        "ok": true,
        "path": p.display().to_string(),
        "filename": fname,
        "dir": st.rt.recordings_dir.display().to_string(),
    }))
}

async fn stop_record(State(st): State<AppState>) -> impl IntoResponse {
    st.rt.push_ai_cmd(AudioCommand::StopRecording);
    // Allow `sonaire-core-worker` (~10 ms hop) to flush & finalize WAV RIFF header cleanly before client plays it!
    tokio::time::sleep(Duration::from_millis(120)).await;
    let last = st.rt.last_recording_path.read().unwrap().clone();
    let filename = last
        .as_deref()
        .and_then(|p| std::path::Path::new(p).file_name())
        .and_then(|s| s.to_str())
        .map(|s| s.to_string());
    Json(serde_json::json!({
        "ok": true,
        "path": last,
        "filename": filename,
        "dir": st.rt.recordings_dir.display().to_string(),
    }))
}

/// Strictly validate a recording filename to prevent path traversal (`..`, `/`, `\`, `:`).
pub fn is_safe_recording_filename(name: &str) -> bool {
    let trimmed = name.trim();
    if trimmed.is_empty() || trimmed.len() > 180 {
        return false;
    }
    if trimmed.contains("..")
        || trimmed.contains('/')
        || trimmed.contains('\\')
        || trimmed.contains(':')
        || trimmed.contains('\0')
        || trimmed.starts_with('.')
    {
        return false;
    }
    trimmed.to_lowercase().ends_with(".wav")
}

#[derive(Deserialize)]
struct OpenFolderReq {
    filename: Option<String>,
}

#[derive(Deserialize)]
struct DeleteRecordingReq {
    filename: String,
}

#[derive(Deserialize)]
struct RenameRecordingReq {
    old_name: String,
    new_name: String,
}

#[derive(Deserialize)]
struct StreamRecordingQuery {
    download: Option<u8>,
}

#[derive(Serialize)]
struct RecordingEntry {
    filename: String,
    size_bytes: u64,
    duration_secs: f32,
    modified_epoch: u64,
    url: String,
}

async fn list_recordings(State(st): State<AppState>) -> impl IntoResponse {
    let dir = st.rt.recordings_dir.clone();
    let dir_str = dir.display().to_string();
    let items = tokio::task::spawn_blocking(move || {
        let mut list = Vec::<RecordingEntry>::new();
        let Ok(entries) = std::fs::read_dir(&dir) else {
            return list;
        };
        for ent in entries.flatten() {
            let path = ent.path();
            if !path.is_file() {
                continue;
            }
            let Some(fname) = path.file_name().and_then(|s| s.to_str()) else {
                continue;
            };
            if !is_safe_recording_filename(fname) {
                continue;
            }
            let Ok(meta) = ent.metadata() else {
                continue;
            };
            let size_bytes = meta.len();
            // 48 kHz * 2 ch * 16-bit PCM = 192,000 bytes/sec (minus 44-byte WAV header)
            let data_bytes = size_bytes.saturating_sub(44);
            let duration_secs = ((data_bytes as f64 / 192_000.0) * 10.0).round() as f32 / 10.0;
            let modified_epoch = meta
                .modified()
                .ok()
                .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                .map(|d| d.as_secs())
                .unwrap_or(0);
            list.push(RecordingEntry {
                url: format!("/api/recordings/stream/{}", fname),
                filename: fname.to_string(),
                size_bytes,
                duration_secs,
                modified_epoch,
            });
        }
        list.sort_by(|a, b| b.modified_epoch.cmp(&a.modified_epoch));
        list
    })
    .await
    .unwrap_or_default();

    Json(serde_json::json!({
        "ok": true,
        "dir": dir_str,
        "items": items,
    }))
}

async fn stream_recording(
    State(st): State<AppState>,
    AxumPath(name): AxumPath<String>,
    Query(q): Query<StreamRecordingQuery>,
    headers: HeaderMap,
) -> Response {
    if !is_safe_recording_filename(&name) {
        return StatusCode::BAD_REQUEST.into_response();
    }
    let path = st.rt.recordings_dir.join(&name);
    let Ok(meta) = std::fs::metadata(&path) else {
        return StatusCode::NOT_FOUND.into_response();
    };
    let file_size = meta.len();
    if file_size == 0 {
        return StatusCode::NOT_FOUND.into_response();
    }

    let range_hdr = headers
        .get(header::RANGE)
        .and_then(|v| v.to_str().ok())
        .map(|s| s.to_string());

    let (start, end, is_partial) = if let Some(ref rh) = range_hdr {
        if let Some(spec) = rh.strip_prefix("bytes=") {
            let mut parts = spec.split('-');
            let s = parts.next().and_then(|x| x.parse::<u64>().ok()).unwrap_or(0);
            let e_req = parts.next().and_then(|x| x.parse::<u64>().ok());
            let max_chunk = (s + 4 * 1024 * 1024 - 1).min(file_size - 1);
            let e = e_req.map(|v| v.min(file_size - 1)).unwrap_or(max_chunk);
            if s >= file_size || s > e {
                return StatusCode::RANGE_NOT_SATISFIABLE.into_response();
            }
            (s, e, true)
        } else {
            (0, file_size - 1, false)
        }
    } else if q.download == Some(1) {
        (0, file_size - 1, false)
    } else {
        let cap = (4 * 1024 * 1024 - 1).min(file_size - 1);
        (0, cap, file_size > 4 * 1024 * 1024)
    };

    let len = (end - start + 1) as usize;
    let p_read = path.clone();
    let bytes = tokio::task::spawn_blocking(move || -> std::io::Result<Vec<u8>> {
        let mut f = std::fs::File::open(&p_read)?;
        f.seek(SeekFrom::Start(start))?;
        let mut buf = vec![0u8; len];
        let mut read_total = 0usize;
        while read_total < len {
            let n = f.read(&mut buf[read_total..])?;
            if n == 0 {
                break;
            }
            read_total += n;
        }
        buf.truncate(read_total);
        Ok(buf)
    })
    .await;

    let Ok(Ok(buf)) = bytes else {
        return StatusCode::INTERNAL_SERVER_ERROR.into_response();
    };
    let actual_end = start + buf.len().saturating_sub(1) as u64;

    let mut builder = Response::builder()
        .status(if is_partial { StatusCode::PARTIAL_CONTENT } else { StatusCode::OK })
        .header(header::CONTENT_TYPE, "audio/wav")
        .header(header::ACCEPT_RANGES, "bytes")
        .header(header::CONTENT_LENGTH, buf.len())
        .header(header::CACHE_CONTROL, "no-store");
    if is_partial {
        builder = builder.header(
            header::CONTENT_RANGE,
            format!("bytes {}-{}/{}", start, actual_end, file_size),
        );
    }
    if q.download == Some(1) {
        builder = builder.header(
            header::CONTENT_DISPOSITION,
            format!("attachment; filename=\"{}\"", name),
        );
    }
    builder
        .body(Body::from(buf))
        .unwrap_or_else(|_| StatusCode::INTERNAL_SERVER_ERROR.into_response())
}

async fn open_recordings_folder(
    State(st): State<AppState>,
    Json(req): Json<OpenFolderReq>,
) -> impl IntoResponse {
    let dir = st.rt.recordings_dir.clone();
    let _ = std::fs::create_dir_all(&dir);
    let select_file = req
        .filename
        .as_deref()
        .filter(|n| is_safe_recording_filename(n))
        .map(|n| dir.join(n))
        .filter(|p| p.is_file());

    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        let mut cmd = std::process::Command::new("explorer.exe");
        if let Some(file_path) = select_file {
            cmd.arg(format!("/select,{}", file_path.display()));
        } else {
            cmd.arg(&dir);
        }
        cmd.creation_flags(0x08000000);
        let _ = cmd.spawn();
    }
    #[cfg(target_os = "macos")]
    {
        let target = select_file.unwrap_or(dir.clone());
        let _ = std::process::Command::new("open").arg(target).spawn();
    }
    #[cfg(target_os = "linux")]
    {
        let _ = std::process::Command::new("xdg-open").arg(&dir).spawn();
    }

    Json(serde_json::json!({
        "ok": true,
        "dir": dir.display().to_string(),
    }))
}

async fn rename_recording(
    State(st): State<AppState>,
    Json(req): Json<RenameRecordingReq>,
) -> impl IntoResponse {
    if !is_safe_recording_filename(&req.old_name) {
        return Json(serde_json::json!({ "ok": false, "error": "Tên file gốc không hợp lệ" }));
    }
    let mut clean_new = req
        .new_name
        .trim()
        .replace(['\\', '/', ':', '*', '?', '"', '<', '>', '|'], "_");
    if !clean_new.to_lowercase().ends_with(".wav") {
        clean_new.push_str(".wav");
    }
    if !is_safe_recording_filename(&clean_new) {
        return Json(serde_json::json!({ "ok": false, "error": "Tên file mới không hợp lệ" }));
    }
    let src = st.rt.recordings_dir.join(&req.old_name);
    let dst = st.rt.recordings_dir.join(&clean_new);
    if !src.is_file() {
        return Json(serde_json::json!({ "ok": false, "error": "Không tìm thấy file thu âm" }));
    }
    if dst.exists() && src != dst {
        return Json(serde_json::json!({ "ok": false, "error": "Đã tồn tại bản thu trùng tên" }));
    }
    match std::fs::rename(&src, &dst) {
        Ok(()) => Json(serde_json::json!({ "ok": true, "filename": clean_new })),
        Err(e) => Json(serde_json::json!({ "ok": false, "error": e.to_string() })),
    }
}

async fn delete_recording(
    State(st): State<AppState>,
    Json(req): Json<DeleteRecordingReq>,
) -> impl IntoResponse {
    if !is_safe_recording_filename(&req.filename) {
        return Json(serde_json::json!({ "ok": false, "error": "Tên file không hợp lệ" }));
    }
    let target = st.rt.recordings_dir.join(&req.filename);
    if !target.is_file() {
        return Json(serde_json::json!({ "ok": false, "error": "Không tìm thấy file" }));
    }
    match std::fs::remove_file(&target) {
        Ok(()) => Json(serde_json::json!({ "ok": true })),
        Err(e) => Json(serde_json::json!({ "ok": false, "error": e.to_string() })),
    }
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
    let mut tick = interval(Duration::from_millis(50)); // 20 fps crisp meters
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
                    let mut stage = rt.stage_telemetry.read().unwrap().clone();
                    stage.ads_blocked_net = rt.ads_blocked_net.load(Ordering::Relaxed);
                    serde_json::json!({
                        "meters": meters,
                        "karaoke": karaoke,
                        "stage": stage,
                        "updater": updater,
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

    #[test]
    fn recording_filename_validator_blocks_path_traversal() {
        assert!(is_safe_recording_filename("SONAIRE_by_BenniX_1797504179.wav"));
        assert!(is_safe_recording_filename("Bai Thanh Ca Buon.WAV"));
        assert!(!is_safe_recording_filename(""));
        assert!(!is_safe_recording_filename("../secret.wav"));
        assert!(!is_safe_recording_filename("sub/file.wav"));
        assert!(!is_safe_recording_filename("sub\\file.wav"));
        assert!(!is_safe_recording_filename("C:\\Users\\test.wav"));
        assert!(!is_safe_recording_filename(".hidden.wav"));
        assert!(!is_safe_recording_filename("payload.exe"));
    }
}
