//! Ultra-Light Local Karaoke Backing Track Deck (v4.0.0):
//! - Decodes local MP3 / WAV / FLAC / OGG / M4A karaoke beats via Symphonia into compact 16-bit 48 kHz stereo
//! - Real-time Stereo Key Transpose (±6 semitones)
//! - Auto-Ducking sidechain from live vocal envelope
//! - Sample-accurate Latency-Sync Delay Line for Bus A Virtual Mic (matches SONAIRE Core 10.0 ms hop!)

use std::fs::File;
use std::io::Cursor;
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
use super::key_detect::{DetectedKeyResult, detect_key_from_pcm};
use crate::engine::resampler::StreamingResampler;

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct KaraokeStatus {
    pub loaded: bool,
    pub track_name: String,
    pub duration_secs: f32,
    pub position_secs: f32,
    pub playing: bool,
}

pub struct KaraokeTrack {
    pub name: String,
    pub total_frames: usize,
    /// Compact 16-bit 48 kHz stereo PCM `[L0, R0, L1, R1, ...]` (2x lighter than f32!)
    pub pcm_i16: Vec<i16>,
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

/// Real-time Local Karaoke Beat Playback & Latency-Sync Engine (runs in DSP worker thread).
pub struct KaraokePlayer {
    sr: f32,
    pub track: Option<KaraokeTrack>,
    pub playing: bool,
    pub cursor: usize,
    pitch_l: PitchShifter,
    pitch_r: PitchShifter,
    duck_env: f32,
    sync_buf_l: Vec<f32>,
    sync_buf_r: Vec<f32>,
    sync_idx: usize,
}

impl KaraokePlayer {
    pub fn new(sr: f32) -> Self {
        let max_sync = (sr * 0.25) as usize;
        Self {
            sr,
            track: None,
            playing: false,
            cursor: 0,
            pitch_l: PitchShifter::new(sr),
            pitch_r: PitchShifter::new(sr),
            duck_env: 0.0,
            sync_buf_l: vec![0.0; max_sync.max(512)],
            sync_buf_r: vec![0.0; max_sync.max(512)],
            sync_idx: 0,
        }
    }

    pub fn load_track(&mut self, track: KaraokeTrack) {
        self.track = Some(track);
        self.cursor = 0;
        self.playing = true;
        self.pitch_l.reset();
        self.pitch_r.reset();
        self.sync_buf_l.fill(0.0);
        self.sync_buf_r.fill(0.0);
    }

    pub fn unload(&mut self) {
        self.track = None;
        self.cursor = 0;
        self.playing = false;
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
                duration_secs: t.frames() as f32 / self.sr,
                position_secs: self.cursor as f32 / self.sr,
                playing: self.playing,
            },
            None => KaraokeStatus::default(),
        }
    }

    #[inline(always)]
    pub fn next_frame(
        &mut self,
        music_vol_db: f32,
        key_semitones: f32,
        ducking: f32,
        vocal_abs_level: f32,
        sync_delay_samples: usize,
    ) -> ((f32, f32), (f32, f32)) {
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
        if self.playing {
            if let Some(t) = &self.track {
                let frames = t.frames();
                if self.cursor < frames {
                    let i = self.cursor * 2;
                    l = i16_to_f32(t.pcm_i16[i]);
                    r = i16_to_f32(t.pcm_i16[i + 1]);
                    self.cursor += 1;
                    if self.cursor >= frames {
                        self.cursor = 0;
                        self.playing = false;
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

/// Decode any local audio file (MP3, WAV, FLAC, OGG, M4A) to compact 48 kHz 16-bit stereo PCM.
pub fn decode_audio_to_48k_stereo(path: &Path) -> Result<KaraokeTrack> {
    let file = File::open(path).with_context(|| format!("Failed to open audio file {:?}", path))?;
    let mss = MediaSourceStream::new(Box::new(file), Default::default());

    let mut hint = Hint::new();
    if let Some(ext) = path.extension().and_then(|e| e.to_str()) {
        hint.with_extension(ext);
    }

    let probed = symphonia::default::get_probe()
        .format(&hint, mss, &FormatOptions::default(), &MetadataOptions::default())
        .context("Unsupported or corrupted audio format")?;

    let mut format = probed.format;
    let track = format
        .default_track()
        .context("No audio track found in file")?;
    let track_id = track.id;
    let src_sr = track.codec_params.sample_rate.unwrap_or(48000);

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
        let buf = sample_buf.get_or_insert_with(|| SampleBuffer::new(decoded.capacity() as u64, spec));
        buf.copy_interleaved_ref(decoded);
        let samples = buf.samples();
        for frame in samples.chunks_exact(ch) {
            left.push(frame[0]);
            right.push(if ch > 1 { frame[1] } else { frame[0] });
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
    let mut pcm_i16 = Vec::with_capacity(n * 2);
    for i in 0..n {
        pcm_i16.push(f32_to_i16(l48[i]));
        pcm_i16.push(f32_to_i16(r48[i]));
    }

    let name = path
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("Karaoke Beat")
        .to_string();

    Ok(KaraokeTrack {
        name,
        total_frames: n,
        pcm_i16,
    })
}

/// Analyze the musical Key & Scale of an already-decoded 48 kHz stereo `KaraokeTrack` in <8 ms!
pub fn analyze_karaoke_track_key(track: &KaraokeTrack) -> DetectedKeyResult {
    let total = track.frames();
    if total < 48_000 {
        return DetectedKeyResult::chromatic_fallback("File beat quá ngắn");
    }
    // Sample up to 35 seconds starting around 15% into the track (skips silent intro/count-in!)
    let start_frame = ((total as f32 * 0.15) as usize).min(total.saturating_sub(48_000 * 6));
    let max_frames = (48_000 * 35).min(total - start_frame);
    let mut mono = Vec::with_capacity(max_frames);
    for f in start_frame..(start_frame + max_frames) {
        let i = f * 2;
        let l = i16_to_f32(track.pcm_i16[i]);
        let r = i16_to_f32(track.pcm_i16[i + 1]);
        mono.push(0.5 * (l + r));
    }
    let mut res = detect_key_from_pcm(&mono, 48_000, "Phân tích sóng âm Beat");
    res.matched_track = track.name.clone();
    res
}

/// Strip leading ID3v2 tag (including empty 0-byte ID3v2.4 tags on Deezer MP3 previews that trip Symphonia 0.5).
fn strip_leading_id3v2(bytes: Vec<u8>) -> Vec<u8> {
    if bytes.len() >= 10 && &bytes[0..3] == b"ID3" {
        let flags = bytes[5];
        let syncsafe = (((bytes[6] & 0x7F) as usize) << 21)
            | (((bytes[7] & 0x7F) as usize) << 14)
            | (((bytes[8] & 0x7F) as usize) << 7)
            | ((bytes[9] & 0x7F) as usize);
        let footer = if (flags & 0x10) != 0 { 10 } else { 0 };
        let mut start = (10 + syncsafe + footer).min(bytes.len());
        // Advance to first valid MPEG frame sync (0xFF 0xE0..0xFF) within a small window if needed
        if start + 1 < bytes.len() && !(bytes[start] == 0xFF && (bytes[start + 1] & 0xE0) == 0xE0) {
            let scan_end = (start + 4096).min(bytes.len().saturating_sub(1));
            if let Some(rel) = (start..scan_end)
                .position(|i| bytes[i] == 0xFF && (bytes[i + 1] & 0xE0) == 0xE0)
            {
                start += rel;
            }
        }
        if start > 0 && start < bytes.len() {
            return bytes[start..].to_vec();
        }
    }
    bytes
}

/// Decode an in-memory audio clip (e.g., Deezer 30s studio MP3 preview) to mono `f32` PCM.
/// Zero temp files, runs in ~10-15 ms via `symphonia`!
pub fn decode_audio_bytes_to_mono(
    bytes: Vec<u8>,
    ext_hint: &str,
    max_secs: f32,
) -> Result<(Vec<f32>, u32)> {
    let clean_bytes = if ext_hint.eq_ignore_ascii_case("mp3") || bytes.starts_with(b"ID3") {
        strip_leading_id3v2(bytes)
    } else {
        bytes
    };
    let cursor = Cursor::new(clean_bytes);
    let mss = MediaSourceStream::new(Box::new(cursor), Default::default());

    let mut hint = Hint::new();
    if !ext_hint.is_empty() {
        hint.with_extension(ext_hint);
    }

    let probed = symphonia::default::get_probe()
        .format(
            &hint,
            mss,
            &FormatOptions::default(),
            &MetadataOptions::default(),
        )
        .context("Failed to probe in-memory audio clip")?;

    let mut format = probed.format;
    let track = format
        .default_track()
        .context("No audio track found in preview clip")?;
    let track_id = track.id;
    let src_sr = track.codec_params.sample_rate.unwrap_or(44_100);
    let max_samples = ((src_sr as f32 * max_secs.clamp(4.0, 35.0)) as usize).max(src_sr as usize);

    let mut decoder = symphonia::default::get_codecs()
        .make(&track.codec_params, &DecoderOptions::default())
        .context("Failed to initialize preview decoder")?;

    let mut mono = Vec::with_capacity(max_samples.min(44_100 * 32));
    let mut sample_buf: Option<SampleBuffer<f32>> = None;

    while mono.len() < max_samples {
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
        let inv_ch = 1.0 / ch as f32;
        let buf = sample_buf.get_or_insert_with(|| SampleBuffer::new(decoded.capacity() as u64, spec));
        buf.copy_interleaved_ref(decoded);
        let samples = buf.samples();
        for frame in samples.chunks_exact(ch) {
            let mut sum = 0.0_f32;
            for &s in frame {
                sum += s;
            }
            mono.push(sum * inv_ch);
            if mono.len() >= max_samples {
                break;
            }
        }
    }

    Ok((mono, src_sr))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strips_empty_id3v24_header_to_mpeg_sync() {
        let raw = vec![
            b'I', b'D', b'3', 0x04, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0xFF, 0xFB, 0x90, 0x64,
        ];
        let cleaned = strip_leading_id3v2(raw);
        assert_eq!(cleaned, vec![0xFF, 0xFB, 0x90, 0x64]);
    }
}
