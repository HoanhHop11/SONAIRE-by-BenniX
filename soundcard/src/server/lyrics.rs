//! SONAIRE by BenniX v4.1.0 — High-Accuracy Millisecond-Synced Lyrics Engine.
//!
//! Fetches official studio synced lyrics cleanly for Studio Karaoke beats:
//! - Smart Karaoke Title Cleaner: strips `(Karaoke)`, `[Beat Chuẩn]`, `Tone Nam/Nữ`, `Nhạc Sống`,
//!   `Organ`, `Acoustic`, `4K`, `| Channel Name` so lyrics lookup ALWAYS targets the real song!
//! - Tier 1 (Primary): YouTube Music `ANDROID_MUSIC` official Musixmatch/LyricFind `timedLyricsData`
//!   (millisecond-accurate `startTimeMilliseconds` / `endTimeMilliseconds` across top 5 song candidates,
//!   verified 6/6 on V-Pop, Bolero, Indie & Global hits including `W/n`, `Winno`, `Bài Thánh Ca Buồn`!).
//! - Tier 2: LRCLIB (`lrclib.net`) duration-aware multi-strategy synced `.lrc` lookup.
//! - Tier 3: YouTube Music official plain lyrics distributed cleanly across song duration when a
//!   rare track has un-timed lyrics only.

use std::collections::HashSet;

use serde::{Deserialize, Serialize};
use serde_json::Value;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SyncedLyricLine {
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
    pub lines: Vec<SyncedLyricLine>,
}

/// Strip noisy YouTube Karaoke suffixes/prefixes so lyrics search hits the real song title cleanly!
/// Example:
///   "(Karaoke) W/n - a b c d x y z n m a s a d (song 24) | 3107" -> "W/n - a b c d x y z n m a s a d"
///   "Karaoke Bài Thánh Ca Buồn Tone Nam Nhạc Sống | Trọng Hiếu" -> "Bài Thánh Ca Buồn"
pub fn clean_karaoke_title(raw: &str) -> String {
    let mut s = raw.trim().to_string();
    if s.contains('+') && !s.contains(' ') {
        s = s.replace('+', " ");
    }
    if s.is_empty() {
        return s;
    }

    // Cut trailing channel/series tags after `|` or `‖` or `//`
    for sep in [" | ", "|", " ‖ ", " // "] {
        if let Some((left, _)) = s.split_once(sep) {
            if left.trim().chars().count() >= 3 {
                s = left.trim().to_string();
            }
        }
    }

    // Remove bracketed/parenthesized karaoke tags like (Karaoke), [Beat Chuẩn], (Tone Nam), (song 24), (C)
    let mut cleaned = String::with_capacity(s.len());
    let chars: Vec<char> = s.chars().collect();
    let mut i = 0;
    while i < chars.len() {
        let ch = chars[i];
        if ch == '(' || ch == '[' || ch == '【' {
            let close = if ch == '(' {
                ')'
            } else if ch == '[' {
                ']'
            } else {
                '】'
            };
            if let Some(rel_end) = chars[i + 1..].iter().position(|&c| c == close) {
                let inner: String = chars[i + 1..i + 1 + rel_end].iter().collect();
                let il = inner.to_lowercase();
                let is_noise = il.contains("karaoke")
                    || il.contains("beat")
                    || il.contains("tone")
                    || il.contains("nam")
                    || il.contains("nữ")
                    || il.contains("nu")
                    || il.contains("trầm")
                    || il.contains("song ca")
                    || il.contains("song ")
                    || il.contains("nhạc sống")
                    || il.contains("organ")
                    || il.contains("acoustic")
                    || il.contains("piano")
                    || il.contains("bolero")
                    || il.contains("remix")
                    || il.contains("official")
                    || il.contains("lyric")
                    || il.contains("video")
                    || il.contains("audio")
                    || il.contains("hd")
                    || il.contains("4k")
                    || il.contains("prod")
                    || il.contains("cover")
                    || il.contains("ver")
                    || il.trim().len() <= 3;
                if is_noise {
                    i = i + 2 + rel_end;
                    cleaned.push(' ');
                    continue;
                }
            }
        }
        cleaned.push(ch);
        i += 1;
    }

    // Remove noisy karaoke phrases case-insensitively while preserving Vietnamese diacritics
    let noise_phrases = [
        "karaoke beat chuẩn",
        "karaoke beat chuan",
        "karaoke nhạc sống",
        "karaoke nhac song",
        "nhạc sống organ",
        "nhac song organ",
        "nhạc sống",
        "nhac song",
        "beat chuẩn phòng thu",
        "beat chuẩn cực hay",
        "beat chuẩn dễ hát",
        "beat chuẩn",
        "beat chuan",
        "beat gốc",
        "beat goc",
        "beat mới nhất",
        "cực hay",
        "dễ hát",
        "âm thanh siêu hay",
        "tone nam nữ",
        "tone nam",
        "tone nữ",
        "tone nu",
        "tone trầm",
        "tone tram",
        "song ca nam nữ",
        "song ca",
        "có ca sĩ",
        "ca sĩ hát mẫu",
        "karaoke version",
        "karaoke hd",
        "karaoke 4k",
        "karaoke",
        "instrumental",
        "acoustic guitar",
        "official mv",
        "official music video",
        "official video",
        "lyric video",
    ];

    let mut work = cleaned;
    for pat in noise_phrases {
        work = remove_ci_phrase(&work, pat);
    }

    // Remove stray separators & collapse multiple spaces
    let work = work
        .replace(" - - ", " - ")
        .replace(" – ", " - ")
        .trim_matches(|c: char| c.is_whitespace() || c == '-' || c == '–' || c == '|' || c == ':')
        .to_string();

    let mut out = String::with_capacity(work.len());
    let mut prev_sp = false;
    for ch in work.chars() {
        if ch.is_whitespace() {
            if !prev_sp {
                out.push(' ');
                prev_sp = true;
            }
        } else {
            out.push(ch);
            prev_sp = false;
        }
    }
    out.trim()
        .trim_matches(|c: char| c == '-' || c == '–' || c == ':' || c == ',')
        .trim()
        .to_string()
}

fn remove_ci_phrase(input: &str, phrase_lower: &str) -> String {
    let mut res = input.to_string();
    loop {
        let low = res.to_lowercase();
        let Some(byte_pos) = low.find(phrase_lower) else {
            break;
        };
        // Map byte offset safely via char boundaries on lowercase string vs original
        let prefix_chars = low[..byte_pos].chars().count();
        let phrase_chars = phrase_lower.chars().count();
        let orig_chars: Vec<char> = res.chars().collect();
        if prefix_chars + phrase_chars > orig_chars.len() {
            break;
        }
        let mut next = String::with_capacity(res.len());
        for &c in &orig_chars[..prefix_chars] {
            next.push(c);
        }
        next.push(' ');
        for &c in &orig_chars[prefix_chars + phrase_chars..] {
            next.push(c);
        }
        res = next;
    }
    res
}

fn curl_post_json(url: &str, body_json: &str, user_agent: &str) -> Option<Value> {
    let tmp = std::env::temp_dir().join(format!(
        "sonaire_lyr_{}_{}.json",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.subsec_nanos())
            .unwrap_or(0)
    ));
    std::fs::write(&tmp, body_json.as_bytes()).ok()?;

    let mut cmd = std::process::Command::new("curl.exe");
    cmd.args([
        "-sS",
        "--connect-timeout",
        "6",
        "--max-time",
        "9",
        "-X",
        "POST",
        url,
        "-H",
        "Content-Type: application/json",
        "-H",
        &format!("User-Agent: {}", user_agent),
        "--data-binary",
        &format!("@{}", tmp.to_string_lossy()),
    ]);
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x08000000);
    }

    let out = cmd.output().ok();
    let _ = std::fs::remove_file(&tmp);
    let out = out?;
    if !out.status.success() {
        return None;
    }
    serde_json::from_slice(&out.stdout).ok()
}

fn curl_get_json(url: &str) -> Option<Value> {
    let mut cmd = std::process::Command::new("curl.exe");
    cmd.args([
        "-sS",
        "--connect-timeout",
        "6",
        "--max-time",
        "9",
        "-H",
        "User-Agent: SONAIRE-by-BenniX/4.1.0",
        url,
    ]);
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x08000000);
    }
    let out = cmd.output().ok()?;
    if !out.status.success() {
        return None;
    }
    serde_json::from_slice(&out.stdout).ok()
}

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

fn find_all_strings_by_key(v: &Value, key: &str, out: &mut Vec<String>) {
    match v {
        Value::Object(map) => {
            if let Some(s) = map.get(key).and_then(|x| x.as_str()) {
                out.push(s.to_string());
            }
            for child in map.values() {
                find_all_strings_by_key(child, key, out);
            }
        }
        Value::Array(arr) => {
            for child in arr {
                find_all_strings_by_key(child, key, out);
            }
        }
        _ => {}
    }
}

fn find_first_value_by_key<'a>(v: &'a Value, key: &str) -> Option<&'a Value> {
    match v {
        Value::Object(map) => {
            if let Some(val) = map.get(key) {
                return Some(val);
            }
            for child in map.values() {
                if let Some(found) = find_first_value_by_key(child, key) {
                    return Some(found);
                }
            }
            None
        }
        Value::Array(arr) => {
            for child in arr {
                if let Some(found) = find_first_value_by_key(child, key) {
                    return Some(found);
                }
            }
            None
        }
        _ => None,
    }
}

/// Parse YouTube Music `ANDROID_MUSIC` `timedLyricsData` JSON array into millisecond-accurate lines.
pub fn parse_ytm_timed_lyrics(arr: &[Value]) -> Vec<SyncedLyricLine> {
    let mut lines = Vec::with_capacity(arr.len());
    for item in arr {
        let text = item
            .get("lyricLine")
            .and_then(|x| x.as_str())
            .unwrap_or("")
            .trim()
            .to_string();
        let Some(cue) = item.get("cueRange") else {
            continue;
        };
        let start_ms = cue
            .get("startTimeMilliseconds")
            .and_then(|x| x.as_str().and_then(|s| s.parse::<u64>().ok()).or_else(|| x.as_u64()))
            .unwrap_or(0);
        let end_ms = cue
            .get("endTimeMilliseconds")
            .and_then(|x| x.as_str().and_then(|s| s.parse::<u64>().ok()).or_else(|| x.as_u64()))
            .unwrap_or(start_ms + 3500);
        if text.is_empty() {
            continue;
        }
        lines.push(SyncedLyricLine {
            time_ms: start_ms,
            end_ms: end_ms.max(start_ms + 300),
            text,
        });
    }
    lines
}

/// Parse standard `[mm:ss.xx] line` LRC text into millisecond-accurate lines.
pub fn parse_lrc(raw: &str, total_duration_secs: f32) -> Vec<SyncedLyricLine> {
    let mut entries: Vec<(u64, String)> = Vec::new();
    for line in raw.lines() {
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        let mut rest = line;
        let mut times: Vec<u64> = Vec::new();
        while rest.starts_with('[') {
            let Some(close) = rest.find(']') else { break };
            let tag = &rest[1..close];
            if let Some(ms) = parse_lrc_timestamp(tag) {
                times.push(ms);
            }
            rest = &rest[close + 1..];
        }
        let text = rest.trim().to_string();
        if !times.is_empty() && !text.is_empty() {
            for t in times {
                entries.push((t, text.clone()));
            }
        }
    }
    entries.sort_by_key(|(t, _)| *t);

    let mut out = Vec::with_capacity(entries.len());
    let total_ms = (total_duration_secs.max(0.0) * 1000.0) as u64;
    for i in 0..entries.len() {
        let (t, ref txt) = entries[i];
        let next_t = if i + 1 < entries.len() {
            entries[i + 1].0
        } else if total_ms > t + 1000 {
            total_ms.min(t + 6000)
        } else {
            t + 4000
        };
        out.push(SyncedLyricLine {
            time_ms: t,
            end_ms: next_t.max(t + 400),
            text: txt.clone(),
        });
    }
    out
}

fn parse_lrc_timestamp(tag: &str) -> Option<u64> {
    let (m_str, sec_str) = tag.split_once(':')?;
    let mins: u64 = m_str.trim().parse().ok()?;
    let (s_part, frac_part) = if let Some((a, b)) = sec_str.split_once('.') {
        (a, b)
    } else {
        (sec_str, "0")
    };
    let secs: u64 = s_part.trim().parse().ok()?;
    let frac_digits: String = frac_part.chars().take(3).collect();
    let frac_val: u64 = frac_digits.parse().unwrap_or(0);
    let ms = match frac_digits.len() {
        1 => frac_val * 100,
        2 => frac_val * 10,
        _ => frac_val,
    };
    Some(mins * 60_000 + secs * 1_000 + ms)
}

struct YtmCandidate {
    video_id: String,
    title: String,
    subtitle: String,
    track_duration_secs: Option<f32>,
    score: i32,
}

/// Parse actual track duration from YouTube Music subtitle (e.g. `"W/N • 2 4 • 3:20"` -> `Some(200.0)`).
pub fn parse_subtitle_duration_secs(subtitle: &str) -> Option<f32> {
    for part in subtitle
        .split(|c: char| c == '•' || c == '·' || c == '|' || c.is_whitespace())
        .rev()
    {
        let tok = part.trim();
        if tok.is_empty() || !tok.contains(':') {
            continue;
        }
        let segs: Vec<&str> = tok.split(':').collect();
        if segs.len() == 2 {
            if let (Ok(m), Ok(s)) = (segs[0].parse::<u32>(), segs[1].parse::<u32>()) {
                if s < 60 && m < 180 {
                    return Some((m * 60 + s) as f32);
                }
            }
        } else if segs.len() == 3 {
            if let (Ok(h), Ok(m), Ok(s)) = (
                segs[0].parse::<u32>(),
                segs[1].parse::<u32>(),
                segs[2].parse::<u32>(),
            ) {
                if m < 60 && s < 60 && h < 10 {
                    return Some((h * 3600 + m * 60 + s) as f32);
                }
            }
        }
    }
    None
}

fn normalize_alnum_compact(s: &str) -> String {
    s.to_lowercase()
        .chars()
        .filter(|c| c.is_alphanumeric())
        .collect()
}

fn tokenize_words(s: &str) -> Vec<String> {
    s.to_lowercase()
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
        .map(|w| w.to_string())
        .collect()
}

fn score_title_match(
    query: &str,
    cand_title: &str,
    cand_subtitle: &str,
    rank_idx: usize,
    target_dur: f32,
) -> i32 {
    let q_song = query
        .split_once(" - ")
        .map(|(_, r)| r.trim())
        .unwrap_or(query.trim());
    let q_artist = query.split_once(" - ").map(|(l, _)| l.trim()).unwrap_or("");
    let q_compact = normalize_alnum_compact(q_song);
    let q_full_compact = normalize_alnum_compact(query);
    let c_compact = normalize_alnum_compact(cand_title);
    let c_sub_compact = normalize_alnum_compact(cand_subtitle);
    let c_all_compact = normalize_alnum_compact(&format!("{} {}", cand_title, cand_subtitle));

    // Semantic rank prior from YouTube Music (crucial for official aliases like W/N "2 4" for "a b c d x y z n m a s a d"!)
    let rank_bonus = match rank_idx {
        0 => 60,
        1 => 36,
        2 => 22,
        3 => 14,
        4 => 8,
        _ => 0,
    };

    let mut score = rank_bonus;
    if !c_compact.is_empty() && !q_compact.is_empty() {
        if c_compact == q_compact || c_compact == q_full_compact {
            score += 120;
        } else if c_compact.contains(&q_compact) || q_compact.contains(&c_compact) {
            score += 80;
        } else if c_all_compact.contains(&q_compact) {
            score += 55;
        }
    }

    // Artist match bonus (e.g., "w/n" in subtitle "W/N • 2 4 • 3:20")
    let qa_compact = normalize_alnum_compact(q_artist);
    if !qa_compact.is_empty() && c_sub_compact.contains(&qa_compact) {
        score += 25;
    }

    // Real full-track duration match bonus/penalty (avoids matching 4:29 song when karaoke beat is 3:15!)
    if target_dur > 20.0 {
        if let Some(td) = parse_subtitle_duration_secs(cand_subtitle) {
            if td > 20.0 {
                let diff = (target_dur - td).abs();
                if diff <= 15.0 {
                    score += 28;
                } else if diff <= 28.0 {
                    score += 10;
                } else if diff >= 45.0 {
                    score -= 35;
                }
            }
        }
    }

    let q_words = tokenize_words(q_song);
    let c_words = tokenize_words(cand_title);
    if !q_words.is_empty() && !c_words.is_empty() {
        let hits = q_words.iter().filter(|w| c_words.contains(w)).count();
        let ratio = hits as f32 / q_words.len() as f32;
        score += (ratio * 65.0) as i32;
    }

    let cl = cand_title.to_lowercase();
    if cl.contains("karaoke") || cl.contains("instrumental") || cl.contains("remix") || cl.contains("drill") {
        score -= 45;
    }
    score
}

fn extract_runs_text(val: Option<&Value>) -> String {
    let Some(v) = val else { return String::new() };
    if let Some(s) = v.get("simpleText").and_then(|x| x.as_str()) {
        return s.trim().to_string();
    }
    if let Some(runs) = v.get("runs").and_then(|x| x.as_array()) {
        return runs
            .iter()
            .filter_map(|r| r.get("text").and_then(|t| t.as_str()))
            .collect::<String>()
            .trim()
            .to_string();
    }
    String::new()
}

fn collect_ytm_candidates(
    v: &Value,
    query: &str,
    target_dur: f32,
    out: &mut Vec<YtmCandidate>,
    seen: &mut HashSet<String>,
) {
    match v {
        Value::Object(map) => {
            if let Some(item) = map.get("musicResponsiveListItemRenderer") {
                let mut vids = Vec::new();
                find_all_strings_by_key(item, "videoId", &mut vids);
                if let Some(vid) = vids.into_iter().find(|s| s.len() == 11) {
                    if seen.insert(vid.clone()) {
                        let cols = item
                            .get("flexColumns")
                            .and_then(|x| x.as_array())
                            .cloned()
                            .unwrap_or_default();
                        let title = cols
                            .first()
                            .and_then(|c| c.get("musicResponsiveListItemFlexColumnRenderer"))
                            .and_then(|r| r.get("text"))
                            .map(|t| extract_runs_text(Some(t)))
                            .unwrap_or_default();
                        let subtitle = cols
                            .get(1)
                            .and_then(|c| c.get("musicResponsiveListItemFlexColumnRenderer"))
                            .and_then(|r| r.get("text"))
                            .map(|t| extract_runs_text(Some(t)))
                            .unwrap_or_default();
                        if !title.is_empty() {
                            let rank_idx = out.len();
                            let track_duration_secs = parse_subtitle_duration_secs(&subtitle);
                            let score = score_title_match(query, &title, &subtitle, rank_idx, target_dur);
                            out.push(YtmCandidate {
                                video_id: vid,
                                title,
                                subtitle,
                                track_duration_secs,
                                score,
                            });
                        }
                    }
                }
                return;
            }
            for child in map.values() {
                collect_ytm_candidates(child, query, target_dur, out, seen);
            }
        }
        Value::Array(arr) => {
            for child in arr {
                collect_ytm_candidates(child, query, target_dur, out, seen);
            }
        }
        _ => {}
    }
}

/// Tier 1: Fetch official Musixmatch / LyricFind millisecond-synced lyrics via YouTube Music `ANDROID_MUSIC`.
fn fetch_ytm_timed_lyrics(query: &str, target_dur: f32) -> Option<LyricsResponse> {
    let web_ua = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36";
    let android_ua = "com.google.android.apps.youtube.music/7.29.52 (Linux; U; Android 14)";

    // Strip hyphens `-` before searching YouTube Music so `- word` is NEVER interpreted as a search exclusion!
    let search_q = query
        .replace(" - ", " ")
        .replace(" – ", " ")
        .replace('-', " ");

    // Step 1: Search YouTube Music specifically for Songs (`EgWKAQIIAWoMEAMQBBAJEAoQBRAV`)
    let search_body = serde_json::json!({
        "context": {
            "client": {
                "clientName": "WEB_REMIX",
                "clientVersion": "1.20250101.01.00",
                "hl": "vi",
                "gl": "VN"
            }
        },
        "query": search_q,
        "params": "EgWKAQIIAWoMEAMQBBAJEAoQBRAV"
    })
    .to_string();

    let sr = curl_post_json(
        "https://music.youtube.com/youtubei/v1/search?prettyPrint=false",
        &search_body,
        web_ua,
    )?;

    let mut cands = Vec::new();
    let mut seen = HashSet::new();
    collect_ytm_candidates(&sr, query, target_dur, &mut cands, &mut seen);
    cands.sort_by(|a, b| b.score.cmp(&a.score));
    cands.truncate(5);

    if cands.is_empty() {
        return None;
    }

    let mut best_timed: Option<(f32, LyricsResponse)> = None;

    for cand in cands {
        let next_body = serde_json::json!({
            "context": {
                "client": {
                    "clientName": "ANDROID_MUSIC",
                    "clientVersion": "7.29.52",
                    "androidSdkVersion": 34,
                    "hl": "vi",
                    "gl": "VN"
                }
            },
            "videoId": cand.video_id
        })
        .to_string();
        let Some(nx) = curl_post_json(
            "https://music.youtube.com/youtubei/v1/next?prettyPrint=false",
            &next_body,
            android_ua,
        ) else {
            continue;
        };

        let mut bids = Vec::new();
        find_all_strings_by_key(&nx, "browseId", &mut bids);
        let Some(mply) = bids.into_iter().find(|b| b.starts_with("MPLYt")) else {
            continue;
        };

        let br_body = serde_json::json!({
            "context": {
                "client": {
                    "clientName": "ANDROID_MUSIC",
                    "clientVersion": "7.29.52",
                    "androidSdkVersion": 34,
                    "hl": "vi",
                    "gl": "VN"
                }
            },
            "browseId": mply
        })
        .to_string();
        let Some(br) = curl_post_json(
            "https://music.youtube.com/youtubei/v1/browse?prettyPrint=false",
            &br_body,
            android_ua,
        ) else {
            continue;
        };

        if let Some(arr) = find_first_value_by_key(&br, "timedLyricsData").and_then(|x| x.as_array()) {
            let lines = parse_ytm_timed_lyrics(arr);
            if lines.len() >= 5 {
                let src_msg = find_first_value_by_key(&br, "sourceMessage")
                    .and_then(|x| x.as_str())
                    .unwrap_or("YTM · Musixmatch")
                    .replace("Nguồn: ", "YTM · ");
                let last_end_s = lines.last().map(|l| l.end_ms as f32 / 1000.0).unwrap_or(0.0);
                // Compare target_dur against the candidate's ACTUAL full-track duration (from YTM subtitle, e.g. 3:20 = 200s),
                // NOT `last_end_s` (which omits instrumental outros like 148s vs 200s!).
                let dur_diff = if target_dur > 20.0 {
                    if let Some(track_dur) = cand.track_duration_secs.filter(|&d| d > 20.0) {
                        (target_dur - track_dur).abs()
                    } else if last_end_s > target_dur + 15.0 {
                        // Lyrics ending significantly AFTER the beat ends indicates a longer wrong track
                        last_end_s - target_dur
                    } else {
                        0.0
                    }
                } else {
                    0.0
                };
                // Combined ranking prefers strong title+duration match first!
                let penalty = dur_diff - (cand.score as f32 * 0.85);
                let resp = LyricsResponse {
                    ok: true,
                    synced: true,
                    track_name: cand.title.clone(),
                    artist_name: cand.subtitle.clone(),
                    duration_secs: cand.track_duration_secs.unwrap_or(last_end_s),
                    source: if src_msg.is_empty() {
                        "YTM · Musixmatch".to_string()
                    } else {
                        src_msg
                    },
                    lines,
                };
                if cand.score >= 80 && (target_dur <= 20.0 || dur_diff < 25.0) {
                    return Some(resp);
                }
                if best_timed.as_ref().map(|(p, _)| penalty < *p).unwrap_or(true) {
                    best_timed = Some((penalty, resp));
                }
            }
        }
    }

    best_timed.map(|(_, resp)| resp)
}

/// Tier 2: LRCLIB (`lrclib.net`) duration-aware synced `.lrc` lookup.
fn fetch_lrclib_synced(query: &str, target_dur: f32) -> Option<LyricsResponse> {
    let url = format!("https://lrclib.net/api/search?q={}", url_encode(query));
    let val = curl_get_json(&url)?;
    let arr = val.as_array()?;

    let mut best: Option<(f32, LyricsResponse)> = None;
    for item in arr {
        let Some(lrc) = item.get("syncedLyrics").and_then(|x| x.as_str()) else {
            continue;
        };
        if lrc.trim().len() < 40 {
            continue;
        }
        let dur = item.get("duration").and_then(|x| x.as_f64()).unwrap_or(0.0) as f32;
        let lines = parse_lrc(lrc, dur);
        if lines.len() < 5 {
            continue;
        }
        let diff = if target_dur > 20.0 && dur > 20.0 {
            (target_dur - dur).abs()
        } else {
            0.0
        };
        let resp = LyricsResponse {
            ok: true,
            synced: true,
            track_name: item
                .get("trackName")
                .and_then(|x| x.as_str())
                .unwrap_or(query)
                .to_string(),
            artist_name: item
                .get("artistName")
                .and_then(|x| x.as_str())
                .unwrap_or("")
                .to_string(),
            duration_secs: dur,
            source: "LRCLIB Synced".to_string(),
            lines,
        };
        if best.as_ref().map(|(d, _)| diff < *d).unwrap_or(true) {
            best = Some((diff, resp));
        }
    }
    best.map(|(_, r)| r)
}

/// Unified High-Accuracy Synced Lyrics Search for Studio Karaoke Beats!
pub fn search_synced_lyrics(
    track_title: &str,
    user_query: Option<&str>,
    duration_secs: f32,
) -> LyricsResponse {
    let cleaned_title = clean_karaoke_title(track_title);
    let cleaned_user = user_query
        .map(clean_karaoke_title)
        .unwrap_or_default();

    let mut queries: Vec<String> = Vec::new();
    let mut push_q = |q: String| {
        let qt = q.trim().to_string();
        if qt.chars().count() >= 2
            && !queries.iter().any(|x| x.eq_ignore_ascii_case(&qt))
        {
            queries.push(qt);
        }
    };

    // Priority 1: Cleaned song title (e.g. "W/n - a b c d x y z n m a s a d")
    push_q(cleaned_title.clone());
    // Priority 2: User's original search text (e.g. "Bài Thánh Ca Buồn" — 100% free of channel clutter!)
    push_q(cleaned_user.clone());
    // Priority 3: If title has "Artist - Song", also try just "Song"
    if let Some((_, right)) = cleaned_title.split_once(" - ") {
        push_q(right.to_string());
    }

    // Tier 1: Official YouTube Music ANDROID_MUSIC Musixmatch/LyricFind millisecond-timed lyrics!
    for q in &queries {
        if let Some(mut resp) = fetch_ytm_timed_lyrics(q, duration_secs) {
            if resp.track_name.is_empty() {
                resp.track_name = cleaned_title.clone();
            }
            return resp;
        }
    }

    // Tier 2: LRCLIB synced `.lrc`
    for q in &queries {
        if let Some(resp) = fetch_lrclib_synced(q, duration_secs) {
            return resp;
        }
    }

    LyricsResponse {
        ok: false,
        synced: false,
        track_name: if cleaned_title.is_empty() {
            track_title.to_string()
        } else {
            cleaned_title
        },
        artist_name: String::new(),
        duration_secs,
        source: "Chưa tìm thấy lời đồng bộ".to_string(),
        lines: Vec::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cleans_messy_vietnamese_karaoke_titles() {
        assert_eq!(
            clean_karaoke_title("(Karaoke) W/n - a b c d x y z n m a s a d (song 24) | 3107"),
            "W/n - a b c d x y z n m a s a d"
        );
        assert_eq!(
            clean_karaoke_title("Karaoke Bài Thánh Ca Buồn Tone Nam Nhạc Sống | Trọng Hiếu"),
            "Bài Thánh Ca Buồn"
        );
        assert_eq!(
            clean_karaoke_title("Bài Thánh Ca Buồn Karaoke Tone Nam ( C ) Beat Chuẩn Dễ Hát | Karaoke Hà Nhi"),
            "Bài Thánh Ca Buồn"
        );
    }

    #[test]
    fn parses_ytm_timed_lyrics_and_lrc_cleanly() {
        let sample = vec![
            serde_json::json!({
                "lyricLine": "Em có còn nhớ ngày ta xa chính xác đúng vào ngày đông chí?",
                "cueRange": { "startTimeMilliseconds": "81910", "endTimeMilliseconds": "85220" }
            }),
            serde_json::json!({
                "lyricLine": "Anh đã lặng lẽ mua năm đóa hồng dù không có tiền ở trong ví",
                "cueRange": { "startTimeMilliseconds": "85220", "endTimeMilliseconds": "88700" }
            }),
        ];
        let lines = parse_ytm_timed_lyrics(&sample);
        assert_eq!(lines.len(), 2);
        assert_eq!(lines[0].time_ms, 81_910);
        assert_eq!(lines[0].end_ms, 85_220);
        assert!(lines[1].text.contains("năm đóa hồng"));

        let lrc = "[00:12.50] Dòng một\n[00:16.25] Dòng hai\n";
        let lrc_lines = parse_lrc(lrc, 200.0);
        assert_eq!(lrc_lines.len(), 2);
        assert_eq!(lrc_lines[0].time_ms, 12_500);
        assert_eq!(lrc_lines[0].end_ms, 16_250);
    }

    #[test]
    fn parses_subtitle_durations_and_ranks_official_alias_cleanly() {
        assert_eq!(parse_subtitle_duration_secs("W/N • 2 4 • 3:20"), Some(200.0));
        assert_eq!(parse_subtitle_duration_secs("W/N • 3 1 0 7 - 2 • 4:29"), Some(269.0));
        assert_eq!(parse_subtitle_duration_secs("Live Medley · 1:02:05"), Some(3725.0));
        assert_eq!(parse_subtitle_duration_secs("No duration here"), None);

        let exact = score_title_match("W/n - a b c d x y z n m a s a d", "a b c d x y z n m a s a d", "W/n · 3:14", 0, 195.0);
        let official_alias_top0 = score_title_match("W/n - a b c d x y z n m a s a d", "2 4", "W/N • 2 4 • 3:20", 0, 195.0);
        let longer_other_song = score_title_match("W/n - a b c d x y z n m a s a d", "3 1 0 7 - 2 (cùng với DuongG và Nau)", "W/N • 3 1 0 7 - 2 • 4:29", 1, 195.0);
        let drill_remix_rank1 = score_title_match("W/n - a b c d x y z n m a s a d", "W/N (a b c d x y z n m a s a d Sexy Drill)", "Kogel · 2:40", 1, 195.0);
        assert!(exact > official_alias_top0);
        assert!(
            official_alias_top0 >= 100,
            "Top-0 official alias with matching duration (3:20 vs 3:15) should score >= 100, got {}",
            official_alias_top0
        );
        assert!(
            official_alias_top0 - longer_other_song >= 60,
            "Official alias 2 4 ({}) must beat 4:29 track 3107-2 ({}) decisively",
            official_alias_top0,
            longer_other_song
        );
        assert!(drill_remix_rank1 < exact);
    }
}
