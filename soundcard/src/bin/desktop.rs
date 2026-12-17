//! SONAIRE by BenniX — Native Windows Desktop Application (v3.2.0 Ultra-Light Architecture)
//! - **Zero-WebView Background Tray Mode**: Closing to tray destroys WebView2 completely (~15-22 MB RAM, 1 process, <0.4% CPU!)
//! - **Single Shared WebContext + Truly Lazy Ephemeral Stage WebView**: Never spawns a second Chromium instance at boot;
//!   `stage_webview` is created ONLY when logging into YT/Spotify or capturing an uncached YouTube M4A stream,
//!   shares the exact same Chromium environment, and destroys itself immediately once capture/login completes!

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use std::io::{Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::thread;
use std::time::Duration;

use base64::Engine as _;
use sonaire::dsp::SoundcardParams;
use sonaire::engine::audio_io::{SoundcardRuntime, StageTelemetry};
use sonaire::provenance::{PRODUCT_FULL_NAME, PRODUCT_NAME};
use sonaire::server::stage_bridge::{ADBLOCK_URL_FILTERS, STAGE_ADBLOCK_AND_CAPTURE_JS};
use sonaire::server::{AppControlCmd, build_router_with_control};
use tao::dpi::LogicalSize;
use tao::event::{Event, StartCause, WindowEvent};
use tao::event_loop::{ControlFlow, EventLoopBuilder, EventLoopProxy};
use tao::window::{Icon as WindowIcon, Window, WindowBuilder};
use tray_icon::menu::{CheckMenuItem, Menu, MenuEvent, MenuItem, PredefinedMenuItem};
use tray_icon::{
    Icon as TrayIconImage, MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent,
};
use wry::dpi::{LogicalPosition as WryLogicalPosition, LogicalSize as WryLogicalSize};
use wry::{Rect as WryRect, WebContext, WebView, WebViewBuilder};

const ICON_RGBA_64: &[u8] = include_bytes!("../../assets/icon_64.rgba");
const TRAY_RGBA_64: &[u8] = include_bytes!("../../assets/tray_64.rgba");
const TRAY_GUID: u128 = 0x50AA_1E26_BE11_1CA0_B3AA_1C50_AA1E_2026;
const DEFAULT_PORT: u16 = 7890;

fn resolve_port() -> (u16, bool) {
    if let Ok(v) = std::env::var("SONAIRE_PORT") {
        if let Ok(p) = v.trim().parse::<u16>() {
            if p >= 1024 {
                return (p, true);
            }
        }
    }
    (DEFAULT_PORT, false)
}

/// Identical lean Chromium arguments shared by main console & ephemeral stage WebView so Edge WebView2
/// ALWAYS reuses ONE single Browser/GPU/Network environment with tight cache & renderer process caps.
#[cfg(target_os = "windows")]
const SONAIRE_WEBVIEW_ARGS: &str = "--disable-features=msWebOOUI,msPdfOOUI,msSmartScreenProtection,OptimizationHints,Translate --autoplay-policy=no-user-gesture-required --disk-cache-size=16777216 --media-cache-size=8388608 --renderer-process-limit=2";

#[derive(Debug)]
enum UserEvent {
    AppCmd(AppControlCmd),
    TrayIcon(TrayIconEvent),
    Menu(MenuEvent),
}

fn resolve_app_root() -> PathBuf {
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            return dir.to_path_buf();
        }
    }
    std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."))
}

/// Single-Instance Guard: if SONAIRE by BenniX is already running in the background on `:7890`,
/// either quietly exit (when launched with `--minimized`) or wake/focus the existing window!
fn try_wake_existing_instance(start_minimized: bool) -> bool {
    let addr = SocketAddr::from(([127, 0, 0, 1], DEFAULT_PORT));
    let Ok(mut stream) = TcpStream::connect_timeout(&addr, Duration::from_millis(250)) else {
        return false;
    };
    let _ = stream.set_read_timeout(Some(Duration::from_millis(500)));
    let _ = stream.set_write_timeout(Some(Duration::from_millis(500)));
    let req = if start_minimized {
        "GET /api/health HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n"
    } else {
        "POST /api/window/show HTTP/1.1\r\nHost: 127.0.0.1\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
    };
    if stream.write_all(req.as_bytes()).is_err() {
        return false;
    }
    let mut resp = String::new();
    let _ = stream.read_to_string(&mut resp);
    resp.contains("sonaire_ok")
}

fn apply_tray_preset(rt: &Arc<SoundcardRuntime>, preset_id: &str) {
    let cur = rt.params.read().unwrap().clone();
    let mut next = SoundcardParams::preset(preset_id);
    next.music_volume_db = cur.music_volume_db;
    next.music_key_semitones = cur.music_key_semitones;
    next.music_vocal_guide = cur.music_vocal_guide;
    next.vocal_filter_mode = cur.vocal_filter_mode;
    next.vocal_filter_sensitivity = cur.vocal_filter_sensitivity;
    if let Ok(mut p) = rt.params.write() {
        *p = next;
    }
    rt.bump_params_rev();
}

fn build_tray_tooltip(rt: &Arc<SoundcardRuntime>) -> String {
    let p = rt.params.read().unwrap().clone();
    if let Ok(u) = rt.updater.read() {
        if u.update_available {
            if let Some(ref latest) = u.latest {
                return format!(
                    "{} — CÓ BẢN CẬP NHẬT v{} MỚI! · {}",
                    PRODUCT_FULL_NAME, latest.version, p.preset_name
                );
            }
        }
    }
    if p.input_mute {
        format!("{} — MICRO ĐANG TẮT TIẾNG (Mute)", PRODUCT_FULL_NAME)
    } else {
        format!("{} — Đang chạy ngầm siêu nhẹ · {}", PRODUCT_FULL_NAME, p.preset_name)
    }
}

/// Attach native Chromium WebView2 Network-Layer uBlock Ad-Shield directly to the ephemeral Stage WebView2.
#[cfg(target_os = "windows")]
fn attach_webview2_network_adblock(stage_wv: &WebView, counter: Arc<AtomicU64>) {
    use webview2_com::Microsoft::Web::WebView2::Win32::{
        COREWEBVIEW2_WEB_RESOURCE_CONTEXT_ALL,
    };
    use webview2_com::WebResourceRequestedEventHandler;
    use windows_core::{HSTRING, w};
    use wry::WebViewExtWindows;

    let wv2 = stage_wv.webview();
    let env = stage_wv.environment();

    unsafe {
        for pat in ADBLOCK_URL_FILTERS {
            let filter = HSTRING::from(*pat);
            let _ = wv2.AddWebResourceRequestedFilter(
                &filter,
                COREWEBVIEW2_WEB_RESOURCE_CONTEXT_ALL,
            );
        }
        let mut token = 0i64;
        let _ = wv2.add_WebResourceRequested(
            &WebResourceRequestedEventHandler::create(Box::new(move |_, args| {
                if let Some(args) = args {
                    if let Ok(resp) = env.CreateWebResourceResponse(
                        None,
                        204,
                        w!("No Content"),
                        w!("Access-Control-Allow-Origin: *\r\nCache-Control: no-store"),
                    ) {
                        let _ = args.SetResponse(&resp);
                        counter.fetch_add(1, Ordering::Relaxed);
                    }
                }
                Ok(())
            })),
            &mut token,
        );
    }
}

#[cfg(not(target_os = "windows"))]
fn attach_webview2_network_adblock(_stage_wv: &WebView, _counter: Arc<AtomicU64>) {}

fn ensure_web_ctx<'a>(web_ctx: &'a mut Option<WebContext>, web_data: &Path) -> &'a mut WebContext {
    web_ctx.get_or_insert_with(|| {
        let _ = std::fs::create_dir_all(web_data);
        WebContext::new(Some(web_data.to_path_buf()))
    })
}

fn ensure_main_webview(
    window: &Window,
    url: &str,
    web_ctx: &mut Option<WebContext>,
    web_data: &Path,
    main_webview: &mut Option<WebView>,
) {
    if main_webview.is_some() {
        return;
    }
    let ctx = ensure_web_ctx(web_ctx, web_data);
    #[cfg(target_os = "windows")]
    let builder = {
        use wry::WebViewBuilderExtWindows;
        WebViewBuilder::new_with_web_context(ctx)
            .with_additional_browser_args(SONAIRE_WEBVIEW_ARGS)
    };
    #[cfg(not(target_os = "windows"))]
    let builder = WebViewBuilder::new_with_web_context(ctx);

    if let Ok(wv) = builder
        .with_url(url)
        .with_devtools(cfg!(debug_assertions))
        .build(window)
    {
        *main_webview = Some(wv);
    }
}

fn ensure_stage_webview<'a>(
    window: &Window,
    web_ctx: &mut Option<WebContext>,
    web_data: &Path,
    stage_webview: &'a mut Option<WebView>,
    soundcard: &Arc<SoundcardRuntime>,
    proxy_ipc: &EventLoopProxy<UserEvent>,
) -> Option<&'a WebView> {
    if stage_webview.is_none() {
        let ctx = ensure_web_ctx(web_ctx, web_data);
        let sc_ipc = Arc::clone(soundcard);
        let p_ipc = proxy_ipc.clone();
        #[cfg(target_os = "windows")]
        let builder = {
            use wry::WebViewBuilderExtWindows;
            WebViewBuilder::new_with_web_context(ctx)
                .with_additional_browser_args(SONAIRE_WEBVIEW_ARGS)
        };
        #[cfg(not(target_os = "windows"))]
        let builder = WebViewBuilder::new_with_web_context(ctx);

        if let Ok(swv) = builder
            .with_url("about:blank")
            // Position OFF-SCREEN ACTIVE (-3200, -3200) with visible=true so Chromium NEVER throttles
            // YouTube <video> autoplay, fetch, or AudioContext while staying 100% invisible to the user!
            .with_visible(true)
            .with_bounds(WryRect {
                position: WryLogicalPosition::new(-3200.0, -3200.0).into(),
                size: WryLogicalSize::new(640.0, 360.0).into(),
            })
            .with_initialization_script(STAGE_ADBLOCK_AND_CAPTURE_JS)
            .with_ipc_handler(move |req| {
                handle_stage_ipc(&sc_ipc, &p_ipc, req.body());
            })
            .with_devtools(cfg!(debug_assertions))
            .build_as_child(window)
        {
            attach_webview2_network_adblock(&swv, Arc::clone(&soundcard.ads_blocked_net));
            *stage_webview = Some(swv);
        }
    }
    stage_webview.as_ref()
}

fn hide_to_tray_ultralight(
    window: &Window,
    soundcard: &Arc<SoundcardRuntime>,
    main_webview: &mut Option<WebView>,
    stage_webview: &mut Option<WebView>,
    web_ctx: &mut Option<WebContext>,
) {
    window.set_visible(false);
    // Keep hidden stage_webview ONLY if actively streaming fallback live audio from YouTube/Spotify;
    // in all other cases (AI Voice, Meeting, Local Karaoke, Downloaded MDX-Net Karaoke, Idle),
    // destroy ALL WebViews + WebContext so 100% of msedgewebview2.exe processes exit (~15-22 MB total RAM!).
    let live_stage_streaming = soundcard
        .stage_telemetry
        .read()
        .map(|t| t.capture_active && !t.paused)
        .unwrap_or(false);

    *main_webview = None;
    if !live_stage_streaming {
        *stage_webview = None;
        *web_ctx = None;
    }
}

fn handle_stage_ipc(
    soundcard: &Arc<SoundcardRuntime>,
    proxy: &EventLoopProxy<UserEvent>,
    msg: &str,
) {
    if let Some(json_str) = msg.strip_prefix("DLPROG:") {
        if let Ok(val) = serde_json::from_str::<serde_json::Value>(json_str) {
            let pct = val.get("pct").and_then(|v| v.as_f64()).unwrap_or(0.0) as f32;
            let text = val.get("msg").and_then(|v| v.as_str()).unwrap_or("");
            soundcard.set_stage_download_progress(pct, text);
        }
        return;
    }

    if let Some(json_str) = msg.strip_prefix("AFILE_START:") {
        if let Ok(val) = serde_json::from_str::<serde_json::Value>(json_str) {
            let vid = val.get("video_id").and_then(|v| v.as_str()).unwrap_or("");
            let ext = val.get("ext").and_then(|v| v.as_str()).unwrap_or("m4a");
            soundcard.begin_stage_audio_upload(vid, ext, 48_000, 2);
        }
        return;
    }

    if let Some(rest) = msg.strip_prefix("AFILE_CHUNK:") {
        if let Some((vid, b64)) = rest.split_once(':') {
            if let Ok(bytes) = base64::engine::general_purpose::STANDARD.decode(b64) {
                soundcard.append_stage_audio_chunk(vid, &bytes);
            }
        }
        return;
    }

    if let Some(vid) = msg.strip_prefix("AFILE_END:") {
        let p_done = proxy.clone();
        soundcard.finish_stage_audio_upload(vid.trim().to_string(), move || {
            let _ = p_done.send_event(UserEvent::AppCmd(AppControlCmd::StageDestroy));
        });
        return;
    }

    if let Some(json_str) = msg.strip_prefix("APCM_START:") {
        if let Ok(val) = serde_json::from_str::<serde_json::Value>(json_str) {
            let vid = val.get("video_id").and_then(|v| v.as_str()).unwrap_or("");
            let sr = val.get("sample_rate").and_then(|v| v.as_u64()).unwrap_or(48_000) as u32;
            let ch = val.get("channels").and_then(|v| v.as_u64()).unwrap_or(2) as u16;
            soundcard.begin_stage_audio_upload(vid, "pcm16", sr, ch);
        }
        return;
    }

    if let Some(rest) = msg.strip_prefix("APCM_CHUNK:") {
        if let Some((vid, b64)) = rest.split_once(':') {
            if let Ok(bytes) = base64::engine::general_purpose::STANDARD.decode(b64) {
                soundcard.append_stage_audio_chunk(vid, &bytes);
            }
        }
        return;
    }

    if let Some(vid) = msg.strip_prefix("APCM_END:") {
        let p_done = proxy.clone();
        soundcard.finish_stage_audio_upload(vid.trim().to_string(), move || {
            let _ = p_done.send_event(UserEvent::AppCmd(AppControlCmd::StageDestroy));
        });
        return;
    }

    if let Some(json_str) = msg.strip_prefix("AURL:") {
        if let Ok(val) = serde_json::from_str::<serde_json::Value>(json_str) {
            let vid = val.get("video_id").and_then(|v| v.as_str()).unwrap_or("").to_string();
            let url = val.get("url").and_then(|v| v.as_str()).unwrap_or("").to_string();
            let ua = val.get("ua").and_then(|v| v.as_str()).unwrap_or("").to_string();
            if vid.len() == 11 && !url.is_empty() {
                let p_stop = proxy.clone();
                soundcard.ingest_youtube_audio_url(vid, url, ua, move || {
                    // Destroy ephemeral stage WebView immediately once M4A is cached (0 MB Chrome RAM!)
                    let _ = p_stop.send_event(UserEvent::AppCmd(AppControlCmd::StageDestroy));
                });
            }
        }
        return;
    }

    if let Some(b64) = msg.strip_prefix("PCM:") {
        if let Ok(bytes) = base64::engine::general_purpose::STANDARD.decode(b64) {
            let mut floats = Vec::with_capacity(bytes.len() / 2);
            for pair in bytes.chunks_exact(2) {
                let v = i16::from_le_bytes([pair[0], pair[1]]) as f32 / 32768.0;
                floats.push(v);
            }
            soundcard.push_stage_pcm(&floats);
        }
        return;
    }

    if let Some(json_str) = msg.strip_prefix("TEL:") {
        if let Ok(val) = serde_json::from_str::<serde_json::Value>(json_str) {
            if let Ok(mut t) = soundcard.stage_telemetry.write() {
                if let Some(p) = val.get("platform").and_then(|v| v.as_str()) {
                    t.platform = p.to_string();
                }
                if let Some(s) = val.get("title").and_then(|v| v.as_str()) {
                    t.title = s.to_string();
                }
                if let Some(s) = val.get("artist").and_then(|v| v.as_str()) {
                    t.artist = s.to_string();
                }
                if let Some(f) = val.get("current_time").and_then(|v| v.as_f64()) {
                    t.current_time = f as f32;
                }
                if let Some(f) = val.get("duration").and_then(|v| v.as_f64()) {
                    t.duration = f as f32;
                }
                if let Some(b) = val.get("paused").and_then(|v| v.as_bool()) {
                    t.paused = b;
                }
                if let Some(b) = val.get("capture_active").and_then(|v| v.as_bool()) {
                    t.capture_active = b;
                }
                if let Some(b) = val.get("drm_protected").and_then(|v| v.as_bool()) {
                    t.drm_protected = b;
                }
                if let Some(b) = val.get("logged_in").and_then(|v| v.as_bool()) {
                    t.logged_in = b;
                }
                if let Some(n) = val.get("ads_blocked_script").and_then(|v| v.as_u64()) {
                    t.ads_blocked_script = n;
                }
                t.ads_blocked_net = soundcard.ads_blocked_net.load(Ordering::Relaxed);
            }
        }
    }
}

fn main() {
    let args: Vec<String> = std::env::args().collect();

    // Pure-silent GUI-subsystem OTA release server mode (0 console window, 0 WebView2, ~4 MB RAM, 0.0% CPU!)
    if args.iter().any(|a| a == "--ota-serve" || a == "ota-serve") {
        let port: u16 = args
            .windows(2)
            .find(|w| w[0] == "--port")
            .and_then(|w| w[1].parse().ok())
            .unwrap_or(7899);
        let dist_dir = args
            .windows(2)
            .find(|w| w[0] == "--dist")
            .map(|w| PathBuf::from(&w[1]))
            .unwrap_or_else(|| resolve_app_root().join("dist"));
        let rt_tokio = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("Tokio OTA daemon init failed");
        let _ = rt_tokio.block_on(sonaire::system::updater::run_ota_server(port, dist_dir));
        return;
    }

    let start_minimized = args.iter().any(|a| a == "--minimized" || a == "--background");
    let (bind_port, custom_port) = resolve_port();

    // If an instance is already running in the tray on default port, restore its window instead of duplicating
    if !custom_port && try_wake_existing_instance(start_minimized) {
        return;
    }

    let root = resolve_app_root();

    let event_loop = EventLoopBuilder::<UserEvent>::with_user_event().build();
    let proxy_http = event_loop.create_proxy();
    let proxy_ipc = event_loop.create_proxy();
    let proxy_tray = event_loop.create_proxy();
    let proxy_menu = event_loop.create_proxy();

    TrayIconEvent::set_event_handler(Some(move |event| {
        let _ = proxy_tray.send_event(UserEvent::TrayIcon(event));
    }));
    MenuEvent::set_event_handler(Some(Arc::new(move |event| {
        let _ = proxy_menu.send_event(UserEvent::Menu(event));
    })));

    // Build shared SoundcardRuntime + lean 2-worker Tokio/Axum local console thread
    let (ready_tx, ready_rx) = std::sync::mpsc::channel::<(u16, Arc<SoundcardRuntime>)>();
    let root_bg = root.clone();

    thread::spawn(move || {
        let rt_tokio = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
            .expect("Tokio runtime init failed");

        rt_tokio.block_on(async move {
            let soundcard = SoundcardRuntime::new(root_bg);
            let _ = soundcard.start_or_restart_audio();
            let control_cb: sonaire::server::AppControlFn =
                Arc::new(move |cmd: AppControlCmd| {
                    let _ = proxy_http.send_event(UserEvent::AppCmd(cmd));
                });
            let app = build_router_with_control(Arc::clone(&soundcard), Some(control_cb));

            let listener = match tokio::net::TcpListener::bind(SocketAddr::from((
                [127, 0, 0, 1],
                bind_port,
            )))
            .await
            {
                Ok(l) => l,
                Err(_) => tokio::net::TcpListener::bind(SocketAddr::from(([127, 0, 0, 1], 0)))
                    .await
                    .expect("Failed to bind local soundcard console port"),
            };
            let port = listener.local_addr().map(|a| a.port()).unwrap_or(bind_port);
            let _ = ready_tx.send((port, Arc::clone(&soundcard)));
            let _ = axum::serve(listener, app).await;
        });
    });

    let (port, soundcard) = ready_rx.recv().expect("Soundcard runtime failed to start");
    let url = format!("http://127.0.0.1:{}", port);

    let win_icon = WindowIcon::from_rgba(ICON_RGBA_64.to_vec(), 64, 64).ok();
    let window = WindowBuilder::new()
        .with_title(PRODUCT_FULL_NAME)
        .with_inner_size(LogicalSize::new(1420.0, 880.0))
        .with_min_inner_size(LogicalSize::new(980.0, 680.0))
        .with_window_icon(win_icon)
        .with_visible(!start_minimized)
        .build(&event_loop)
        .expect("Failed to create application window");

    // Unified single WebView2 user-data directory (1 shared Chromium environment, 0 duplicate GPU/Network processes!)
    let app_data_root = std::env::var_os("LOCALAPPDATA")
        .or_else(|| std::env::var_os("XDG_DATA_HOME"))
        .or_else(|| {
            std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".local/share").into_os_string())
        })
        .map(PathBuf::from)
        .unwrap_or_else(std::env::temp_dir)
        .join(PRODUCT_FULL_NAME);

    let web_data = app_data_root.join("webview");

    let mut web_ctx: Option<WebContext> = None;
    let mut main_webview: Option<WebView> = None;
    let mut stage_webview: Option<WebView> = None;

    // When launched with `--minimized` (Windows autostart), spawn ZERO WebView2 processes (~15 MB total RAM!).
    // When launched normally, spawn ONLY main_webview (`stage_webview` stays `None` until actually needed!).
    if !start_minimized {
        ensure_main_webview(&window, &url, &mut web_ctx, &web_data, &mut main_webview);
    }

    // Build System Tray Context Menu (accessible even when WebView2 is completely unloaded!)
    let mi_show = MenuItem::new(format!("Mở bảng điều khiển {}", PRODUCT_FULL_NAME), true, None);
    let mi_ai = MenuItem::new("Chế độ: Nói chuyện với AI (Lọc ồn 48k)", true, None);
    let mi_meeting = MenuItem::new("Chế độ: Họp Online & Gọi Thoại", true, None);
    let mi_karaoke_hp = MenuItem::new("Chế độ: Karaoke Tai Nghe (<12ms)", true, None);
    let mi_karaoke_spk = MenuItem::new("Chế độ: Karaoke Loa Ngoài (Chống Hú)", true, None);
    let mi_mute = CheckMenuItem::new("Tắt tiếng Micro (Mute)", true, false, None);
    let mi_check_upd = MenuItem::new("Kiểm tra cập nhật SONAIRE (OTA)", true, None);
    let mi_quit = MenuItem::new(format!("Thoát hoàn toàn {}", PRODUCT_NAME), true, None);

    let id_show = mi_show.id().clone();
    let id_ai = mi_ai.id().clone();
    let id_meeting = mi_meeting.id().clone();
    let id_karaoke_hp = mi_karaoke_hp.id().clone();
    let id_karaoke_spk = mi_karaoke_spk.id().clone();
    let id_mute = mi_mute.id().clone();
    let id_check_upd = mi_check_upd.id().clone();
    let id_quit = mi_quit.id().clone();

    let tray_menu = Menu::new();
    let _ = tray_menu.append(&mi_show);
    let _ = tray_menu.append(&PredefinedMenuItem::separator());
    let _ = tray_menu.append(&mi_ai);
    let _ = tray_menu.append(&mi_meeting);
    let _ = tray_menu.append(&mi_karaoke_hp);
    let _ = tray_menu.append(&mi_karaoke_spk);
    let _ = tray_menu.append(&PredefinedMenuItem::separator());
    let _ = tray_menu.append(&mi_mute);
    let _ = tray_menu.append(&mi_check_upd);
    let _ = tray_menu.append(&PredefinedMenuItem::separator());
    let _ = tray_menu.append(&mi_quit);

    let mut tray_menu_opt = Some(tray_menu);
    let mut tray_icon: Option<TrayIcon> = None;

    event_loop.run(move |event, _, control_flow| {
        *control_flow = ControlFlow::Wait;

        match event {
            Event::NewEvents(StartCause::Init) => {
                if let Some(menu) = tray_menu_opt.take() {
                    let mut builder = TrayIconBuilder::new()
                        .with_menu(Box::new(menu))
                        .with_tooltip(build_tray_tooltip(&soundcard))
                        .with_menu_on_left_click(false)
                        .with_guid(TRAY_GUID);
                    if let Ok(img) = TrayIconImage::from_rgba(TRAY_RGBA_64.to_vec(), 64, 64) {
                        builder = builder.with_icon(img);
                    }
                    tray_icon = builder.build().ok();
                }
            }

            // Intercept X button -> Hide cleanly to System Tray AND drop WebView2 to ~15 MB RAM!
            Event::WindowEvent {
                event: WindowEvent::CloseRequested,
                ..
            } => {
                hide_to_tray_ultralight(
                    &window,
                    &soundcard,
                    &mut main_webview,
                    &mut stage_webview,
                    &mut web_ctx,
                );
            }

            Event::UserEvent(UserEvent::TrayIcon(ev)) => {
                let should_show = matches!(
                    ev,
                    TrayIconEvent::Click {
                        button: MouseButton::Left,
                        button_state: MouseButtonState::Up,
                        ..
                    } | TrayIconEvent::DoubleClick {
                        button: MouseButton::Left,
                        ..
                    }
                );
                if should_show {
                    ensure_main_webview(&window, &url, &mut web_ctx, &web_data, &mut main_webview);
                    window.set_visible(true);
                    window.set_minimized(false);
                    window.set_focus();
                }
            }

            Event::UserEvent(UserEvent::Menu(ev)) => {
                let id = ev.id();
                if id == &id_show {
                    ensure_main_webview(&window, &url, &mut web_ctx, &web_data, &mut main_webview);
                    window.set_visible(true);
                    window.set_minimized(false);
                    window.set_focus();
                } else if id == &id_ai {
                    apply_tray_preset(&soundcard, "ai_voice");
                    if let Some(t) = &tray_icon {
                        let _ = t.set_tooltip(Some(build_tray_tooltip(&soundcard)));
                    }
                } else if id == &id_meeting {
                    apply_tray_preset(&soundcard, "meeting_discord");
                    if let Some(t) = &tray_icon {
                        let _ = t.set_tooltip(Some(build_tray_tooltip(&soundcard)));
                    }
                } else if id == &id_karaoke_hp {
                    apply_tray_preset(&soundcard, "karaoke_ktv");
                    if let Some(t) = &tray_icon {
                        let _ = t.set_tooltip(Some(build_tray_tooltip(&soundcard)));
                    }
                } else if id == &id_karaoke_spk {
                    apply_tray_preset(&soundcard, "karaoke_speaker");
                    if let Some(t) = &tray_icon {
                        let _ = t.set_tooltip(Some(build_tray_tooltip(&soundcard)));
                    }
                } else if id == &id_mute {
                    let muted = {
                        let mut p = soundcard.params.write().unwrap();
                        p.input_mute = !p.input_mute;
                        p.input_mute
                    };
                    soundcard.bump_params_rev();
                    mi_mute.set_checked(muted);
                    if let Some(t) = &tray_icon {
                        let _ = t.set_tooltip(Some(build_tray_tooltip(&soundcard)));
                    }
                } else if id == &id_check_upd {
                    ensure_main_webview(&window, &url, &mut web_ctx, &web_data, &mut main_webview);
                    window.set_visible(true);
                    window.set_minimized(false);
                    window.set_focus();
                    let upd_lock = Arc::clone(&soundcard.updater);
                    std::thread::spawn(move || {
                        let _ = sonaire::system::updater::check_for_update_now(&upd_lock);
                    });
                } else if id == &id_quit {
                    stage_webview = None;
                    main_webview = None;
                    web_ctx = None;
                    tray_icon = None;
                    soundcard.stop_audio();
                    *control_flow = ControlFlow::Exit;
                }
            }

            Event::UserEvent(UserEvent::AppCmd(cmd)) => match cmd {
                AppControlCmd::ShowWindow => {
                    ensure_main_webview(&window, &url, &mut web_ctx, &web_data, &mut main_webview);
                    window.set_visible(true);
                    window.set_minimized(false);
                    window.set_focus();
                }
                AppControlCmd::HideWindow => {
                    hide_to_tray_ultralight(
                        &window,
                        &soundcard,
                        &mut main_webview,
                        &mut stage_webview,
                        &mut web_ctx,
                    );
                }
                AppControlCmd::SyncTray => {
                    let muted = soundcard.params.read().map(|p| p.input_mute).unwrap_or(false);
                    mi_mute.set_checked(muted);
                    if let Some(t) = &tray_icon {
                        let _ = t.set_tooltip(Some(build_tray_tooltip(&soundcard)));
                    }
                }
                AppControlCmd::StageNavigate(target_url) => {
                    if let Some(swv) = ensure_stage_webview(
                        &window,
                        &mut web_ctx,
                        &web_data,
                        &mut stage_webview,
                        &soundcard,
                        &proxy_ipc,
                    ) {
                        let _ = swv.load_url(&target_url);
                        if let Ok(mut t) = soundcard.stage_telemetry.write() {
                            *t = StageTelemetry {
                                ads_blocked_net: soundcard.ads_blocked_net.load(Ordering::Relaxed),
                                ..Default::default()
                            };
                        }
                    }
                }
                AppControlCmd::StageBounds {
                    visible,
                    x,
                    y,
                    width,
                    height,
                } => {
                    if visible && width >= 120.0 && height >= 120.0 {
                        if let Some(swv) = ensure_stage_webview(
                            &window,
                            &mut web_ctx,
                            &web_data,
                            &mut stage_webview,
                            &soundcard,
                            &proxy_ipc,
                        ) {
                            let _ = swv.set_bounds(WryRect {
                                position: WryLogicalPosition::new(x.max(0.0), y.max(0.0)).into(),
                                size: WryLogicalSize::new(width.max(120.0), height.max(120.0)).into(),
                            });
                            let _ = swv.set_visible(true);
                        }
                    } else if let Some(ref swv) = stage_webview {
                        // Keep off-screen active instead of put_IsVisible(FALSE) so background capture never freezes
                        let _ = swv.set_bounds(WryRect {
                            position: WryLogicalPosition::new(-3200.0, -3200.0).into(),
                            size: WryLogicalSize::new(640.0, 360.0).into(),
                        });
                    }
                }
                AppControlCmd::StageSetCapture(enable) => {
                    if let Some(ref swv) = stage_webview {
                        let js = format!(
                            "window.__SONAIRE_SET_CAPTURE__ && window.__SONAIRE_SET_CAPTURE__({});",
                            if enable { "true" } else { "false" }
                        );
                        let _ = swv.evaluate_script(&js);
                    }
                }
                AppControlCmd::StageEval(js) => {
                    if let Some(ref swv) = stage_webview {
                        let _ = swv.evaluate_script(&js);
                    }
                }
                AppControlCmd::StageDestroy => {
                    stage_webview = None;
                    if let Ok(mut t) = soundcard.stage_telemetry.write() {
                        t.capture_active = false;
                        t.paused = true;
                    }
                }
                AppControlCmd::QuitApp => {
                    stage_webview = None;
                    main_webview = None;
                    web_ctx = None;
                    tray_icon = None;
                    soundcard.stop_audio();
                    *control_flow = ControlFlow::Exit;
                }
            },

            _ => {}
        }
    });
}
