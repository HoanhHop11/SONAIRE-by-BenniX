//! SONAIRE by BenniX — Real-Time Synced Karaoke Lyrics Engine (LRCLIB + LRC Parser).
//! Fetches millisecond-synced `.lrc` lyrics cleanly via native OS `curl` (zero extra TLS deps)
//! with intelligent YouTube/Spotify title normalization (strips MV/4K/Official/Lyrics tags).

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LyricLine {
    pub time_ms: u64,
    pub end_ms: u64,
    pub text: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LyricsResponse {
    pub ok: bool,
    pub synced: bool,
    pub track_name: String,
    pub artist_name: String,
    pub duration_secs: f32,
    pub source: String,
    pub lines: Vec<LyricLine>,
    pub plain_lyrics: String,
}

#[derive(Deserialize)]
struct LrcLibItem {
    #[serde(rename = "trackName")]
    track_name: Option<String>,
    #[serde(rename = "artistName")]
    artist_name: Option<String>,
    duration: Option<f32>,
    #[serde(rename = "syncedLyrics")]
    synced_lyrics: Option<String>,
    #[serde(rename = "plainLyrics")]
    plain_lyrics: Option<String>,
}

/// Clean noisy YouTube/Spotify titles such as:
/// `"SƠN TÙNG M-TP | CHẠY NGAY ĐI | OFFICIAL MUSIC VIDEO (4K)"` -> `"SƠN TÙNG M-TP CHẠY NGAY ĐI"`
pub fn clean_song_query(raw: &str) -> String {
    let mut s = raw.to_string();
    // Strip common bracketed noise like [Official MV], (Lyrics Video), (Audio), [4K]
    for (open, close) in [('(', ')'), ('[', ']'), ('【', '】')] {
        while let Some(i) = s.find(open) {
            if let Some(j) = s[i..].find(close) {
                let inner = s[i + open.len_utf8()..i + j].to_lowercase();
                if inner.contains("official")
                    || inner.contains("mv")
                    || inner.contains("lyric")
                    || inner.contains("audio")
                    || inner.contains("video")
                    || inner.contains("karaoke")
                    || inner.contains("4k")
                    || inner.contains("hd")
                    || inner.contains("prod")
                    || inner.contains("visualizer")
                {
                    s.replace_range(i..i + j + close.len_utf8(), " ");
                    continue;
                }
            }
            break;
        }
    }
    for junk in [
        "OFFICIAL MUSIC VIDEO",
        "Official Music Video",
        "Official MV",
        "OFFICIAL MV",
        "Official Audio",
        "Official Video",
        "Lyrics Video",
        "Lyric Video",
        "- YouTube",
        "| YouTube",
        "• Spotify",
        "|",
    ] {
        s = s.replace(junk, " ");
    }
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Parse standard `[mm:ss.xx] Lyric text` timestamps into ordered `LyricLine` items.
pub fn parse_lrc(lrc: &str, duration_secs: f32) -> Vec<LyricLine> {
    let mut out: Vec<LyricLine> = Vec::new();
    for raw_line in lrc.lines() {
        let mut rest = raw_line.trim();
        if rest.is_empty() {
            continue;
        }
        let mut times: Vec<u64> = Vec::new();
        while rest.starts_with('[') {
            if let Some(end) = rest.find(']') {
                let tag = &rest[1..end];
                if let Some(ms) = parse_lrc_timestamp(tag) {
                    times.push(ms);
                    rest = rest[end + 1..].trim_start();
                    continue;
                }
            }
            break;
        }
        if times.is_empty() {
            continue;
        }
        // Strip inline enhanced-LRC `<mm:ss.xx>` tags while keeping text crisp
        let clean_txt = strip_inline_lrc_tags(rest);
        for t in times {
            out.push(LyricLine {
                time_ms: t,
                end_ms: t + 4000,
                text: clean_txt.clone(),
            });
        }
    }
    out.sort_by_key(|l| l.time_ms);
    let dur_ms = (duration_secs.max(0.0) * 1000.0) as u64;
    for i in 0..out.len() {
        let next_t = if i + 1 < out.len() {
            out[i + 1].time_ms
        } else if dur_ms > out[i].time_ms {
            dur_ms
        } else {
            out[i].time_ms + 5000
        };
        out[i].end_ms = next_t.max(out[i].time_ms + 400);
    }
    out
}

fn parse_lrc_timestamp(tag: &str) -> Option<u64> {
    let (m_str, s_str) = tag.split_once(':')?;
    let mins: u64 = m_str.trim().parse().ok()?;
    let secs: f64 = s_str.trim().parse().ok()?;
    Some(mins * 60_000 + (secs * 1000.0).round() as u64)
}

fn strip_inline_lrc_tags(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut in_tag = false;
    for ch in s.chars() {
        if ch == '<' {
            in_tag = true;
        } else if ch == '>' && in_tag {
            in_tag = false;
        } else if !in_tag {
            out.push(ch);
        }
    }
    out.trim().to_string()
}

fn percent_encode(input: &str) -> String {
    let mut out = String::with_capacity(input.len() * 2);
    for &b in input.as_bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(b as char);
            }
            b' ' => out.push('+'),
            _ => {
                use std::fmt::Write;
                let _ = write!(&mut out, "%{:02X}", b);
            }
        }
    }
    out
}

pub fn search_synced_lyrics(raw_query: &str, artist_hint: Option<&str>) -> LyricsResponse {
    let cleaned = clean_song_query(raw_query);
    let full_q = match artist_hint {
        Some(a) if !a.trim().is_empty() && !cleaned.to_lowercase().contains(&a.to_lowercase()) => {
            format!("{} {}", cleaned, a.trim())
        }
        _ => cleaned.clone(),
    };

    if full_q.trim().is_empty() {
        return LyricsResponse {
            ok: false,
            synced: false,
            track_name: String::new(),
            artist_name: String::new(),
            duration_secs: 0.0,
            source: "none".to_string(),
            lines: Vec::new(),
            plain_lyrics: String::new(),
        };
    }

    let url = format!("https://lrclib.net/api/search?q={}", percent_encode(&full_q));
    let curl_bin = if cfg!(target_os = "windows") {
        "curl.exe"
    } else {
        "curl"
    };

    let mut cmd = std::process::Command::new(curl_bin);
    cmd.args([
        "-sS",
        "-L",
        "-m",
        "6",
        "-A",
        "SONAIRE-by-BenniX/2.1.0 (https://bennix.audio)",
        &url,
    ]);
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x08000000);
    }

    let Ok(out) = cmd.output() else {
        return empty_lyrics(&cleaned);
    };
    if !out.status.success() {
        return empty_lyrics(&cleaned);
    }

    let Ok(items) = serde_json::from_slice::<Vec<LrcLibItem>>(&out.stdout) else {
        return empty_lyrics(&cleaned);
    };

    // Prioritize items with real syncedLyrics first!
    let best = items
        .iter()
        .find(|it| {
            it.synced_lyrics
                .as_deref()
                .map(|s| !s.trim().is_empty())
                .unwrap_or(false)
        })
        .or_else(|| items.first());

    let Some(item) = best else {
        return empty_lyrics(&cleaned);
    };

    let dur = item.duration.unwrap_or(240.0);
    let track = item.track_name.clone().unwrap_or_else(|| cleaned.clone());
    let artist = item.artist_name.clone().unwrap_or_default();
    let plain = item.plain_lyrics.clone().unwrap_or_default();

    if let Some(synced_str) = item.synced_lyrics.as_deref() {
        let lines = parse_lrc(synced_str, dur);
        if !lines.is_empty() {
            return LyricsResponse {
                ok: true,
                synced: true,
                track_name: track,
                artist_name: artist,
                duration_secs: dur,
                source: "LRCLIB Synced".to_string(),
                lines,
                plain_lyrics: plain,
            };
        }
    }

    // Fallback: convert plain lyrics into evenly-spaced readable lines
    let plain_lines: Vec<LyricLine> = plain
        .lines()
        .map(|l| l.trim())
        .filter(|l| !l.is_empty())
        .enumerate()
        .map(|(idx, txt)| LyricLine {
            time_ms: idx as u64 * 4500,
            end_ms: (idx as u64 + 1) * 4500,
            text: txt.to_string(),
        })
        .collect();

    LyricsResponse {
        ok: !plain_lines.is_empty(),
        synced: false,
        track_name: track,
        artist_name: artist,
        duration_secs: dur,
        source: "LRCLIB Plain".to_string(),
        lines: plain_lines,
        plain_lyrics: plain,
    }
}

fn empty_lyrics(title: &str) -> LyricsResponse {
    LyricsResponse {
        ok: false,
        synced: false,
        track_name: title.to_string(),
        artist_name: String::new(),
        duration_secs: 0.0,
        source: "not_found".to_string(),
        lines: Vec::new(),
        plain_lyrics: String::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cleans_youtube_mv_titles_cleanly() {
        let q = clean_song_query("SƠN TÙNG M-TP | CHẠY NGAY ĐI | OFFICIAL MUSIC VIDEO (4K)");
        assert_eq!(q, "SƠN TÙNG M-TP CHẠY NGAY ĐI");
    }

    #[test]
    fn parses_lrc_timestamps_accurately() {
        let sample = "[00:12.50] Từng phút cứ mãi trôi qua\n[00:16.00] Chạy ngay đi trước khi";
        let lines = parse_lrc(sample, 240.0);
        assert_eq!(lines.len(), 2);
        assert_eq!(lines[0].time_ms, 12_500);
        assert_eq!(lines[0].end_ms, 16_000);
        assert_eq!(lines[0].text, "Từng phút cứ mãi trôi qua");
        assert_eq!(lines[1].time_ms, 16_000);
    }
}
