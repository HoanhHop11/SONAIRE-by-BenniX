//! Karaoke Backing Track Deck:
//! - Decodes MP3 / WAV / FLAC / OGG / M4A via Symphonia into 48 kHz stereo f32
//! - Holds SONAIRE Stem Engine separated `(vocals, backing)` stems (48 kHz stereo)
//! - Real-time Vocal Guide slider (0% pure karaoke beat .. 100% original singer)
//! - Real-time Stereo Key Transpose (±6 semitones)
//! - Auto-Ducking sidechain from live vocal envelope
//! - Sample-accurate Latency-Sync Delay Line for Bus A Virtual Mic (matches SONAIRE Core 10.0 ms hop!)

use std::fs::File;
use std::path::Path;

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use symphonia::core::audio::SampleBuffer;
use symphonia::core::codecs::DecoderOptions;
use symphonia::core::errors::Error as SymphoniaError;
use symphonia::core::formats::FormatOptions;
use symphonia::core::io::MediaSourceStream;
use symphonia::core::meta::MetadataOptions;
use symphonia::core::probe::Hint;

use super::dynamics::db_to_lin;
use super::fx::PitchShifter;
use super::vocal_sculptor::{VocalAnalysis, VocalFilterMode, VocalSculptor};
use crate::engine::resampler::StreamingResampler;

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct KaraokeStatus {
    pub loaded: bool,
    pub track_name: String,
    pub track_artist: String,
    pub track_thumbnail: String,
    pub duration_secs: f32,
    pub position_secs: f32,
    pub playing: bool,
    pub has_stems: bool,
    pub separating: bool,
    pub separate_progress: f32,
    pub stem_engine_label: String,
    pub stage_stream_active: bool,
    pub vocal_analysis: VocalAnalysis,
}

pub struct KaraokeTrack {
    pub name: String,
    pub artist: String,
    pub thumbnail: String,
    /// Total 48 kHz stereo frames (preserved even after `original` is freed once stems complete!)
    pub total_frames: usize,
    /// Interleaved 48 kHz stereo `[L0, R0, L1, R1, ...]` (freed automatically once stems finish!)
    pub original: Vec<f32>,
    /// Studio MDX-Net separated stems stored compactly as 16-bit PCM (96 dB SNR, 2x less RAM than f32!)
    pub vocals: Option<Vec<i16>>,
    pub backing: Option<Vec<i16>>,
    /// Number of 48 kHz stereo frames whose stems are finalized & ready for studio playback
    pub stems_ready_frames: usize,
    /// Optional embedded ID3 `USLT` / Vorbis `LYRICS` / MP4 `©lyr` text read directly from the file
    pub embedded_lyrics: Option<String>,
}

#[inline(always)]
fn f32_to_i16(x: f32) -> i16 {
    (x.clamp(-1.0, 1.0) * 32767.0) as i16
}

#[inline(always)]
fn i16_to_f32(x: i16) -> f32 {
    x as f32 * (1.0 / 32768.0)
}

impl KaraokeTrack {
    pub fn frames(&self) -> usize {
        self.total_frames
    }
}

/// Real-time Karaoke Playback & Latency-Sync Engine (runs in DSP worker thread).
pub struct KaraokePlayer {
    sr: f32,
    pub track: Option<KaraokeTrack>,
    pub playing: bool,
    pub cursor: usize, // frame index at 48 kHz
    pub separating: bool,
    pub separate_progress: f32,

    pitch_l: PitchShifter,
    pitch_r: PitchShifter,
    sculptor: VocalSculptor,
    duck_env: f32,
    stage_stream_active: bool,

    // Latency-Sync FIFO delay line so Bus A Virtual Mic keeps music 100% aligned with SONAIRE Core vocal delay
    sync_buf_l: Vec<f32>,
    sync_buf_r: Vec<f32>,
    sync_idx: usize,
}

impl KaraokePlayer {
    pub fn new(sr: f32) -> Self {
        let max_sync = (sr * 0.25) as usize; // up to 250 ms compensation
        Self {
            sr,
            track: None,
            playing: false,
            cursor: 0,
            separating: false,
            separate_progress: 0.0,
            pitch_l: PitchShifter::new(sr),
            pitch_r: PitchShifter::new(sr),
            sculptor: VocalSculptor::new(sr),
            duck_env: 0.0,
            stage_stream_active: false,
            sync_buf_l: vec![0.0; max_sync.max(512)],
            sync_buf_r: vec![0.0; max_sync.max(512)],
            sync_idx: 0,
        }
    }

    pub fn load_track(&mut self, track: KaraokeTrack) {
        self.track = Some(track);
        self.cursor = 0;
        self.playing = false;
        self.pitch_l.reset();
        self.pitch_r.reset();
        self.sculptor.reset();
        self.sync_buf_l.fill(0.0);
        self.sync_buf_r.fill(0.0);
    }

    pub fn install_stems(&mut self, vocals: Vec<f32>, backing: Vec<f32>) {
        if let Some(t) = self.track.as_mut() {
            let expected = t.total_frames * 2;
            if vocals.len() == expected && backing.len() == expected {
                t.stems_ready_frames = t.total_frames;
                t.vocals = Some(vocals.into_iter().map(f32_to_i16).collect());
                t.backing = Some(backing.into_iter().map(f32_to_i16).collect());
                // Free original f32 PCM immediately (~110 MB saved per song!)
                t.original.clear();
                t.original.shrink_to_fit();
            }
        }
        self.separating = false;
        self.separate_progress = 1.0;
    }

    /// Install a progressive 48 kHz stereo chunk from Studio MDX-Net so playback starts
    /// immediately on Chunk 1 (~2.7s) while subsequent chunks finish 2x ahead of playhead!
    pub fn install_stem_chunk(
        &mut self,
        start_frame: usize,
        vocals_chunk: &[f32],
        backing_chunk: &[f32],
        progress: f32,
        auto_play_on_first: bool,
    ) {
        if let Some(t) = self.track.as_mut() {
            let total_len = t.total_frames * 2;
            if t.vocals.is_none() {
                t.vocals = Some(vec![0_i16; total_len]);
                t.backing = Some(vec![0_i16; total_len]);
                t.stems_ready_frames = 0;
            }
            let start_idx = start_frame * 2;
            let copy_len = vocals_chunk
                .len()
                .min(backing_chunk.len())
                .min(total_len.saturating_sub(start_idx));
            if let (Some(voc), Some(bak)) = (t.vocals.as_mut(), t.backing.as_mut()) {
                for k in 0..copy_len {
                    voc[start_idx + k] = f32_to_i16(vocals_chunk[k]);
                    bak[start_idx + k] = f32_to_i16(backing_chunk[k]);
                }
            }
            let new_ready = (start_frame + copy_len / 2).min(t.total_frames);
            let was_zero = t.stems_ready_frames == 0;
            if new_ready > t.stems_ready_frames {
                t.stems_ready_frames = new_ready;
            }
            self.separate_progress = progress.clamp(0.0, 1.0);
            self.separating = progress < 0.999;
            // Free redundant original f32 buffer as soon as all stems are finalized (~110 MB saved!)
            if t.stems_ready_frames >= t.total_frames && !t.original.is_empty() {
                t.original.clear();
                t.original.shrink_to_fit();
            }
            if was_zero && auto_play_on_first && t.stems_ready_frames > 0 {
                self.playing = true;
            }
        }
    }

    pub fn seek_secs(&mut self, secs: f32) {
        if let Some(t) = &self.track {
            let max_f = t.frames().saturating_sub(1);
            self.cursor = ((secs.max(0.0) * self.sr) as usize).min(max_f);
        }
    }

    pub fn status(&self) -> KaraokeStatus {
        match &self.track {
            Some(t) => KaraokeStatus {
                loaded: true,
                track_name: t.name.clone(),
                track_artist: t.artist.clone(),
                track_thumbnail: t.thumbnail.clone(),
                duration_secs: t.frames() as f32 / self.sr,
                position_secs: self.cursor as f32 / self.sr,
                playing: self.playing,
                has_stems: t.stems_ready_frames > 0,
                separating: self.separating,
                separate_progress: self.separate_progress,
                stem_engine_label: String::new(),
                stage_stream_active: self.stage_stream_active,
                vocal_analysis: self.sculptor.last_analysis.clone(),
            },
            None => KaraokeStatus {
                separating: self.separating,
                separate_progress: self.separate_progress,
                stage_stream_active: self.stage_stream_active,
                vocal_analysis: self.sculptor.last_analysis.clone(),
                ..Default::default()
            },
        }
    }

    /// Generate 1 stereo frame:
    /// Accepts optional live Stage AI stems `(bl, br, vl, vr)` from YouTube / YouTube Music streaming,
    /// OR falls back to the loaded local karaoke track.
    /// Applies real-time `VocalSculptor` (Mute All / Male / Female / Rap / Singing), Key Transpose,
    /// Auto-Ducking, and Latency-Sync Delay Line for Bus A Virtual Mic.
    #[inline(always)]
    #[allow(clippy::too_many_arguments)]
    pub fn next_frame(
        &mut self,
        music_vol_db: f32,
        vocal_guide: f32,
        key_semitones: f32,
        ducking: f32,
        vocal_abs_level: f32,
        sync_delay_samples: usize,
        filter_mode: VocalFilterMode,
        filter_sensitivity: f32,
        live_stage_stems: Option<(f32, f32, f32, f32)>,
    ) -> ((f32, f32), (f32, f32)) {
        // Sidechain auto-ducking envelope from vocal
        let atk = 0.992_f32;
        let rel = 0.9996_f32;
        let c = if vocal_abs_level > self.duck_env { atk } else { rel };
        self.duck_env = c * self.duck_env + (1.0 - c) * vocal_abs_level;
        let duck_gain = if ducking > 0.01 && self.duck_env > 0.015 {
            let depth = ((self.duck_env - 0.015) * 14.0).clamp(0.0, 1.0);
            1.0 - depth * ducking.clamp(0.0, 0.85)
        } else {
            1.0
        };

        let (mut l, mut r) = (0.0_f32, 0.0_f32);
        if let Some((bl, br, vl, vr)) = live_stage_stems {
            self.stage_stream_active = true;
            let (sl, sr) = self.sculptor.process_sample(
                bl,
                br,
                vl,
                vr,
                filter_mode,
                vocal_guide,
                filter_sensitivity,
            );
            l = sl;
            r = sr;
        } else {
            self.stage_stream_active = false;
            if self.playing {
                if let Some(t) = &self.track {
                    let frames = t.frames();
                    if self.cursor < frames {
                        let i = self.cursor * 2;
                        if self.cursor < t.stems_ready_frames {
                            if let (Some(voc), Some(bak)) = (&t.vocals, &t.backing) {
                                let (sl, sr) = self.sculptor.process_sample(
                                    i16_to_f32(bak[i]),
                                    i16_to_f32(bak[i + 1]),
                                    i16_to_f32(voc[i]),
                                    i16_to_f32(voc[i + 1]),
                                    filter_mode,
                                    vocal_guide,
                                    filter_sensitivity,
                                );
                                l = sl;
                                r = sr;
                            }
                        } else if !self.separating && i + 1 < t.original.len() {
                            l = t.original[i];
                            r = t.original[i + 1];
                        } else {
                            // Waiting briefly for next MDX-Net chunk ahead of seek cursor -> hold cleanly
                            return ((0.0, 0.0), (0.0, 0.0));
                        }
                        self.cursor += 1;
                        if self.cursor >= frames {
                            self.cursor = 0;
                            self.playing = false;
                        }
                    }
                }
            }
        }

        if key_semitones.abs() > 0.05 {
            l = self.pitch_l.process(l, key_semitones);
            r = self.pitch_r.process(r, key_semitones);
        }

        let gain = db_to_lin(music_vol_db) * duck_gain;
        let dl = l * gain;
        let dr = r * gain;

        // Write into Latency-Sync delay line for Bus A Virtual Mic
        let len = self.sync_buf_l.len();
        let d = sync_delay_samples.min(len - 1);
        let rd = (self.sync_idx + len - d) % len;
        self.sync_buf_l[self.sync_idx] = dl;
        self.sync_buf_r[self.sync_idx] = dr;
        self.sync_idx = (self.sync_idx + 1) % len;
        let sl = if d == 0 { dl } else { self.sync_buf_l[rd] };
        let sr = if d == 0 { dr } else { self.sync_buf_r[rd] };

        ((dl, dr), (sl, sr))
    }
}

/// Decode any audio file (MP3, WAV, FLAC, OGG, M4A) to 48 kHz interleaved stereo f32.
pub fn decode_audio_to_48k_stereo(path: &Path) -> Result<KaraokeTrack> {
    let file = File::open(path).with_context(|| format!("Failed to open audio file {:?}", path))?;
    let mss = MediaSourceStream::new(Box::new(file), Default::default());

    let mut hint = Hint::new();
    if let Some(ext) = path.extension().and_then(|e| e.to_str()) {
        hint.with_extension(ext);
    }

    let mut probed = symphonia::default::get_probe()
        .format(&hint, mss, &FormatOptions::default(), &MetadataOptions::default())
        .context("Unsupported or corrupted audio format")?;

    let extract_meta_lyrics = |rev: &symphonia::core::meta::MetadataRevision| -> Option<String> {
        for tag in rev.tags() {
            let is_lyr = matches!(tag.std_key, Some(symphonia::core::meta::StandardTagKey::Lyrics))
                || tag.key.to_uppercase().contains("LYRIC")
                || tag.key.to_uppercase().contains("USLT");
            if is_lyr {
                let val = tag.value.to_string();
                if val.trim().len() >= 30 {
                    return Some(val);
                }
            }
        }
        None
    };
    let mut embedded_lyrics: Option<String> = probed
        .metadata
        .get()
        .and_then(|m| m.current().and_then(extract_meta_lyrics));
    if embedded_lyrics.is_none() {
        embedded_lyrics = probed
            .format
            .metadata()
            .current()
            .and_then(extract_meta_lyrics);
    }

    let mut format = probed.format;
    let track = format
        .default_track()
        .context("No audio track found in file")?;
    let track_id = track.id;
    let src_sr = track.codec_params.sample_rate.unwrap_or(48000);
    let channels = track.codec_params.channels.map(|c| c.count()).unwrap_or(2);

    let mut decoder = symphonia::default::get_codecs()
        .make(&track.codec_params, &DecoderOptions::default())
        .context("Failed to initialize audio decoder")?;

    let mut left = Vec::<f32>::new();
    let mut right = Vec::<f32>::new();
    let mut sample_buf: Option<SampleBuffer<f32>> = None;

    loop {
        let packet = match format.next_packet() {
            Ok(p) => p,
            Err(SymphoniaError::IoError(_)) | Err(SymphoniaError::ResetRequired) => break,
            Err(e) => return Err(e.into()),
        };
        if packet.track_id() != track_id {
            continue;
        }
        let decoded = match decoder.decode(&packet) {
            Ok(d) => d,
            Err(SymphoniaError::DecodeError(_)) => continue,
            Err(e) => return Err(e.into()),
        };
        let spec = *decoded.spec();
        let ch = spec.channels.count().max(1);
        let frames = decoded.frames();
        if sample_buf.as_ref().map(|b| b.capacity() < decoded.capacity() * ch).unwrap_or(true) {
            sample_buf = Some(SampleBuffer::<f32>::new(decoded.capacity() as u64, spec));
        }
        let buf = sample_buf.as_mut().unwrap();
        buf.copy_interleaved_ref(decoded);
        let samples = buf.samples();

        left.reserve(frames);
        right.reserve(frames);
        if ch == 1 {
            for &s in &samples[..frames] {
                left.push(s);
                right.push(s);
            }
        } else {
            for f in 0..frames {
                left.push(samples[f * ch]);
                right.push(samples[f * ch + 1]);
            }
        }
    }

    let (l48, r48) = if src_sr != 48000 {
        let mut rl = StreamingResampler::new(src_sr, 48000);
        let mut rr = StreamingResampler::new(src_sr, 48000);
        (rl.push(&left, true), rr.push(&right, true))
    } else {
        (left, right)
    };

    let n = l48.len().min(r48.len());
    let mut interleaved = Vec::with_capacity(n * 2);
    for i in 0..n {
        interleaved.push(l48[i]);
        interleaved.push(r48[i]);
    }

    let name = path
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("Karaoke Track")
        .to_string();

    let _ = channels;
    Ok(KaraokeTrack {
        name,
        artist: String::new(),
        thumbnail: String::new(),
        total_frames: n,
        original: interleaved,
        vocals: None,
        backing: None,
        stems_ready_frames: 0,
        embedded_lyrics,
    })
}
