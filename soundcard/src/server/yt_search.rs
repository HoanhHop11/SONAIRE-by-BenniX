//! SONAIRE by BenniX v4.0.0 — Smart Karaoke Search & Studio Quality Ranking Engine.
//!
//! Instead of destructive AI vocal separation on original MVs, SONAIRE filters and ranks
//! genuine Studio-Arranged Karaoke tracks (with 100% studio beats & built-in syllable-accurate
//! sweep lyrics) right from the search step:
//! - Smart Tone Filters: Mọi tone · Tone Nam · Tone Nữ · Tone Trầm · Song Ca
//! - Smart Arrangement Filters: Beat Chuẩn · Acoustic · Piano · Organ · Bolero · Remix · Quốc tế
//! - Guide Mode: Beat 100% (không lời) · Có ca sĩ mồi (hát đệm)
//! - Trusted VN & Global Studio Karaoke Channel Booster + Original MV / Shorts / Megamix Penalty

use anyhow::{Result, anyhow};
use serde::{Deserialize, Serialize};
use serde_json::Value;

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct KaraokeFilter {
    /// "all" | "nam" | "nu" | "tram" | "songca"
    pub tone: String,
    /// "beat_chuan" | "acoustic" | "piano" | "organ" | "bolero" | "remix" | "intl"
    pub style: String,
    /// "beat" | "guide"
    pub guide: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SearchTrackItem {
    pub video_id: String,
    pub title: String,
    pub artist: String,
    pub duration_text: String,
    pub duration_secs: f32,
    pub thumbnail: String,
    pub source: String,
    pub quality_badge: String,
    pub tone_tag: String,
    pub score: i32,
}

/// Tier-1 Vietnamese & Global Studio Karaoke channels known for clean studio arrangements & accurate lyrics.
const TRUSTED_VN_CHANNELS: &[(&str, &str)] = &[
    ("tas beat", "★ TAS Beat Studio"),
    ("karaoke beat chuẩn", "★ Beat Chuẩn HD"),
    ("karaoke beat chuan", "★ Beat Chuẩn HD"),
    ("beat chuẩn", "★ Beat Chuẩn"),
    ("trần lâm", "★ Trần Lâm Karaoke"),
    ("tran lam", "★ Trần Lâm Karaoke"),
    ("bo music", "★ Bo Music Studio"),
    ("karaoke gia đình", "★ Karaoke Gia Đình"),
    ("karaoke gia dinh", "★ Karaoke Gia Đình"),
    ("coda music", "★ Coda Acoustic"),
    ("trọng hiếu", "★ Trọng Hiếu Karaoke"),
    ("trong hieu", "★ Trọng Hiếu Karaoke"),
    ("minh lý", "★ Minh Lý Organ"),
    ("minh ly", "★ Minh Lý Organ"),
    ("tuấn cò", "★ Tuấn Cò Beat"),
    ("tuan co", "★ Tuấn Cò Beat"),
    ("sắc màu karaoke", "★ Sắc Màu Karaoke"),
    ("sac mau karaoke", "★ Sắc Màu Karaoke"),
    ("karaoke nhạc sống", "★ Nhạc Sống KTV"),
    ("karaoke nhac song", "★ Nhạc Sống KTV"),
    ("nguyễn báu", "★ Nguyễn Báu Beat"),
    ("quốc đạt", "★ Quốc Đạt Beat"),
    ("karaoke phòng thu", "★ Phòng Thu HD"),
    ("karaoke 4k", "★ Karaoke 4K"),
    ("karaoke hd", "★ Karaoke HD"),
    ("karaoke vip", "★ Karaoke VIP"),
];

const TRUSTED_GLOBAL_CHANNELS: &[(&str, &str)] = &[
    ("sing king", "★ Sing King HD"),
    ("karafun", "★ KaraFun Studio"),
    ("stingray karaoke", "★ Stingray KTV"),
    ("sing2piano", "★ Sing2Piano"),
    ("party tyme", "★ Party Tyme KTV"),
    ("atomic karaoke", "★ Atomic Karaoke"),
    ("cc karaoke", "★ CC Karaoke"),
    ("karaoke version", "★ Karaoke Version"),
    ("sunfly karaoke", "★ Sunfly Karaoke"),
    ("zoom karaoke", "★ Zoom Karaoke"),
    ("piano karaoke", "★ Piano Karaoke"),
];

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

trait StrExt {
    fn if_empty_then<F: FnOnce() -> String>(self, f: F) -> String;
}
impl StrExt for String {
    fn if_empty_then<F: FnOnce() -> String>(self, f: F) -> String {
        if self.is_empty() { f() } else { self }
    }
}

/// Extract an 11-character YouTube videoId directly if the user pasted a YouTube URL.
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
    if let Some(pos) = s.find("/shorts/") {
        let cand: String = s[pos + 8..]
            .chars()
            .take_while(|c| c.is_ascii_alphanumeric() || *c == '_' || *c == '-')
            .collect();
        if cand.len() == 11 {
            return Some(cand);
        }
    }
    None
}

/// Build an intelligent Karaoke search query from the song title + Tone/Style/Guide filters.
pub fn build_smart_karaoke_query(raw_query: &str, filter: &KaraokeFilter) -> String {
    let q = raw_query.trim();
    if q.is_empty() {
        return String::new();
    }
    let low = q.to_lowercase();
    let mut parts: Vec<String> = Vec::new();

    if !low.contains("karaoke") {
        parts.push("karaoke".to_string());
    }
    parts.push(q.to_string());

    let style = filter.style.trim().to_lowercase();
    let tone = filter.tone.trim().to_lowercase();
    let guide = filter.guide.trim().to_lowercase();

    match tone.as_str() {
        "nam" => {
            if !low.contains("tone nam") && !low.contains("nam") {
                parts.push("tone nam".to_string());
            }
        }
        "nu" => {
            if !low.contains("tone nữ") && !low.contains("tone nu") {
                parts.push("tone nữ".to_string());
            }
        }
        "tram" => {
            if !low.contains("trầm") && !low.contains("tram") {
                parts.push("tone trầm".to_string());
            }
        }
        "songca" => {
            if !low.contains("song ca") && !low.contains("duet") {
                if style == "intl" {
                    parts.push("duet".to_string());
                } else {
                    parts.push("song ca".to_string());
                }
            }
        }
        _ => {}
    }

    match style.as_str() {
        "acoustic" => {
            if !low.contains("acoustic") {
                parts.push("acoustic guitar".to_string());
            }
        }
        "piano" => {
            if !low.contains("piano") {
                parts.push("piano".to_string());
            }
        }
        "organ" => {
            if !low.contains("organ") && !low.contains("nhạc sống") {
                parts.push("nhạc sống organ".to_string());
            }
        }
        "bolero" => {
            if !low.contains("bolero") {
                parts.push("bolero".to_string());
            }
        }
        "remix" => {
            if !low.contains("remix") {
                parts.push("remix".to_string());
            }
        }
        "intl" => {
            if !low.contains("lyrics") && !low.contains("instrumental") {
                parts.push("lyrics".to_string());
            }
        }
        // "beat_chuan" or default
        _ => {
            if !low.contains("beat") && guide != "guide" {
                parts.push("beat chuẩn".to_string());
            }
        }
    }

    if guide == "guide" {
        if style == "intl" {
            if !low.contains("vocal") {
                parts.push("with vocals".to_string());
            }
        } else if !low.contains("ca sĩ") && !low.contains("hát mẫu") {
            parts.push("có ca sĩ".to_string());
        }
    }

    parts.join(" ")
}

fn detect_tone_and_style_tag(title_low: &str, artist_low: &str) -> String {
    let mut tags: Vec<&str> = Vec::new();
    if title_low.contains("song ca") || title_low.contains("duet") || title_low.contains("nam nữ") || title_low.contains("nam nu") {
        tags.push("Song Ca");
    } else if title_low.contains("tone nữ") || title_low.contains("tone nu") || title_low.contains("nữ hát") || title_low.contains("(nữ)") {
        tags.push("Tone Nữ");
    } else if title_low.contains("tone trầm") || title_low.contains("tone tram") || title_low.contains("lower key") {
        tags.push("Tone Trầm");
    } else if title_low.contains("tone nam") || title_low.contains("nam hát") || title_low.contains("(nam)") {
        tags.push("Tone Nam");
    }

    if title_low.contains("acoustic") || artist_low.contains("coda") {
        tags.push("Acoustic");
    } else if title_low.contains("piano") || artist_low.contains("piano") {
        tags.push("Piano");
    } else if title_low.contains("organ") || title_low.contains("nhạc sống") || title_low.contains("nhac song") {
        tags.push("Organ");
    } else if title_low.contains("bolero") {
        tags.push("Bolero");
    } else if title_low.contains("remix") {
        tags.push("Remix");
    }

    tags.join(" · ")
}

/// Score & badge a YouTube candidate so real Studio Karaoke tracks float straight to #1
/// and original MVs / Lyric Videos / Shorts / Megamixes get buried or removed!
pub fn score_karaoke_candidate(
    title: &str,
    artist: &str,
    duration_secs: f32,
    filter: &KaraokeFilter,
) -> (i32, String, String) {
    let tl = title.to_lowercase();
    let al = artist.to_lowercase();
    let mut score: i32 = 0;
    let mut badge = String::new();

    // 1. Trusted Studio Karaoke Channels
    for &(pat, lbl) in TRUSTED_VN_CHANNELS {
        if al.contains(pat) {
            score += 55;
            badge = lbl.to_string();
            break;
        }
    }
    if badge.is_empty() {
        for &(pat, lbl) in TRUSTED_GLOBAL_CHANNELS {
            if al.contains(pat) {
                score += 55;
                badge = lbl.to_string();
                break;
            }
        }
    }
    let trusted_channel = !badge.is_empty();

    // 2. Title Karaoke Indicators
    let has_karaoke_word = tl.contains("karaoke") || al.contains("karaoke");
    let has_beat_word = tl.contains("beat chuẩn")
        || tl.contains("beat chuan")
        || tl.contains("beat gốc")
        || tl.contains("beat goc")
        || tl.contains("nhạc sống")
        || tl.contains("nhac song")
        || tl.contains("instrumental")
        || tl.contains("off vocal")
        || tl.contains("beat ");

    if has_karaoke_word {
        score += 42;
    }
    if has_beat_word {
        score += 22;
        if badge.is_empty() {
            badge = if tl.contains("beat chuẩn") || tl.contains("beat chuan") {
                "★ Beat Chuẩn".to_string()
            } else if tl.contains("beat gốc") || tl.contains("beat goc") {
                "★ Beat Gốc".to_string()
            } else {
                "Beat Karaoke".to_string()
            };
        }
    } else if has_karaoke_word && badge.is_empty() {
        badge = "Karaoke HD".to_string();
    }

    if tl.contains("4k") || tl.contains("hd") || tl.contains("studio") || tl.contains("phòng thu") {
        score += 8;
    }

    // 3. Exact Filter Match Boosts
    match filter.tone.trim().to_lowercase().as_str() {
        "nam" if tl.contains("tone nam") || tl.contains("nam hát") || tl.contains("(nam)") => score += 26,
        "nu" if tl.contains("tone nữ") || tl.contains("tone nu") || tl.contains("nữ hát") || tl.contains("(nữ)") => score += 26,
        "tram" if tl.contains("trầm") || tl.contains("tram") || tl.contains("lower") => score += 26,
        "songca" if tl.contains("song ca") || tl.contains("duet") || tl.contains("nam nữ") => score += 28,
        _ => {}
    }

    match filter.style.trim().to_lowercase().as_str() {
        "acoustic" if tl.contains("acoustic") || tl.contains("guitar") => score += 24,
        "piano" if tl.contains("piano") || al.contains("piano") => score += 24,
        "organ" if tl.contains("organ") || tl.contains("nhạc sống") || tl.contains("nhac song") => score += 24,
        "bolero" if tl.contains("bolero") => score += 20,
        "remix" if tl.contains("remix") => score += 22,
        "intl" if trusted_channel || tl.contains("sing king") || tl.contains("karafun") => score += 20,
        _ => {}
    }

    let has_guide_vocal = tl.contains("có ca sĩ")
        || tl.contains("co ca si")
        || tl.contains("hát mẫu")
        || tl.contains("hat mau")
        || tl.contains("ca sĩ hát")
        || tl.contains("with vocals")
        || tl.contains("guide vocal");

    if filter.guide.eq_ignore_ascii_case("guide") {
        if has_guide_vocal {
            score += 28;
        }
    } else if has_guide_vocal {
        score -= 32;
    }

    // 4. Heavy Non-Karaoke MV / Lyric Video / Megamix Penalties
    if !has_karaoke_word && !has_beat_word && !trusted_channel {
        score -= 95;
    }
    if tl.contains("official mv")
        || tl.contains("official music video")
        || tl.contains("official video")
        || tl.contains("mv chính thức")
        || tl.contains("official audio")
        || tl.contains("teaser")
        || tl.contains("trailer")
        || tl.contains("reaction")
    {
        score -= 85;
    }
    if !has_karaoke_word && (tl.contains("lyric video") || tl.contains("official lyric")) {
        score -= 80;
    }
    if tl.contains("full album")
        || tl.contains("liên khúc")
        || tl.contains("lien khuc")
        || tl.contains("tuyển tập")
        || tl.contains("nonstop")
        || tl.contains("1 giờ")
        || tl.contains("1 hour")
    {
        score -= 55;
    }
    if duration_secs > 0.0 && (duration_secs < 65.0 || duration_secs > 660.0) {
        score -= 65;
    }

    let tone_tag = detect_tone_and_style_tag(&tl, &al);
    (score, badge, tone_tag)
}

fn collect_video_renderers(
    v: &Value,
    filter: &KaraokeFilter,
    out: &mut Vec<SearchTrackItem>,
    seen: &mut std::collections::HashSet<String>,
) {
    if out.len() >= 28 {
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
                        // Skip livestreams & ultra-long mixes (> 15 min)
                        if !title.is_empty() && dur_secs >= 35.0 && dur_secs <= 900.0 {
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
                            let clean_artist = if artist.is_empty() {
                                "YouTube Karaoke".to_string()
                            } else {
                                artist
                            };
                            let (score, quality_badge, tone_tag) =
                                score_karaoke_candidate(&title, &clean_artist, dur_secs, filter);
                            out.push(SearchTrackItem {
                                video_id: vid.to_string(),
                                title,
                                artist: clean_artist,
                                duration_text: dur_txt,
                                duration_secs: dur_secs,
                                thumbnail: thumb,
                                source: "youtube".to_string(),
                                quality_badge,
                                tone_tag,
                                score,
                            });
                        }
                    }
                }
                return;
            }
            for child in map.values() {
                collect_video_renderers(child, filter, out, seen);
            }
        }
        Value::Array(arr) => {
            for child in arr {
                collect_video_renderers(child, filter, out, seen);
            }
        }
        _ => {}
    }
}

/// Search YouTube natively with Smart Karaoke Filters & Studio Channel Quality Ranking.
pub fn search_karaoke_tracks(
    raw_query: &str,
    filter: &KaraokeFilter,
) -> Result<(String, Vec<SearchTrackItem>)> {
    let q = raw_query.trim();
    if q.is_empty() {
        return Ok((String::new(), Vec::new()));
    }

    // If user pasted a direct YouTube link, return it as an immediate playable cinema card!
    if let Some(vid) = extract_youtube_video_id(q) {
        return Ok((
            q.to_string(),
            vec![SearchTrackItem {
                video_id: vid.clone(),
                title: format!("YouTube Karaoke Video ({})", vid),
                artist: "YouTube Link".to_string(),
                duration_text: "HD".to_string(),
                duration_secs: 240.0,
                thumbnail: format!("https://i.ytimg.com/vi/{}/hqdefault.jpg", vid),
                source: "youtube".to_string(),
                quality_badge: "Link trực tiếp".to_string(),
                tone_tag: String::new(),
                score: 100,
            }],
        ));
    }

    let effective_query = build_smart_karaoke_query(q, filter);
    let is_intl = filter.style.eq_ignore_ascii_case("intl");

    let body = serde_json::json!({
        "context": {
            "client": {
                "clientName": "WEB",
                "clientVersion": "2.20250101.00.00",
                "hl": if is_intl { "en" } else { "vi" },
                "gl": if is_intl { "US" } else { "VN" }
            }
        },
        "query": effective_query
    })
    .to_string();

    let tmp_req = std::env::temp_dir().join(format!(
        "sonaire_ktv_search_{}.json",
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
        return Err(anyhow!("YouTube Karaoke search HTTP error"));
    }

    let val: Value = serde_json::from_slice(&out.stdout)?;
    let mut items = Vec::new();
    let mut seen = std::collections::HashSet::new();
    collect_video_renderers(&val, filter, &mut items, &mut seen);

    // Rank highest-quality Studio Karaoke beats to the very top!
    items.sort_by(|a, b| b.score.cmp(&a.score));

    // If we have enough clean Karaoke results, drop non-karaoke MVs completely
    let clean_count = items.iter().filter(|it| it.score >= 0).count();
    if clean_count >= 4 {
        items.retain(|it| it.score >= 0);
    }
    items.truncate(18);

    Ok((effective_query, items))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builds_smart_karaoke_queries_without_duplicates() {
        let f_nam = KaraokeFilter {
            tone: "nam".into(),
            style: "beat_chuan".into(),
            guide: "beat".into(),
        };
        assert_eq!(
            build_smart_karaoke_query("Bài Thánh Ca Buồn", &f_nam),
            "karaoke Bài Thánh Ca Buồn tone nam beat chuẩn"
        );
        assert_eq!(
            build_smart_karaoke_query("Karaoke Sóng Gió tone nam", &f_nam),
            "Karaoke Sóng Gió tone nam beat chuẩn"
        );

        let f_intl = KaraokeFilter {
            tone: "all".into(),
            style: "intl".into(),
            guide: "beat".into(),
        };
        assert_eq!(
            build_smart_karaoke_query("Perfect Ed Sheeran", &f_intl),
            "karaoke Perfect Ed Sheeran lyrics"
        );
    }

    #[test]
    fn boosts_studio_karaoke_channels_and_penalizes_original_mvs() {
        let f = KaraokeFilter {
            tone: "nam".into(),
            style: "beat_chuan".into(),
            guide: "beat".into(),
        };
        let (s_studio, badge_studio, tone_studio) = score_karaoke_candidate(
            "Karaoke Bài Thánh Ca Buồn (Tone Nam) | Beat Chuẩn 4K",
            "TAS Beat Karaoke",
            272.0,
            &f,
        );
        let (s_mv, _, _) = score_karaoke_candidate(
            "Thái Châu - Bài Thánh Ca Buồn (Official MV)",
            "Thuy Nga",
            272.0,
            &f,
        );
        let (s_global, badge_global, _) = score_karaoke_candidate(
            "Ed Sheeran - Perfect (Karaoke Version)",
            "Sing King",
            263.0,
            &KaraokeFilter {
                tone: "all".into(),
                style: "intl".into(),
                guide: "beat".into(),
            },
        );

        assert!(s_studio > 100, "Expected TAS Beat score > 100, got {}", s_studio);
        assert!(badge_studio.contains("TAS Beat"));
        assert!(tone_studio.contains("Tone Nam"));
        assert!(s_mv < -50, "Expected Official MV score < -50, got {}", s_mv);
        assert!(s_global > 90, "Expected Sing King score > 90, got {}", s_global);
        assert!(badge_global.contains("Sing King"));
    }

    #[test]
    fn extracts_youtube_links_cleanly() {
        assert_eq!(
            extract_youtube_video_id("https://www.youtube.com/watch?v=32sYGCOYJUM&t=12s"),
            Some("32sYGCOYJUM".to_string())
        );
        assert_eq!(
            extract_youtube_video_id("https://youtu.be/32sYGCOYJUM?si=abc"),
            Some("32sYGCOYJUM".to_string())
        );
    }
}
