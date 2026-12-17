//! SONAIRE by BenniX — 100% Native Rust Studio Acoustic Core & Console CLI.
//! Copyright © 2026 BenniX Acoustic Labs. All Rights Reserved.
//!
//! Subcommands:
//!   `serve [--port 7890]`                : Start Dual-Bus WASAPI Soundcard + Console UI (default)
//!   `bench`                              : Benchmark native Rust SONAIRE Core, Stem Engine & VocalStrip DSP
//!   `devices`                            : List WASAPI microphones & output devices
//!   `ota-serve [--port 7899] [--dist .]` : Serve signed read-only OTA releases for Tailscale Funnel

use std::f32::consts::PI;
use std::net::SocketAddr;
use std::path::PathBuf;
use std::time::Instant;

use anyhow::{Context, Result};
use sonaire::engine::audio_io::{SoundcardRuntime, enumerate_devices};
use sonaire::engine::sonaire_core::{
    BenniXVoicePrint, CLEAN_HOP, CORE_SR, STEM_HOP, SonaireCleanEngine, SonaireStemEngine,
};
use sonaire::{dsp, server};
use sysinfo::{Pid, ProcessesToUpdate, System};

fn resolve_root_dir() -> PathBuf {
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            return dir.to_path_buf();
        }
    }
    std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."))
}

fn cmd_devices() {
    println!("=== SONAIRE BY BENNIX — ACOUSTIC CORE ===");
    println!("  [NATIVE] SONAIRE Core 48 kHz Rust SIMD (10.0 ms hop · 0% GPU · All Rights Reserved)");
    let devs = enumerate_devices();
    println!("\n=== WASAPI INPUT MICROPHONES ===");
    for d in &devs.inputs {
        println!(
            "  {} {}{}",
            if d.is_usb_mic { "[USB MIC]" } else { "         " },
            d.name,
            if d.is_default { " (Default)" } else { "" }
        );
    }
    println!("\n=== WASAPI OUTPUT DEVICES ===");
    for d in &devs.outputs {
        println!(
            "  {} {}{}",
            if d.is_vb_cable { "[VIRTUAL ]" } else { "          " },
            d.name,
            if d.is_default { " (Default)" } else { "" }
        );
    }
    println!("\nVirtual Cable Driver installed: {}", devs.vb_cable_installed);
}

fn cmd_bench() -> Result<()> {
    let mut sys = System::new();
    let pid = Pid::from_u32(std::process::id());
    let sr = CORE_SR as f32;

    println!("=== SONAIRE BY BENNIX v3.0.0 — 100% NATIVE RUST CORE BENCHMARK ===");

    // Prepare realistic 48 kHz voice + noise test signal (1000 hops = 10 seconds)
    let hops = 1000usize;
    let in_mono: Vec<f32> = (0..CLEAN_HOP)
        .map(|i| {
            let t = i as f32 / sr;
            0.22 * (2.0 * PI * 185.0 * t).sin() + 0.08 * (2.0 * PI * 555.0 * t).sin()
        })
        .collect();
    let mut out_mono = vec![0.0_f32; CLEAN_HOP];

    // Prepare VoicePrint-48 for VoiceLock benchmark
    let enroll_pcm: Vec<f32> = (0..CORE_SR as usize * 2)
        .map(|i| {
            let t = i as f32 / sr;
            0.22 * (2.0 * PI * 185.0 * t).sin() + 0.12 * (2.0 * PI * 370.0 * t).sin()
        })
        .collect();
    let t_enroll = Instant::now();
    let vp = BenniXVoicePrint::enroll_from_pcm_48k(&enroll_pcm);
    let enroll_ms = t_enroll.elapsed().as_secs_f64() * 1000.0;

    let clean_cases: &[(&str, f32, bool)] = &[
        ("SonaireCore 48k Studio", 0.35, false),
        ("SonaireCore 48k Pro Dereverb", 0.72, false),
        ("SonaireCore 48k Ultra-Light", 0.0, false),
        ("SonaireCore 48k VoiceLock-48", 0.25, true),
    ];

    for &(label, dereverb, use_vl) in clean_cases {
        let mut eng = SonaireCleanEngine::new();
        if use_vl {
            eng.set_voiceprint(vp.clone(), "keep".to_string());
        }
        for _ in 0..20 {
            eng.process_hop(&in_mono, &mut out_mono, 100.0, dereverb, use_vl, true);
        }
        let mut times = Vec::with_capacity(hops);
        for _ in 0..hops {
            let t0 = Instant::now();
            eng.process_hop(&in_mono, &mut out_mono, 100.0, dereverb, use_vl, true);
            times.push(t0.elapsed().as_secs_f64() * 1000.0);
        }
        times.sort_by(|a, b| a.partial_cmp(b).unwrap());
        let mean: f64 = times.iter().sum::<f64>() / times.len() as f64;
        let p50 = times[times.len() / 2];
        let p95 = times[((times.len() as f64 * 0.95) as usize).min(times.len() - 1)];
        let p99 = times[((times.len() as f64 * 0.99) as usize).min(times.len() - 1)];
        println!(
            "  {:30} | p50={:6.4}ms p95={:6.4}ms p99={:6.4}ms | mean={:6.4}ms | RTF={:.5} ({:.0}x RT)",
            label,
            p50,
            p95,
            p99,
            mean,
            mean / 10.0,
            10.0 / mean.max(1e-6)
        );
    }

    // Benchmark SonaireStemEngine (48 kHz Stereo 2048-FFT Karaoke Separator)
    {
        let mut stem = SonaireStemEngine::new();
        let in_st: Vec<f32> = (0..STEM_HOP * 2)
            .map(|i| ((i as f32) * 0.025).sin() * 0.25)
            .collect();
        let mut out_v = vec![0.0_f32; STEM_HOP * 2];
        let mut out_b = vec![0.0_f32; STEM_HOP * 2];
        for _ in 0..20 {
            stem.process_stereo_hop(&in_st, &mut out_v, &mut out_b);
        }
        let mut times = Vec::with_capacity(hops);
        for _ in 0..hops {
            let t0 = Instant::now();
            stem.process_stereo_hop(&in_st, &mut out_v, &mut out_b);
            times.push(t0.elapsed().as_secs_f64() * 1000.0);
        }
        times.sort_by(|a, b| a.partial_cmp(b).unwrap());
        let mean: f64 = times.iter().sum::<f64>() / times.len() as f64;
        let p50 = times[times.len() / 2];
        let p95 = times[((times.len() as f64 * 0.95) as usize).min(times.len() - 1)];
        let p99 = times[((times.len() as f64 * 0.99) as usize).min(times.len() - 1)];
        let hop_ms = (STEM_HOP as f64 / CORE_SR as f64) * 1000.0;
        println!(
            "  {:30} | p50={:6.4}ms p95={:6.4}ms p99={:6.4}ms | mean={:6.4}ms | RTF={:.5} ({:.0}x RT)",
            "SonaireStem 48k Stereo Split",
            p50,
            p95,
            p99,
            mean,
            mean / hop_ms,
            hop_ms / mean.max(1e-6)
        );
    }

    // Benchmark full VocalStrip Studio DSP Chain
    {
        let mut strip = dsp::VocalStrip::new(sr);
        let params = dsp::SoundcardParams::preset("bolero_tru_tinh");
        strip.sync_filters(&params);
        let t0 = Instant::now();
        let mut acc = 0.0_f32;
        for _ in 0..hops {
            for k in 0..CLEAN_HOP {
                let (l, r) = strip.process_vocal((k as f32 * 0.01).sin() * 0.1, &params);
                let (ol, or) = strip.limiter.process_stereo(l, r, -0.5);
                acc += ol + or;
            }
        }
        let dsp_per_10ms = t0.elapsed().as_secs_f64() * 1000.0 / hops as f64;
        println!(
            "  {:30} | mean={:6.4}ms / 10ms hop | RTF={:.5} [chk {:.1}]",
            "VocalStrip Full Studio DSP",
            dsp_per_10ms,
            dsp_per_10ms / 10.0,
            acc
        );
    }

    sys.refresh_processes(ProcessesToUpdate::Some(&[pid]), true);
    let rss_mb = sys
        .process(pid)
        .map(|pr| pr.memory() as f64 / (1024.0 * 1024.0))
        .unwrap_or(0.0);
    println!(
        "\n  VoicePrint-48 2s Enroll: {:.2} ms | Process RSS: {:.1} MB | GPU VRAM: 0.0 MB",
        enroll_ms, rss_mb
    );
    Ok(())
}

#[tokio::main]
async fn main() -> Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("info")),
        )
        .init();

    let root = resolve_root_dir();

    let args: Vec<String> = std::env::args().collect();
    let cmd = args.get(1).map(|s| s.as_str()).unwrap_or("serve");

    match cmd {
        "devices" => {
            cmd_devices();
            return Ok(());
        }
        "bench" => {
            return cmd_bench();
        }
        "ota-serve" => {
            let port: u16 = args
                .windows(2)
                .find(|w| w[0] == "--port")
                .and_then(|w| w[1].parse().ok())
                .unwrap_or(7899);
            let dist_dir = args
                .windows(2)
                .find(|w| w[0] == "--dist")
                .map(|w| PathBuf::from(&w[1]))
                .unwrap_or_else(|| root.join("dist"));
            return sonaire::system::updater::run_ota_server(port, dist_dir).await;
        }
        "serve" | _ => {}
    }

    let port: u16 = args
        .windows(2)
        .find(|w| w[0] == "--port")
        .and_then(|w| w[1].parse().ok())
        .unwrap_or(7890);

    let rt = SoundcardRuntime::new(root);
    if let Err(e) = rt.start_or_restart_audio() {
        tracing::warn!("Initial audio start warning (you can select devices in UI): {}", e);
    }

    let app = server::build_router(rt);
    let addr = SocketAddr::from(([127, 0, 0, 1], port));
    let listener = tokio::net::TcpListener::bind(addr)
        .await
        .with_context(|| format!("Failed to bind {}", addr))?;

    println!("\n================================================================");
    println!("  SONAIRE by BenniX v{} — Native Rust Acoustic Core LIVE!", env!("CARGO_PKG_VERSION"));
    println!("  URL: http://127.0.0.1:{}", port);
    println!("================================================================\n");

    axum::serve(listener, app).await?;
    Ok(())
}
