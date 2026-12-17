//! SONAIRE by BenniX — Native Rust YouTube Song Search & Authenticated Stream Downloader.
//!
//! Enables a 100% pure Apple-Music-Sing-style native Karaoke Stage without embedding raw
//! YouTube/Spotify web chrome:
//! - Queries YouTube Innertube `/youtubei/v1/search` via OS `curl.exe` (0% ads, ~300 ms!)
//! - Parses clean song cards (videoId, title, artist/channel, duration, high-res thumbnail)
//! - Downloads authenticated audio URLs captured from the hidden background WebView2 directly
//!   into the local karaoke cache for Symphonia decoding + Studio MDX-Net progressive separation!

use std::path::Path;

use anyhow::{Result, anyhow};
use serde::{Deserialize, Serialize};
use serde_json::Value;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SearchTrackItem {
    pub video_id: String,
    pub title: String,
    pub artist: String,
    pub duration_text: String,
    pub duration_secs: f32,
    pub thumbnail: String,
    pub source: String,
}

fn parse_duration_secs(txt: &str) -> f32 {
    let parts: Vec<f32> = txt
        .trim()
        .split(':')
        .filter_map(|p| p.trim().parse::<f32>().ok())
        .collect();
    match parts.len() {
        2 => parts[0] * 60.0 + parts[1],
        3 => parts[0] * 3600.0 + parts[1] * 60.0 + parts[2],
        _ => 0.0,
    }
}

fn extract_text(val: Option<&Value>) -> String {
    let Some(v) = val else { return String::new() };
    if let Some(s) = v.get("simpleText").and_then(|x| x.as_str()) {
        return s.trim().to_string();
    }
    if let Some(runs) = v.get("runs").and_then(|x| x.as_array()) {
        let mut out = String::new();
        for r in runs {
            if let Some(t) = r.get("text").and_then(|x| x.as_str()) {
                out.push_str(t);
            }
        }
        return out.trim().to_string();
    }
    String::new()
}

fn collect_video_renderers(v: &Value, out: &mut Vec<SearchTrackItem>, seen: &mut std::collections::HashSet<String>) {
    if out.len() >= 18 {
        return;
    }
    match v {
        Value::Object(map) => {
            if let Some(vr) = map.get("videoRenderer").and_then(|x| x.as_object()) {
                if let Some(vid) = vr.get("videoId").and_then(|x| x.as_str()) {
                    if vid.len() == 11 && seen.insert(vid.to_string()) {
                        let title = extract_text(vr.get("title"));
                        let artist = extract_text(vr.get("ownerText"))
                            .if_empty_then(|| extract_text(vr.get("longBylineText")));
                        let dur_txt = extract_text(vr.get("lengthText"));
                        let dur_secs = parse_duration_secs(&dur_txt);
                        // Skip livestreams & ultra-long mixes (> 18 min) so karaoke songs stay snappy!
                        if !title.is_empty() && dur_secs >= 25.0 && dur_secs <= 1080.0 {
                            let thumb = vr
                                .get("thumbnail")
                                .and_then(|t| t.get("thumbnails"))
                                .and_then(|a| a.as_array())
                                .and_then(|a| a.last())
                                .and_then(|t| t.get("url"))
                                .and_then(|u| u.as_str())
                                .map(|s| s.to_string())
                                .unwrap_or_else(|| {
                                    format!("https://i.ytimg.com/vi/{}/hqdefault.jpg", vid)
                                });
                            out.push(SearchTrackItem {
                                video_id: vid.to_string(),
                                title,
                                artist: if artist.is_empty() {
                                    "YouTube".to_string()
                                } else {
                                    artist
                                },
                                duration_text: dur_txt,
                                duration_secs: dur_secs,
                                thumbnail: thumb,
                                source: "youtube".to_string(),
                            });
                        }
                    }
                }
                return;
            }
            for child in map.values() {
                collect_video_renderers(child, out, seen);
            }
        }
        Value::Array(arr) => {
            for child in arr {
                collect_video_renderers(child, out, seen);
            }
        }
        _ => {}
    }
}

trait StrExt {
    fn if_empty_then<F: FnOnce() -> String>(self, f: F) -> String;
}
impl StrExt for String {
    fn if_empty_then<F: FnOnce() -> String>(self, f: F) -> String {
        if self.is_empty() { f() } else { self }
    }
}

/// Extract an 11-character YouTube videoId directly if the user pasted a YouTube / YT Music URL.
pub fn extract_youtube_video_id(input: &str) -> Option<String> {
    let s = input.trim();
    if let Some(pos) = s.find("v=") {
        let cand: String = s[pos + 2..]
            .chars()
            .take_while(|c| c.is_ascii_alphanumeric() || *c == '_' || *c == '-')
            .collect();
        if cand.len() == 11 {
            return Some(cand);
        }
    }
    if let Some(pos) = s.find("youtu.be/") {
        let cand: String = s[pos + 9..]
            .chars()
            .take_while(|c| c.is_ascii_alphanumeric() || *c == '_' || *c == '-')
            .collect();
        if cand.len() == 11 {
            return Some(cand);
        }
    }
    None
}

/// Search YouTube natively via Innertube JSON API (0% ads, zero third-party CLI needed!).
pub fn search_youtube_tracks(query: &str) -> Result<Vec<SearchTrackItem>> {
    let q = query.trim();
    if q.is_empty() {
        return Ok(Vec::new());
    }

    // If user pasted a direct YouTube link, return it as an immediate playable card!
    if let Some(vid) = extract_youtube_video_id(q) {
        return Ok(vec![SearchTrackItem {
            video_id: vid.clone(),
            title: format!("YouTube Track ({})", vid),
            artist: "YouTube Link".to_string(),
            duration_text: "Live".to_string(),
            duration_secs: 240.0,
            thumbnail: format!("https://i.ytimg.com/vi/{}/hqdefault.jpg", vid),
            source: "youtube".to_string(),
        }]);
    }

    let body = serde_json::json!({
        "context": {
            "client": {
                "clientName": "WEB",
                "clientVersion": "2.20250101.00.00",
                "hl": "vi",
                "gl": "VN"
            }
        },
        "query": q
    })
    .to_string();

    let tmp_req = std::env::temp_dir().join(format!(
        "sonaire_yt_search_{}.json",
        std::process::id()
    ));
    std::fs::write(&tmp_req, body.as_bytes())?;

    let mut cmd = std::process::Command::new("curl.exe");
    cmd.args([
        "-sS",
        "--connect-timeout",
        "8",
        "--max-time",
        "12",
        "-X",
        "POST",
        "https://www.youtube.com/youtubei/v1/search?prettyPrint=false",
        "-H",
        "Content-Type: application/json",
        "-H",
        "User-Agent: Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36",
        "--data-binary",
        &format!("@{}", tmp_req.to_string_lossy()),
    ]);
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x08000000);
    }

    let out = cmd.output()?;
    let _ = std::fs::remove_file(&tmp_req);
    if !out.status.success() {
        return Err(anyhow!("YouTube search HTTP error"));
    }

    let val: Value = serde_json::from_slice(&out.stdout)?;
    let mut items = Vec::new();
    let mut seen = std::collections::HashSet::new();
    collect_video_renderers(&val, &mut items, &mut seen);
    Ok(items)
}

/// Download a signed authenticated `googlevideo.com/videoplayback` M4A audio stream captured
/// from the hidden WebView2 session (same machine IP + User-Agent -> fast ~0.5s download!).
pub fn download_stream_to_file(url: &str, user_agent: &str, dst: &Path) -> Result<u64> {
    if !url.starts_with("https://") || !url.contains("googlevideo.com/videoplayback") {
        return Err(anyhow!("Rejected non-googlevideo audio URL"));
    }

    // Strip any byte-range parameter so we fetch the full M4A container cleanly
    let clean_url = strip_query_param(url, "range");
    let part = dst.with_extension("m4a.part");
    let _ = std::fs::remove_file(&part);

    let ua = if user_agent.trim().is_empty() {
        "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36"
    } else {
        user_agent
    };

    let mut cmd = std::process::Command::new("curl.exe");
    cmd.args([
        "-fSL",
        "--connect-timeout",
        "8",
        "--max-time",
        "45",
        "-H",
        &format!("User-Agent: {}", ua),
        "-H",
        "Origin: https://music.youtube.com",
        "-H",
        "Referer: https://music.youtube.com/",
        "-o",
        &part.to_string_lossy(),
        &clean_url,
    ]);
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x08000000);
    }

    let st = cmd.status()?;
    if !st.success() {
        let _ = std::fs::remove_file(&part);
        return Err(anyhow!("Audio stream download failed (exit {:?})", st.code()));
    }
    let meta = std::fs::metadata(&part)?;
    if meta.len() < 40_000 {
        let _ = std::fs::remove_file(&part);
        return Err(anyhow!("Downloaded audio stream too small ({} bytes)", meta.len()));
    }
    let _ = std::fs::remove_file(dst);
    std::fs::rename(&part, dst)?;
    Ok(meta.len())
}

fn strip_query_param(url: &str, key: &str) -> String {
    let Some((base, qs)) = url.split_once('?') else {
        return url.to_string();
    };
    let prefix = format!("{}=", key);
    let kept: Vec<&str> = qs.split('&').filter(|p| !p.starts_with(&prefix)).collect();
    if kept.is_empty() {
        base.to_string()
    } else {
        format!("{}?{}", base, kept.join("&"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_youtube_urls_and_strips_range_param() {
        assert_eq!(
            extract_youtube_video_id("https://www.youtube.com/watch?v=32sYGCOYJUM&t=12s"),
            Some("32sYGCOYJUM".to_string())
        );
        assert_eq!(
            extract_youtube_video_id("https://youtu.be/32sYGCOYJUM?si=abc"),
            Some("32sYGCOYJUM".to_string())
        );
        assert_eq!(
            strip_query_param("https://rr1.googlevideo.com/videoplayback?itag=140&range=0-65535&mime=audio%2Fmp4", "range"),
            "https://rr1.googlevideo.com/videoplayback?itag=140&mime=audio%2Fmp4"
        );
    }
}
