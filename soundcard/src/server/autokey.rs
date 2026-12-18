//! SONAIRE Auto-Key Pro — 5-Tier Sequential Fallback Musical Key Detection Service (v4.5.0).
//! Copyright © 2026 BenniX Acoustic Labs. All Rights Reserved.
//!
//! Sequential Fallback Cascade (fastest + highest beat accuracy first):
//!   Tier 1 (0 ms)    : Explicit Beat Title Key Parser (`(Am)`, `[F#m]`, `Tone Nam ( C )`, `La thứ`)
//!                      — Checked FIRST because transposed Karaoke beats declare their own key!
//!   Tier 2 (~250 ms) : ReccoBeats Studio Audio Features API (Spotify/EchoNest `key`, `mode`, `tempo`)
//!   Tier 3 (~450 ms) : Deezer 30s Studio MP3 Preview -> In-Memory Symphonia Decode -> Pure Rust HPCP Chromagram
//!   Tier 4 (4.0 s)   : On-demand Live Speaker Digital Capture via Windows WASAPI Loopback -> Pure Rust HPCP
//!   Tier 5 (Safe)    : Chromatic fallback (never locks a wrong scale!)

use serde_json::Value;

use crate::dsp::autotune::AutoTuneScale;
use crate::dsp::karaoke::decode_audio_bytes_to_mono;
use crate::dsp::key_detect::{
    DetectedKeyResult, detect_key_from_pcm, format_key_label, parse_key_from_title,
};
use crate::server::lyrics::clean_karaoke_title;

fn url_encode(s: &str) -> String {
    let mut out = String::with_capacity(s.len() * 2);
    for b in s.as_bytes() {
        match *b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(*b as char);
            }
            b' ' => out.push_str("%20"),
            _ => out.push_str(&format!("%{:02X}", b)),
        }
    }
    out
}

fn curl_get_bytes(url: &str, max_secs: u32) -> Option<Vec<u8>> {
    let max_s = max_secs.clamp(3, 12).to_string();
    let mut cmd = std::process::Command::new("curl.exe");
    cmd.args([
        "-sSL",
        "--connect-timeout",
        "5",
        "--max-time",
        &max_s,
        "-H",
        "User-Agent: SONAIRE-by-BenniX/4.5.0",
        "-H",
        "Accept: application/json, audio/mpeg, */*",
        url,
    ]);
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x08000000);
    }
    let out = cmd.output().ok()?;
    if !out.status.success() || out.stdout.is_empty() {
        return None;
    }
    Some(out.stdout)
}

fn curl_get_json(url: &str, max_secs: u32) -> Option<Value> {
    let bytes = curl_get_bytes(url, max_secs)?;
    serde_json::from_slice(&bytes).ok()
}

/// Fold Vietnamese diacritics & punctuation to lowercase ASCII tokens for robust title/artist matching.
fn fold_vn_ascii(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for ch in input.chars() {
        let mapped = match ch {
            'á' | 'à' | 'ả' | 'ã' | 'ạ' | 'ă' | 'ắ' | 'ằ' | 'ẳ' | 'ẵ' | 'ặ' | 'â' | 'ấ'
            | 'ầ' | 'ẩ' | 'ẫ' | 'ậ' | 'Á' | 'À' | 'Ả' | 'Ã' | 'Ạ' | 'Ă' | 'Ắ' | 'Ằ' | 'Ẳ'
            | 'Ẵ' | 'Ặ' | 'Â' | 'Ấ' | 'Ầ' | 'Ẩ' | 'Ẫ' | 'Ậ' => 'a',
            'đ' | 'Đ' => 'd',
            'é' | 'è' | 'ẻ' | 'ẽ' | 'ẹ' | 'ê' | 'ế' | 'ề' | 'ể' | 'ễ' | 'ệ' | 'É' | 'È'
            | 'Ẻ' | 'Ẽ' | 'Ẹ' | 'Ê' | 'Ế' | 'Ề' | 'Ể' | 'Ễ' | 'Ệ' => 'e',
            'í' | 'ì' | 'ỉ' | 'ĩ' | 'ị' | 'Í' | 'Ì' | 'Ỉ' | 'Ĩ' | 'Ị' => 'i',
            'ó' | 'ò' | 'ỏ' | 'õ' | 'ọ' | 'ô' | 'ố' | 'ồ' | 'ổ' | 'ỗ' | 'ộ' | 'ơ' | 'ớ'
            | 'ờ' | 'ở' | 'ỡ' | 'ợ' | 'Ó' | 'Ò' | 'Ỏ' | 'Õ' | 'Ọ' | 'Ô' | 'Ố' | 'Ồ' | 'Ổ'
            | 'Ỗ' | 'Ộ' | 'Ơ' | 'Ớ' | 'Ờ' | 'Ở' | 'Ỡ' | 'Ợ' => 'o',
            'ú' | 'ù' | 'ủ' | 'ũ' | 'ụ' | 'ư' | 'ứ' | 'ừ' | 'ử' | 'ữ' | 'ự' | 'Ú' | 'Ù'
            | 'Ủ' | 'Ũ' | 'Ụ' | 'Ư' | 'Ứ' | 'Ừ' | 'Ử' | 'Ữ' | 'Ự' => 'u',
            'ý' | 'ỳ' | 'ỷ' | 'ỹ' | 'ỵ' | 'Ý' | 'Ỳ' | 'Ỷ' | 'Ỹ' | 'Ỵ' => 'y',
            c if c.is_ascii_alphanumeric() => c.to_ascii_lowercase(),
            _ => ' ',
        };
        out.push(mapped);
    }
    out
}

fn tokenize(s: &str) -> Vec<String> {
    fold_vn_ascii(s)
        .split_whitespace()
        .filter(|w| !w.is_empty())
        .map(|w| w.to_string())
        .collect()
}

/// Score a catalog search candidate against our cleaned query.
/// Strongly prefers official studio recordings matching title & artist over karaoke/remix/cover versions!
pub fn score_catalog_candidate(
    query: &str,
    cand_title: &str,
    cand_artist: &str,
    popularity_bonus: i32,
) -> i32 {
    let q_words = tokenize(query);
    if q_words.is_empty() {
        return -100;
    }
    let t_fold = fold_vn_ascii(cand_title);
    let a_fold = fold_vn_ascii(cand_artist);
    let combined = format!("{} {}", t_fold, a_fold);
    let c_words = tokenize(&combined);
    let t_words = tokenize(&t_fold);

    let mut matched = 0usize;
    let mut title_matched = 0usize;
    for qw in &q_words {
        if c_words.iter().any(|cw| cw == qw) {
            matched += 1;
            if t_words.iter().any(|tw| tw == qw) {
                title_matched += 1;
            }
        }
    }

    if matched == 0 {
        return -50;
    }

    let coverage = (matched * 100) / q_words.len().max(1);
    let title_cov = (title_matched * 60) / q_words.len().max(1);
    let mut score = coverage as i32 + title_cov as i32 + popularity_bonus.clamp(0, 25);

    // Exact phrase bonus if normalized title equals or contains normalized query
    let q_joined = q_words.join(" ");
    let t_joined = t_words.join(" ");
    if t_joined == q_joined {
        score += 45;
    } else if !q_joined.is_empty() && (t_joined.contains(&q_joined) || q_joined.contains(&t_joined))
    {
        score += 18;
    }

    // Penalize unofficial remixes/covers/karaoke/sped-up unless the query itself asked for them
    let bad_tags = [
        "karaoke",
        "remix",
        "sped up",
        "slowed",
        "nightcore",
        "8d",
        "instrumental",
        "tribute",
        "cover",
        "lofi",
        "piano version",
        "guitar version",
        "live",
    ];
    for tag in bad_tags {
        if t_fold.contains(tag) && !q_joined.contains(tag) {
            score -= 28;
        }
    }

    score
}

/// Tier 2: Query ReccoBeats Studio API (official Spotify/EchoNest key, mode, tempo).
fn fetch_reccobeats_key(query: &str) -> Option<DetectedKeyResult> {
    let url = format!(
        "https://api.reccobeats.com/v1/track/search?searchText={}",
        url_encode(query)
    );
    let search = curl_get_json(&url, 6)?;
    let items = search
        .get("content")
        .and_then(|v| v.as_array())
        .or_else(|| search.as_array())?;
    if items.is_empty() {
        return None;
    }

    let mut best: Option<(i32, String, String)> = None;
    for item in items.iter().take(12) {
        let Some(id) = item.get("id").and_then(|v| v.as_str()) else {
            continue;
        };
        let title = item
            .get("trackTitle")
            .or_else(|| item.get("title"))
            .and_then(|v| v.as_str())
            .unwrap_or("");
        let artists = item
            .get("artists")
            .and_then(|v| v.as_array())
            .map(|arr| {
                arr.iter()
                    .filter_map(|a| a.get("name").and_then(|n| n.as_str()))
                    .collect::<Vec<_>>()
                    .join(", ")
            })
            .unwrap_or_default();
        let pop = item
            .get("popularity")
            .and_then(|v| v.as_i64())
            .unwrap_or(0) as i32;
        let pop_bonus = (pop / 4).clamp(0, 25);

        let sc = score_catalog_candidate(query, title, &artists, pop_bonus);
        if sc < 55 {
            continue;
        }
        let label = if artists.is_empty() {
            title.to_string()
        } else {
            format!("{} — {}", title, artists)
        };
        if best.as_ref().map(|b| sc > b.0).unwrap_or(true) {
            best = Some((sc, id.to_string(), label));
        }
    }

    let (best_sc, track_id, matched_label) = best?;
    let feat_url = format!(
        "https://api.reccobeats.com/v1/track/{}/audio-features",
        url_encode(&track_id)
    );
    let feat = curl_get_json(&feat_url, 6)?;

    let key_i = feat.get("key").and_then(|v| v.as_i64())?;
    if !(0..=11).contains(&key_i) {
        return None;
    }
    let mode_i = feat.get("mode").and_then(|v| v.as_i64()).unwrap_or(1);
    let tempo = feat
        .get("tempo")
        .and_then(|v| v.as_f64())
        .map(|t| (t as f32 * 10.0).round() / 10.0)
        .filter(|&t| (40.0..=240.0).contains(&t));

    let root = key_i as u8;
    let scale = if mode_i == 0 {
        AutoTuneScale::Minor
    } else {
        AutoTuneScale::Major
    };
    let conf = ((best_sc as f32 / 180.0).clamp(0.72, 0.96) * 100.0).round() / 100.0;

    Some(DetectedKeyResult {
        ok: true,
        key_root: root,
        scale,
        key_label: format_key_label(root, scale),
        bpm: tempo,
        confidence: conf,
        source: "ReccoBeats Studio".to_string(),
        matched_track: matched_label,
    })
}

/// Tier 3: Query Deezer Public Search -> download 30s studio MP3 preview -> Pure Rust HPCP Chromagram!
fn fetch_deezer_preview_key(query: &str) -> Option<DetectedKeyResult> {
    let url = format!(
        "https://api.deezer.com/search?q={}&limit=6",
        url_encode(query)
    );
    let search = curl_get_json(&url, 6)?;
    let items = search.get("data").and_then(|v| v.as_array())?;
    if items.is_empty() {
        return None;
    }

    let mut best: Option<(i32, String, String)> = None;
    for item in items.iter().take(6) {
        let preview = item
            .get("preview")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .trim();
        if !preview.starts_with("http") {
            continue;
        }
        let title = item.get("title").and_then(|v| v.as_str()).unwrap_or("");
        let artist = item
            .get("artist")
            .and_then(|a| a.get("name"))
            .and_then(|v| v.as_str())
            .unwrap_or("");
        let rank = item.get("rank").and_then(|v| v.as_i64()).unwrap_or(0);
        let pop_bonus = ((rank / 50_000) as i32).clamp(0, 20);
        let sc = score_catalog_candidate(query, title, artist, pop_bonus);
        if sc < 45 {
            continue;
        }
        let label = if artist.is_empty() {
            title.to_string()
        } else {
            format!("{} — {}", title, artist)
        };
        if best.as_ref().map(|b| sc > b.0).unwrap_or(true) {
            best = Some((sc, preview.to_string(), label));
        }
    }

    let (_, preview_url, matched_label) = best?;
    let mp3_bytes = curl_get_bytes(&preview_url, 8)?;
    if mp3_bytes.len() < 8_000 {
        return None;
    }
    let (mono, sr) = decode_audio_bytes_to_mono(mp3_bytes, "mp3", 30.0).ok()?;
    let mut res = detect_key_from_pcm(&mono, sr, "Deezer Audio DSP");
    res.matched_track = matched_label;
    if res.ok { Some(res) } else { None }
}

/// Run the full sequential Auto-Key lookup cascade for a Karaoke song title / user query.
pub fn detect_song_key_sequential(title: &str, raw_query: Option<&str>) -> DetectedKeyResult {
    // Tier 1 (0 ms): Explicit key declared inside the beat title itself (highest priority for transposed beats!)
    if let Some(hit) = parse_key_from_title(title) {
        return hit;
    }

    let cleaned_title = clean_karaoke_title(title);
    let cleaned_user = raw_query.map(clean_karaoke_title).unwrap_or_default();

    let mut queries: Vec<String> = Vec::new();
    let mut push_q = |q: String| {
        let qt = q.trim().to_string();
        if qt.chars().count() >= 2
            && !queries.iter().any(|x| x.eq_ignore_ascii_case(&qt))
        {
            queries.push(qt);
        }
    };

    push_q(cleaned_title.clone());
    push_q(cleaned_user);
    if let Some((_, right)) = cleaned_title.split_once(" - ") {
        push_q(right.to_string());
    }
    if queries.is_empty() {
        return DetectedKeyResult::chromatic_fallback("Chưa nhập tên bài hát");
    }

    // Tier 2 (~250 ms): ReccoBeats Studio Audio Features (Spotify/EchoNest database)
    for q in queries.iter().take(2) {
        if let Some(hit) = fetch_reccobeats_key(q) {
            return hit;
        }
    }

    // Tier 3 (~450 ms): Deezer 30s MP3 Preview -> In-Memory Symphonia -> Pure Rust HPCP Chromagram
    for q in queries.iter().take(2) {
        if let Some(hit) = fetch_deezer_preview_key(q) {
            return hit;
        }
    }

    // Tier 5 (Safe Fallback): Never lock a guessed scale — stay on Chromatic & invite 4s Live Listen
    DetectedKeyResult::chromatic_fallback(
        "Chưa rõ tone online — giữ Chromatic (bấm Dò nhạc 4s để nghe beat)",
    )
}

/// Tier 4 (On-demand): Listen directly to 4 seconds of system playback via Windows WASAPI Loopback
/// and analyze the real playing beat (works on transposed YouTube, Spotify, or any browser tab!).
pub fn listen_live_beat_key(
    preferred_render: Option<&str>,
    duration_secs: f32,
) -> DetectedKeyResult {
    let dur = duration_secs.clamp(2.5, 5.5);

    #[cfg(target_os = "windows")]
    {
        match crate::engine::wasapi_ll::capture_system_loopback(preferred_render, dur) {
            Ok((pcm, sr, dev_name)) => {
                if pcm.len() < sr as usize {
                    return DetectedKeyResult::chromatic_fallback(
                        "Không thu được đủ tín hiệu loa — hãy bật nhạc rồi thử lại",
                    );
                }
                let energy: f32 = pcm.iter().map(|&x| x * x).sum();
                let rms = (energy / pcm.len() as f32).sqrt();
                if rms < 0.0012 {
                    return DetectedKeyResult::chromatic_fallback(
                        "Chưa nghe thấy nhạc phát ra loa — bấm Play beat rồi dò lại",
                    );
                }
                let src_label = format!("Nghe beat trực tiếp ({:.0}s)", dur);
                let mut res = detect_key_from_pcm(&pcm, sr, &src_label);
                res.matched_track = dev_name;
                res
            }
            Err(e) => DetectedKeyResult::chromatic_fallback(&format!(
                "Không thể nghe loa trực tiếp: {}",
                e
            )),
        }
    }

    #[cfg(not(target_os = "windows"))]
    {
        let _ = (preferred_render, dur);
        DetectedKeyResult::chromatic_fallback("Nghe beat WASAPI Loopback chỉ hỗ trợ Windows")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn title_key_takes_immediate_priority_without_network() {
        let res = detect_song_key_sequential(
            "Karaoke Nàng Thơ Tone Nam (Am) | Beat Chuẩn",
            Some("Nàng Thơ"),
        );
        assert!(res.ok);
        assert_eq!(res.key_root, 9); // A
        assert_eq!(res.scale, AutoTuneScale::Minor);
        assert_eq!(res.source, "Tiêu đề Beat");
    }

    #[test]
    fn scores_official_studio_tracks_above_covers_and_remixes() {
        let official = score_catalog_candidate("Ed Sheeran - Perfect", "Perfect", "Ed Sheeran", 22);
        let remix = score_catalog_candidate(
            "Ed Sheeran - Perfect",
            "Perfect (Sped Up Remix)",
            "Random DJ",
            5,
        );
        let vn_official = score_catalog_candidate(
            "Cắt Đôi Nỗi Sầu",
            "Cắt Đôi Nỗi Sầu",
            "Tăng Duy Tân",
            18,
        );
        let vn_karaoke = score_catalog_candidate(
            "Cắt Đôi Nỗi Sầu",
            "Cat Doi Noi Sau (Karaoke Version)",
            "Karaoke Cover",
            2,
        );
        assert!(official > remix + 40, "official={} remix={}", official, remix);
        assert!(
            vn_official > vn_karaoke + 25,
            "vn_official={} vn_karaoke={}",
            vn_official,
            vn_karaoke
        );
    }

    #[test]
    fn empty_title_returns_safe_chromatic_fallback() {
        let res = detect_song_key_sequential("   ", None);
        assert!(!res.ok);
        assert_eq!(res.scale, AutoTuneScale::Chromatic);
    }
}
