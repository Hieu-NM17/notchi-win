//! LRC, enhanced word-synced LRC (`<mm:ss.xx>`), NetEase YRC, LRCLIB `lyricsfile`
//! YAML subset, bilingual `tlyric` merge, and plain-text lyrics parser.
//!
//! Adapted from `toolbykien/NotchNeik` (`core/src/media/lrc.rs`, MIT, commit `3a256b68`).

use notchi_protocol::lyrics::{LyricLine, LyricWord};

use crate::error::ParseError;

/// Maximum accepted lyrics payload size in bytes (1 MiB).
pub const MAX_LYRICS_BYTES: usize = 1_048_576;

/// Silence gap threshold (seconds) above which an instrumental break marker is inserted.
pub const INSTRUMENTAL_GAP_S: f64 = 5.0;

/// Maximum timestamp difference (seconds) for merging bilingual `tlyric` lines.
pub const TLYRIC_MATCH_WINDOW_S: f64 = 0.25;

/// Parsed lyrics document with optional word-sync tokens and metadata tags.
#[derive(Clone, Debug, PartialEq, Default)]
pub struct ParsedLyrics {
    /// Sorted lyric lines (empty if `plain_text` only or no lyrics).
    pub lines: Vec<LyricLine>,
    /// Unsynced plain-text fallback, when present.
    pub plain_text: Option<String>,
    /// `[offset:±ms]` tag value in milliseconds (positive = earlier in LRC spec;
    /// applied to timestamps during parsing as `time_s - offset_ms / 1000.0`).
    pub offset_ms: i64,
    /// `true` if any line contains word-level timing tokens.
    pub has_word_sync: bool,
    /// `true` if timestamps originated from synced LRC/YRC/lyricsfile.
    pub is_synced: bool,
    /// Optional `[ar:...]` tag.
    pub artist: Option<String>,
    /// Optional `[ti:...]` tag.
    pub title: Option<String>,
    /// Optional `[al:...]` tag.
    pub album: Option<String>,
}

/// Safely decodes raw bytes into UTF-8 text (stripping BOM), enforcing [`MAX_LYRICS_BYTES`].
pub fn decode_lyrics_bytes(bytes: &[u8]) -> Result<String, ParseError> {
    if bytes.len() > MAX_LYRICS_BYTES {
        return Err(ParseError::InputTooLarge);
    }
    let trimmed = bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]).unwrap_or(bytes);
    Ok(String::from_utf8_lossy(trimmed).into_owned())
}

/// Parses line-synced LRC, enhanced word-synced LRC (`<mm:ss.xx>word`), multi-timestamp
/// lines (`[00:12.00][01:02.00]Chorus`), inline concatenated timestamps, and `[offset:±ms]`.
pub fn parse_lrc(input: &str) -> Result<ParsedLyrics, ParseError> {
    if input.len() > MAX_LYRICS_BYTES {
        return Err(ParseError::InputTooLarge);
    }
    let input = input.strip_prefix('\u{FEFF}').unwrap_or(input);
    let mut parsed = ParsedLyrics::default();
    let mut raw_lines: Vec<LyricLine> = Vec::new();

    for raw_line in input.lines() {
        let line = raw_line.trim_end_matches('\r').trim();
        if line.is_empty() {
            continue;
        }
        // Parse leading bracket tags ([mm:ss.xx] or metadata like [offset:+200]).
        let mut cursor = 0;
        let mut timestamps: Vec<f64> = Vec::new();
        let mut saw_metadata = false;

        while cursor < line.len() && line.as_bytes()[cursor] == b'[' {
            let Some(rel_close) = line[cursor + 1..].find(']') else {
                break;
            };
            let close = cursor + 1 + rel_close;
            let tag = &line[cursor + 1..close];
            if let Some(ts) = parse_timestamp(tag) {
                timestamps.push(ts);
                cursor = close + 1;
            } else if let Some((k, v)) = tag.split_once(':') {
                let key = k.trim();
                let val = v.trim();
                if key.eq_ignore_ascii_case("offset") {
                    if let Ok(ms) = val.parse::<i64>() {
                        parsed.offset_ms = ms.clamp(-60_000, 60_000);
                    }
                    saw_metadata = true;
                } else if key.eq_ignore_ascii_case("ar") {
                    parsed.artist = non_empty(val);
                    saw_metadata = true;
                } else if key.eq_ignore_ascii_case("ti") {
                    parsed.title = non_empty(val);
                    saw_metadata = true;
                } else if key.eq_ignore_ascii_case("al") {
                    parsed.album = non_empty(val);
                    saw_metadata = true;
                } else if matches!(
                    key.to_ascii_lowercase().as_str(),
                    "by" | "length" | "re" | "ve" | "tool" | "au" | "la"
                ) {
                    saw_metadata = true;
                } else {
                    break;
                }
                cursor = close + 1;
            } else {
                break;
            }
        }

        if timestamps.is_empty() {
            let _ = saw_metadata;
            continue;
        }

        let remainder = &line[cursor..];
        // Handle inline concatenated timestamps like `[00:01.00]A[00:02.00]B`.
        if timestamps.len() == 1 && remainder.contains('[') && has_inline_lrc_timestamp(remainder) {
            let mut seg_ts = timestamps[0];
            let mut rem = remainder;
            while let Some(next_open) = rem.find('[') {
                let before = &rem[..next_open];
                push_lrc_entry(&mut raw_lines, &mut parsed.has_word_sync, seg_ts, before);
                if let Some(rel_close) = rem[next_open + 1..].find(']') {
                    let tag = &rem[next_open + 1..next_open + 1 + rel_close];
                    if let Some(next_ts) = parse_timestamp(tag) {
                        seg_ts = next_ts;
                        rem = &rem[next_open + 1 + rel_close + 1..];
                        continue;
                    }
                }
                // Not actually a timestamp; keep rest as text.
                rem = &rem[next_open..];
                break;
            }
            push_lrc_entry(&mut raw_lines, &mut parsed.has_word_sync, seg_ts, rem);
        } else {
            for ts in timestamps {
                push_lrc_entry(&mut raw_lines, &mut parsed.has_word_sync, ts, remainder);
            }
        }
    }

    // Apply standard LRC [offset:±ms]: positive offset shifts lyrics earlier.
    let offset_s = (parsed.offset_ms as f64) / 1000.0;
    for line in &mut raw_lines {
        line.time_s = (line.time_s - offset_s).max(0.0);
        for w in &mut line.words {
            w.time_s = (w.time_s - offset_s).max(0.0);
        }
    }

    raw_lines.sort_by(|a, b| a.time_s.total_cmp(&b.time_s));
    strip_credit_lines(&mut raw_lines);
    fill_line_end_times(&mut raw_lines);

    parsed.is_synced = !raw_lines.is_empty();
    parsed.lines = raw_lines;
    Ok(parsed)
}

fn push_lrc_entry(
    out: &mut Vec<LyricLine>,
    has_word_sync: &mut bool,
    line_ts: f64,
    raw_text: &str,
) {
    let trimmed = raw_text.trim();
    if trimmed.is_empty() {
        return;
    }
    let (text, words) = parse_enhanced_words(trimmed, line_ts);
    if text.trim().is_empty() {
        return;
    }
    if !words.is_empty() {
        *has_word_sync = true;
    }
    out.push(LyricLine {
        time_s: line_ts,
        end_s: None,
        text,
        words,
    });
}

fn has_inline_lrc_timestamp(s: &str) -> bool {
    let mut rem = s;
    while let Some(open) = rem.find('[') {
        let after = &rem[open + 1..];
        if let Some(close) = after.find(']') {
            if parse_timestamp(&after[..close]).is_some() {
                return true;
            }
            rem = &after[close + 1..];
        } else {
            return false;
        }
    }
    false
}

/// Parses enhanced LRC inline word tokens (`<mm:ss.xx>word` or `<mm:ss.xxx>word`).
fn parse_enhanced_words(input: &str, line_ts: f64) -> (String, Vec<LyricWord>) {
    if !input.contains('<') {
        return (input.to_owned(), Vec::new());
    }
    let mut words: Vec<LyricWord> = Vec::new();
    let mut display = String::with_capacity(input.len());
    let mut cursor = 0;
    let mut current_ts: Option<f64> = None;

    while cursor < input.len() {
        let rest = &input[cursor..];
        if let Some(rel_open) = rest.find('<') {
            let chunk = &rest[..rel_open];
            if !chunk.is_empty() {
                if let Some(ts) = current_ts {
                    append_word(&mut display, &mut words, ts, chunk);
                } else {
                    append_word(&mut display, &mut words, line_ts, chunk);
                }
            }
            let after_open = &rest[rel_open + 1..];
            if let Some(rel_close) = after_open.find('>') {
                let tag = &after_open[..rel_close];
                if let Some(ts) = parse_timestamp(tag) {
                    current_ts = Some(ts);
                    cursor += rel_open + 1 + rel_close + 1;
                    continue;
                }
            }
            // Literal '<' not forming a timestamp.
            display.push('<');
            cursor += rel_open + 1;
        } else {
            if let Some(ts) = current_ts {
                append_word(&mut display, &mut words, ts, rest);
            } else {
                display.push_str(rest);
            }
            break;
        }
    }

    if current_ts.is_none() {
        return (input.to_owned(), Vec::new());
    }
    let trimmed_display = display.trim().to_owned();
    (trimmed_display, words)
}

fn append_word(display: &mut String, words: &mut Vec<LyricWord>, ts: f64, raw_chunk: &str) {
    if raw_chunk.is_empty() {
        return;
    }
    // Preserve leading space between words when concatenating tokens.
    let normalized = if display.is_empty() {
        raw_chunk.trim_start()
    } else {
        raw_chunk
    };
    if normalized.is_empty() {
        return;
    }
    display.push_str(normalized);
    if !normalized.trim().is_empty() {
        words.push(LyricWord {
            time_s: ts,
            text: normalized.to_owned(),
        });
    }
}

/// Parses `[mm:ss]`, `[mm:ss.xx]`, `[mm:ss.xxx]`, or `[mm:ss:xx]` timestamps into seconds.
#[must_use]
pub fn parse_timestamp(tag: &str) -> Option<f64> {
    let t = tag.trim();
    let (mm_str, rest) = t.split_once(':')?;
    if mm_str.is_empty() || !mm_str.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let mins: f64 = mm_str.parse().ok()?;
    let (ss_str, frac_s) = if let Some((s, f)) = rest.split_once('.') {
        (s, parse_fraction_s(f)?)
    } else if let Some((s, f)) = rest.split_once(':') {
        (s, parse_fraction_s(f)?)
    } else {
        (rest, 0.0)
    };
    if ss_str.is_empty() || !ss_str.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let secs: f64 = ss_str.parse().ok()?;
    if secs >= 60.0 && mm_str.len() <= 2 {
        return None;
    }
    let total = mins * 60.0 + secs + frac_s;
    if total.is_finite() && (0.0..=86_400.0).contains(&total) {
        Some(total)
    } else {
        None
    }
}

fn parse_fraction_s(frac: &str) -> Option<f64> {
    if frac.is_empty() || frac.len() > 6 || !frac.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let val: f64 = frac.parse().ok()?;
    let denom = 10_f64.powi(frac.len() as i32);
    Some(val / denom)
}

/// Parses NetEase YRC word-synced lyrics (`[line_ms,dur_ms](word_ms,word_dur,0)word`).
pub fn parse_yrc(input: &str) -> Result<ParsedLyrics, ParseError> {
    if input.len() > MAX_LYRICS_BYTES {
        return Err(ParseError::InputTooLarge);
    }
    let mut lines: Vec<LyricLine> = Vec::new();
    for raw in input.lines() {
        let line = raw.trim();
        if !line.starts_with('[') {
            continue;
        }
        let Some(close) = line.find(']') else {
            continue;
        };
        let header = &line[1..close];
        let Some((start_ms_s, dur_ms_s)) = header.split_once(',') else {
            continue;
        };
        let (Ok(start_ms), Ok(dur_ms)) = (start_ms_s.parse::<f64>(), dur_ms_s.parse::<f64>())
        else {
            continue;
        };
        if !start_ms.is_finite() || !dur_ms.is_finite() || start_ms < 0.0 || dur_ms < 0.0 {
            continue;
        }
        let mut rest = &line[close + 1..];
        let mut text = String::new();
        let mut words: Vec<LyricWord> = Vec::new();
        while let Some(open_p) = rest.find('(') {
            let Some(rel_close_p) = rest[open_p + 1..].find(')') else {
                break;
            };
            let close_p = open_p + 1 + rel_close_p;
            let meta = &rest[open_p + 1..close_p];
            let word_start_ms = meta.split(',').next().and_then(|s| s.parse::<f64>().ok());
            let after_meta = &rest[close_p + 1..];
            let next_open = after_meta.find('(').unwrap_or(after_meta.len());
            let chunk = &after_meta[..next_open];
            if let Some(ws_ms) = word_start_ms.filter(|v| v.is_finite() && *v >= 0.0) {
                text.push_str(chunk);
                if !chunk.is_empty() {
                    words.push(LyricWord {
                        time_s: ws_ms / 1000.0,
                        text: chunk.to_owned(),
                    });
                }
            }
            rest = &after_meta[next_open..];
        }
        let trimmed = text.trim().to_owned();
        if !trimmed.is_empty() {
            lines.push(LyricLine {
                time_s: start_ms / 1000.0,
                end_s: Some((start_ms + dur_ms) / 1000.0),
                text: trimmed,
                words,
            });
        }
    }
    lines.sort_by(|a, b| a.time_s.total_cmp(&b.time_s));
    strip_credit_lines(&mut lines);
    let has_word_sync = lines.iter().any(|l| !l.words.is_empty());
    let is_synced = !lines.is_empty();
    Ok(ParsedLyrics {
        lines,
        has_word_sync,
        is_synced,
        ..ParsedLyrics::default()
    })
}

/// Parses a minimal subset of LRCLIB YAML `lyricsfile` v1.0 (`lines:` / `words:`).
pub fn parse_lyricsfile_yaml(input: &str) -> Result<ParsedLyrics, ParseError> {
    if input.len() > MAX_LYRICS_BYTES {
        return Err(ParseError::InputTooLarge);
    }
    let mut lines: Vec<LyricLine> = Vec::new();
    let mut cur_line: Option<LyricLine> = None;
    let mut cur_word_time: Option<f64> = None;
    let mut in_words = false;

    for raw in input.lines() {
        let trimmed = raw.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        let indent = raw.bytes().take_while(|&b| b == b' ').count();
        if let Some(rest) = trimmed.strip_prefix("- ") {
            if in_words && indent >= 4 {
                if let Some((k, v)) = rest.split_once(':') {
                    let k = k.trim();
                    let v = unquote_yaml(v.trim());
                    if k == "start_ms" || k == "time_ms" {
                        cur_word_time = v.parse::<f64>().ok().map(|m| m / 1000.0);
                    } else if k == "time" || k == "start" {
                        cur_word_time = v.parse::<f64>().ok();
                    } else if k == "text" || k == "word" {
                        if let (Some(line), Some(wt)) = (cur_line.as_mut(), cur_word_time.take()) {
                            line.words.push(LyricWord {
                                time_s: wt,
                                text: v.to_owned(),
                            });
                        }
                    }
                }
            } else {
                if let Some(prev) = cur_line.take() {
                    if !prev.text.is_empty() {
                        lines.push(prev);
                    }
                }
                in_words = false;
                let mut nl = LyricLine {
                    time_s: 0.0,
                    end_s: None,
                    text: String::new(),
                    words: Vec::new(),
                };
                if let Some((k, v)) = rest.split_once(':') {
                    apply_yaml_line_field(&mut nl, k.trim(), unquote_yaml(v.trim()));
                }
                cur_line = Some(nl);
            }
            continue;
        }
        if let Some((k, v)) = trimmed.split_once(':') {
            let key = k.trim();
            let val = unquote_yaml(v.trim());
            if key == "words" {
                in_words = true;
                continue;
            }
            if in_words && indent >= 6 {
                if key == "start_ms" || key == "time_ms" {
                    cur_word_time = val.parse::<f64>().ok().map(|m| m / 1000.0);
                } else if key == "time" || key == "start" {
                    cur_word_time = val.parse::<f64>().ok();
                } else if key == "text" || key == "word" {
                    if let (Some(line), Some(wt)) = (cur_line.as_mut(), cur_word_time.take()) {
                        line.words.push(LyricWord {
                            time_s: wt,
                            text: val.to_owned(),
                        });
                    }
                }
            } else if let Some(line) = cur_line.as_mut() {
                in_words = false;
                apply_yaml_line_field(line, key, val);
            }
        }
    }
    if let Some(last) = cur_line {
        if !last.text.is_empty() {
            lines.push(last);
        }
    }
    lines.sort_by(|a, b| a.time_s.total_cmp(&b.time_s));
    fill_line_end_times(&mut lines);
    let has_word_sync = lines.iter().any(|l| !l.words.is_empty());
    let is_synced = !lines.is_empty();
    Ok(ParsedLyrics {
        lines,
        has_word_sync,
        is_synced,
        ..ParsedLyrics::default()
    })
}

fn apply_yaml_line_field(line: &mut LyricLine, key: &str, val: &str) {
    match key {
        "time_ms" | "start_ms" => {
            if let Ok(ms) = val.parse::<f64>() {
                if ms.is_finite() && ms >= 0.0 {
                    line.time_s = ms / 1000.0;
                }
            }
        }
        "end_ms" => {
            if let Ok(ms) = val.parse::<f64>() {
                if ms.is_finite() && ms >= 0.0 {
                    line.end_s = Some(ms / 1000.0);
                }
            }
        }
        "time" | "start" => {
            if let Ok(s) = val.parse::<f64>() {
                if s.is_finite() && s >= 0.0 {
                    line.time_s = s;
                }
            }
        }
        "end" => {
            if let Ok(s) = val.parse::<f64>() {
                if s.is_finite() && s >= 0.0 {
                    line.end_s = Some(s);
                }
            }
        }
        "text" | "line" => {
            line.text = val.to_owned();
        }
        _ => {}
    }
}

fn unquote_yaml(s: &str) -> &str {
    s.strip_prefix('"')
        .and_then(|r| r.strip_suffix('"'))
        .or_else(|| s.strip_prefix('\'').and_then(|r| r.strip_suffix('\'')))
        .unwrap_or(s)
}

/// Parses unsynced plain-text lyrics into fallback lines (`time_s = 0.0`).
pub fn parse_plain_lyrics(input: &str) -> Result<ParsedLyrics, ParseError> {
    if input.len() > MAX_LYRICS_BYTES {
        return Err(ParseError::InputTooLarge);
    }
    let input = input.strip_prefix('\u{FEFF}').unwrap_or(input);
    let mut lines: Vec<LyricLine> = Vec::new();
    let mut kept_text: Vec<&str> = Vec::new();
    for raw in input.lines() {
        let t = raw.trim_end_matches('\r').trim();
        if t.is_empty() {
            continue;
        }
        kept_text.push(t);
        lines.push(LyricLine {
            time_s: 0.0,
            end_s: None,
            text: t.to_owned(),
            words: Vec::new(),
        });
    }
    Ok(ParsedLyrics {
        lines,
        plain_text: if kept_text.is_empty() {
            None
        } else {
            Some(kept_text.join("\n"))
        },
        is_synced: false,
        ..ParsedLyrics::default()
    })
}

/// Merges bilingual `tlyric` LRC lines onto existing lines within `±0.25s`.
pub fn merge_translation_lrc(lines: &mut [LyricLine], tlyric: &str) {
    let Ok(trans) = parse_lrc(tlyric) else {
        return;
    };
    for tl in trans.lines {
        if let Some(target) = lines
            .iter_mut()
            .filter(|l| !l.text.is_empty() && (l.time_s - tl.time_s).abs() <= TLYRIC_MATCH_WINDOW_S)
            .min_by(|a, b| {
                (a.time_s - tl.time_s)
                    .abs()
                    .total_cmp(&(b.time_s - tl.time_s).abs())
            })
        {
            if target.text != tl.text && !target.text.contains(&tl.text) {
                target.text.push('\n');
                target.text.push_str(&tl.text);
            }
        }
    }
}

/// Inserts empty instrumental-break marker lines where silence exceeds `threshold_s` (`> 5.0s`).
pub fn insert_instrumental_breaks(lines: &mut Vec<LyricLine>, threshold_s: f64) {
    if lines.is_empty() || !threshold_s.is_finite() || threshold_s <= 0.0 {
        return;
    }
    let mut out: Vec<LyricLine> = Vec::with_capacity(lines.len() + 4);
    if lines[0].time_s > threshold_s {
        out.push(LyricLine {
            time_s: 0.0,
            end_s: Some(lines[0].time_s),
            text: String::new(),
            words: Vec::new(),
        });
    }
    for i in 0..lines.len() {
        let cur = lines[i].clone();
        let next_start = lines.get(i + 1).map(|n| n.time_s);
        let cur_end = cur.end_s;
        out.push(cur);
        if let Some(ns) = next_start {
            // Only insert mid-song break if line has an explicit end (e.g. word-sync/YRC/TimedText)
            // or start-to-start gap is substantially longer than a sung line.
            let gap_start = cur_end.unwrap_or(lines[i].time_s + 4.0);
            if ns - gap_start > threshold_s {
                out.push(LyricLine {
                    time_s: gap_start,
                    end_s: Some(ns),
                    text: String::new(),
                    words: Vec::new(),
                });
            }
        }
    }
    *lines = out;
}

/// Scales line and word timestamps by `ratio` (e.g. for slowed/sped-up remixes).
pub fn scale_timing(lines: &mut [LyricLine], ratio: f64) {
    if !ratio.is_finite() || ratio <= 0.0 {
        return;
    }
    for line in lines {
        line.time_s *= ratio;
        if let Some(end) = line.end_s.as_mut() {
            *end *= ratio;
        }
        for w in &mut line.words {
            w.time_s *= ratio;
        }
    }
}

/// Fills missing `end_s` values using the start time of the next line.
pub fn fill_line_end_times(lines: &mut [LyricLine]) {
    for i in 0..lines.len() {
        if lines[i].end_s.is_none() {
            if let Some(next_t) = lines.get(i + 1).map(|l| l.time_s) {
                if next_t > lines[i].time_s {
                    lines[i].end_s = Some(next_t);
                }
            }
        }
    }
}

/// Removes explicit credit/URL lines (e.g. `Lyrics by ...`, `作词`, `https://...`).
fn strip_credit_lines(lines: &mut Vec<LyricLine>) {
    lines.retain(|l| !is_credit_line(&l.text));
}

fn is_credit_line(text: &str) -> bool {
    let t = text.trim().to_lowercase();
    t.starts_with("作词")
        || t.starts_with("作曲")
        || t.starts_with("编曲")
        || t.starts_with("制作人")
        || t.starts_with("lyrics by")
        || t.starts_with("composed by")
        || t.starts_with("written by")
        || t.contains("http://")
        || t.contains("https://")
}

fn non_empty(s: &str) -> Option<String> {
    if s.is_empty() {
        None
    } else {
        Some(s.to_owned())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_standard_multi_timestamp_and_offset_lrc() {
        let lrc = "\
[ar:The Weeknd]
[ti:Blinding Lights]
[offset:+500]
[00:12.00][01:02.000]I said ooh
[00:15:50]I'm blinded by the lights
[00:20.00]Lyrics by someone
";
        let parsed = parse_lrc(lrc).unwrap_or_default();
        assert!(parsed.is_synced);
        assert!(!parsed.has_word_sync);
        assert_eq!(parsed.artist.as_deref(), Some("The Weeknd"));
        assert_eq!(parsed.title.as_deref(), Some("Blinding Lights"));
        assert_eq!(parsed.offset_ms, 500);
        // Trailing credit line removed; multi-stamp expanded into 2 sorted lines.
        assert_eq!(parsed.lines.len(), 3);
        assert!((parsed.lines[0].time_s - 11.5).abs() < 1e-6);
        assert_eq!(parsed.lines[0].text, "I said ooh");
        assert!((parsed.lines[1].time_s - 15.0).abs() < 1e-6);
        assert!((parsed.lines[2].time_s - 61.5).abs() < 1e-6);
    }

    #[test]
    fn parses_enhanced_word_lrc_and_vietnamese_utf8() {
        let lrc = "[00:05.00]<00:05.00>Uh, <00:05.40>áo <00:05.80>da, <00:06.10>kính";
        let parsed = parse_lrc(lrc).unwrap_or_default();
        assert!(parsed.has_word_sync);
        assert_eq!(parsed.lines.len(), 1);
        assert_eq!(parsed.lines[0].text, "Uh, áo da, kính");
        assert_eq!(parsed.lines[0].words.len(), 4);
        assert!((parsed.lines[0].words[1].time_s - 5.4).abs() < 1e-6);
        assert_eq!(parsed.lines[0].words[1].text, "áo ");
    }

    #[test]
    fn parses_yrc_lyricsfile_and_tlyric_merge() {
        let yrc = "[1000,2500](1000,500,0)Hello (1500,800,0)world";
        let parsed = parse_yrc(yrc).unwrap_or_default();
        assert!(parsed.has_word_sync);
        assert_eq!(parsed.lines[0].text, "Hello world");
        assert_eq!(parsed.lines[0].words.len(), 2);

        let mut lines = parsed.lines;
        merge_translation_lrc(&mut lines, "[00:01.10]Xin chào thế giới");
        assert!(lines[0].text.contains("Xin chào thế giới"));

        let yaml = "\
lines:
  - time_ms: 2000
    text: \"Em ơi đừng khóc\"
    words:
      - start_ms: 2000
        text: \"Em \"
      - start_ms: 2400
        text: \"ơi\"
";
        let yf = parse_lyricsfile_yaml(yaml).unwrap_or_default();
        assert!(yf.has_word_sync);
        assert_eq!(yf.lines.len(), 1);
        assert_eq!(yf.lines[0].text, "Em ơi đừng khóc");
        assert_eq!(yf.lines[0].words.len(), 2);
    }

    #[test]
    fn handles_malformed_utf8_bom_oversized_and_instrumental_breaks() {
        let bad = b"\xEF\xBB\xBF[00:10.00]Hello \xFF world";
        let decoded = decode_lyrics_bytes(bad).unwrap_or_default();
        let parsed = parse_lrc(&decoded).unwrap_or_default();
        assert_eq!(parsed.lines.len(), 1);
        assert!(parsed.lines[0].text.contains("Hello"));

        let huge = vec![b'a'; MAX_LYRICS_BYTES + 1];
        assert_eq!(decode_lyrics_bytes(&huge), Err(ParseError::InputTooLarge));

        let mut lines = vec![
            LyricLine {
                time_s: 12.0,
                end_s: Some(14.0),
                text: "First".to_owned(),
                words: vec![],
            },
            LyricLine {
                time_s: 25.0,
                end_s: Some(28.0),
                text: "Second".to_owned(),
                words: vec![],
            },
        ];
        insert_instrumental_breaks(&mut lines, INSTRUMENTAL_GAP_S);
        assert_eq!(lines.len(), 4);
        assert!(lines[0].text.is_empty()); // intro break 0..12s
        assert!(lines[2].text.is_empty()); // mid break 14..25s
    }

    #[test]
    fn plain_lyrics_fallback_works() {
        let p = parse_plain_lyrics("Line 1\n\nLine 2\r\nLine 3\n").unwrap_or_default();
        assert!(!p.is_synced);
        assert_eq!(p.lines.len(), 3);
        assert_eq!(p.plain_text.as_deref(), Some("Line 1\nLine 2\nLine 3"));
    }
}
