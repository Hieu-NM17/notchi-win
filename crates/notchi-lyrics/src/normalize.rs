//! Strict `O(n)` YouTube title normalization, multi-hypothesis `(artist, title)`
//! extraction, and dual-tier exact / Vietnamese ASCII-folded candidate scoring.
//!
//! Adapted from `toolbykien/NotchNeik` (`core/src/media/lrclib.rs`, MIT, commit `3a256b68`),
//! replacing the `continue 'groups` `O(n^2)` loop with a single-pass stack bracket stripper
//! and adding `"karaoke"` plus `notchi_protocol::text::fold_vietnamese_ascii` fallback.

use notchi_protocol::text::{fold_vietnamese_ascii, strip_invisible_format_chars};

/// Maximum title bytes retained before normalization (guards against adversarial input).
pub const MAX_TITLE_BYTES: usize = 512;

/// Maximum artist bytes retained before normalization.
pub const MAX_ARTIST_BYTES: usize = 256;

/// Maximum album bytes retained before normalization.
pub const MAX_ALBUM_BYTES: usize = 256;

/// Maximum deduplicated `(artist, title)` hypotheses emitted per browser track.
pub const MAX_GUESSES: usize = 4;

/// Minimum score required to accept a candidate lyrics record.
pub const MIN_SCORE: i32 = 40;

/// Minimum non-empty text lines required to reject stubs (unless `instrumental == true`).
pub const MIN_LINES: usize = 4;

/// Detected tempo-shift remix variant (derived from raw title before stripping).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Default)]
pub enum SpeedVariant {
    /// Standard playback speed.
    #[default]
    Normal,
    /// Slowed + reverb / daycore edit (`1.04..=1.50` slower).
    Slowed,
    /// Sped up / nightcore edit (`0.62..=0.96` faster).
    SpedUp,
}

impl SpeedVariant {
    /// Stable lowercase identifier for cache key derivation.
    #[must_use]
    pub const fn as_str(&self) -> &'static str {
        match self {
            Self::Normal => "normal",
            Self::Slowed => "slowed",
            Self::SpedUp => "sped_up",
        }
    }
}

/// Ranked `(artist, title)` search hypothesis generated from a noisy YouTube title.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TitleHypothesis {
    /// Candidate artist name (may be empty if unknown).
    pub artist: String,
    /// Candidate clean track title.
    pub title: String,
    /// `true` for live-stripped fallbacks that must only accept synced records fitting duration (`±8s`).
    pub allow_synced_only_if_duration_fits: bool,
}

/// Result of normalizing a raw SMTC track query.
#[derive(Clone, Debug, PartialEq)]
pub struct NormalizedQuery {
    /// Cleaned primary artist.
    pub artist: String,
    /// Cleaned primary track title.
    pub title: String,
    /// Cleaned album name (empty when absent).
    pub album: String,
    /// Optional track duration in seconds.
    pub duration_s: Option<f64>,
    /// Detected speed-shift variant.
    pub speed_variant: SpeedVariant,
    /// `true` when raw title signals a live performance.
    pub is_live: bool,
    /// `true` when raw title signals a karaoke / instrumental vocal-timing video.
    pub is_karaoke: bool,
    /// `true` when query originated from a desktop browser (enables extra hypotheses).
    pub is_browser: bool,
    /// Deduplicated ranked hypotheses (`<= MAX_GUESSES`, plus optional live-stripped fallback).
    pub hypotheses: Vec<TitleHypothesis>,
}

/// Truncates `s` to at most `max_bytes` on a valid UTF-8 character boundary.
#[must_use]
pub fn truncate_utf8_bytes(s: &str, max_bytes: usize) -> &str {
    if s.len() <= max_bytes {
        return s;
    }
    let mut end = max_bytes;
    while end > 0 && !s.is_char_boundary(end) {
        end -= 1;
    }
    &s[..end]
}

/// Strips control chars and invisible format chars, then truncates to `max_bytes`.
fn sanitize_field(raw: &str, max_bytes: usize) -> String {
    let no_fmt = strip_invisible_format_chars(raw);
    let cleaned: String = no_fmt
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect();
    truncate_utf8_bytes(cleaned.trim(), max_bytes)
        .trim()
        .to_owned()
}

/// Case-insensitive ASCII substring search returning a byte offset guaranteed to lie
/// on UTF-8 character boundaries of `haystack` (safe against Turkish `İ` / Kelvin `K`).
#[must_use]
pub fn find_ascii_ci(haystack: &str, needle: &str) -> Option<usize> {
    let nb = needle.as_bytes();
    if nb.is_empty() {
        return Some(0);
    }
    let hb = haystack.as_bytes();
    if nb.len() > hb.len() {
        return None;
    }
    (0..=hb.len() - nb.len()).find(|&i| {
        hb[i..i + nb.len()].eq_ignore_ascii_case(nb)
            && haystack.is_char_boundary(i)
            && haystack.is_char_boundary(i + nb.len())
    })
}

/// Returns `true` if `haystack` contains `needle` using ASCII case-insensitive matching.
fn contains_ascii_ci(haystack: &str, needle: &str) -> bool {
    find_ascii_ci(haystack, needle).is_some()
}

/// Detects slowed / sped-up variant from the raw title before tag stripping.
#[must_use]
pub fn detect_speed_variant(raw_title: &str) -> SpeedVariant {
    if contains_ascii_ci(raw_title, "sped up")
        || contains_ascii_ci(raw_title, "speed up")
        || contains_ascii_ci(raw_title, "nightcore")
    {
        SpeedVariant::SpedUp
    } else if contains_ascii_ci(raw_title, "slowed") || contains_ascii_ci(raw_title, "daycore") {
        SpeedVariant::Slowed
    } else {
        SpeedVariant::Normal
    }
}

/// Detects whether a title marks a live recording.
#[must_use]
pub fn detect_is_live(raw_title: &str) -> bool {
    contains_ascii_ci(raw_title, "(live")
        || contains_ascii_ci(raw_title, "[live")
        || contains_ascii_ci(raw_title, " - live")
        || contains_ascii_ci(raw_title, "live at ")
        || contains_ascii_ci(raw_title, "live session")
        || contains_ascii_ci(raw_title, "live version")
        || contains_ascii_ci(raw_title, "live performance")
}

/// Detects whether a title marks a karaoke/beat video.
#[must_use]
pub fn detect_is_karaoke(raw_title: &str) -> bool {
    contains_ascii_ci(raw_title, "karaoke")
        || contains_ascii_ci(raw_title, "instrumental")
        || contains_ascii_ci(raw_title, "(beat)")
        || contains_ascii_ci(raw_title, "[beat]")
}

/// Cleans noisy uploader channel suffixes (`" - Topic"`, `"VEVO"`, `" Official"`, `" Music"`).
#[must_use]
pub fn clean_channel_name(raw_artist: &str) -> String {
    let mut s = sanitize_field(raw_artist, MAX_ARTIST_BYTES);
    loop {
        let prev_len = s.len();
        for suffix in [" - topic", " - official", " official", " vevo", " music"] {
            if s.len() > suffix.len() {
                let start = s.len() - suffix.len();
                if s.is_char_boundary(start) && s[start..].eq_ignore_ascii_case(suffix) {
                    let candidate = s[..start].trim();
                    if candidate.chars().count() >= 2 {
                        s = candidate.to_owned();
                        break;
                    }
                }
            }
        }
        // Handle concatenated "ArtistVEVO" when leaving >= 2 chars.
        if s.len() > 4 {
            let start = s.len() - 4;
            if s.is_char_boundary(start) && s[start..].eq_ignore_ascii_case("vevo") {
                let candidate = s[..start].trim();
                if candidate.chars().count() >= 2 {
                    s = candidate.to_owned();
                }
            }
        }
        if s.len() == prev_len {
            break;
        }
    }
    s
}

/// Single-pass `O(n)` stack-based bracket noise stripper supporting `()`, `[]`, `【】`, `（）`.
///
/// Excises bracketed segments that match video/subtitle/audio noise tags while leaving
/// meaningful parenthetical subtitles intact and never returning an empty string when input
/// had non-noise content.
#[must_use]
pub fn strip_noise_brackets(input: &str, strip_live: bool) -> String {
    let mut stack: Vec<(char, usize)> = Vec::new();
    let mut remove_ranges: Vec<(usize, usize)> = Vec::new();

    for (idx, ch) in input.char_indices() {
        match ch {
            '(' | '[' | '【' | '（' => {
                stack.push((ch, idx));
            }
            ')' | ']' | '】' | '）' => {
                let expected = match ch {
                    ')' => '(',
                    ']' => '[',
                    '】' => '【',
                    '）' => '（',
                    _ => continue,
                };
                if let Some(pos) = stack.iter().rposition(|&(open, _)| open == expected) {
                    let (_, open_idx) = stack[pos];
                    stack.truncate(pos);
                    let inner_start = open_idx + expected.len_utf8();
                    let inner = &input[inner_start..idx];
                    if is_noise_bracket_content(inner, strip_live) {
                        remove_ranges.push((open_idx, idx + ch.len_utf8()));
                    }
                }
            }
            _ => {}
        }
    }

    if remove_ranges.is_empty() {
        return collapse_spaces(input);
    }

    // Merge overlapping/nested removal ranges in O(k log k) (k <= bracket count).
    remove_ranges.sort_unstable();
    let mut merged: Vec<(usize, usize)> = Vec::with_capacity(remove_ranges.len());
    for (s, e) in remove_ranges {
        if let Some(last) = merged.last_mut() {
            if s <= last.1 {
                if e > last.1 {
                    last.1 = e;
                }
                continue;
            }
        }
        merged.push((s, e));
    }

    let mut out = String::with_capacity(input.len());
    let mut cursor = 0;
    for (s, e) in merged {
        if s > cursor {
            out.push_str(&input[cursor..s]);
        }
        cursor = e;
    }
    if cursor < input.len() {
        out.push_str(&input[cursor..]);
    }
    let collapsed = collapse_spaces(&out);
    if collapsed.is_empty() {
        collapse_spaces(input)
    } else {
        collapsed
    }
}

const NOISE_WORDS: &[&str] = &[
    "official",
    "video",
    "lyric",
    "lyrics",
    "visualizer",
    "visualiser",
    "audio",
    "hd",
    "hq",
    "4k",
    "8k",
    "mv",
    "m/v",
    "pv",
    "explicit",
    "clean",
    "slowed",
    "reverb",
    "nightcore",
    "daycore",
    "sped",
    "speed",
    "performance",
    "radio",
    "edit",
    "remaster",
    "remastered",
    "music",
    "version",
    "ver",
    "full",
    "original",
    "vietsub",
    "kara",
    "karaoke",
    "beat",
    "instrumental",
    "sub",
    "engsub",
    "thaisub",
    "indosub",
    "lirik",
    "letra",
    "paroles",
    "testo",
    "songtext",
    "ost",
    "teaser",
    "trailer",
    "special",
    "clip",
    "color",
    "coded",
    "cc",
    "upscale",
    "upscaled",
    "60fps",
    "1080p",
    "hdr",
    "dolby",
    "atmos",
];

const NOISE_MULTI_SUBSTRINGS: &[&str] = &[
    "lời bài hát",
    "loi bai hat",
    "nhạc phim",
    "nhac phim",
    "lyrics + vietsub",
    "vietsub + kara",
    "ซับไทย",
    "แปลไทย",
    "เนื้อเพลง",
    "자막",
    "가사",
    "해석",
    "번역",
    "字幕",
    "中字",
    "歌詞",
    "歌词",
    "和訳",
    "翻譯",
    "翻译",
];

fn is_noise_bracket_content(inner: &str, strip_live: bool) -> bool {
    let trimmed = inner.trim();
    if trimmed.is_empty() {
        return true;
    }
    let lower_ascii = trimmed.to_lowercase();
    for phrase in NOISE_MULTI_SUBSTRINGS {
        if lower_ascii.contains(phrase) {
            return true;
        }
    }
    if contains_ascii_ci(trimmed, "feat.")
        || contains_ascii_ci(trimmed, "ft.")
        || contains_ascii_ci(trimmed, "feat ")
        || contains_ascii_ci(trimmed, "ft ")
        || (trimmed.len() >= 5
            && trimmed.is_char_boundary(5)
            && trimmed[..5].eq_ignore_ascii_case("with "))
        || contains_ascii_ci(trimmed, "prod.")
        || contains_ascii_ci(trimmed, "prod ")
    {
        return true;
    }
    if strip_live && contains_ascii_ci(trimmed, "live") {
        return true;
    }
    is_all_noise_words(trimmed, strip_live)
}

fn is_all_noise_words(trimmed: &str, strip_live: bool) -> bool {
    let mut saw_word = false;
    let mut all_noise = true;
    for tok in trimmed.split(|c: char| !c.is_alphanumeric() && c != '/') {
        if tok.is_empty() {
            continue;
        }
        saw_word = true;
        let is_year = tok.len() == 4
            && tok.bytes().all(|b| b.is_ascii_digit())
            && (tok.starts_with("19") || tok.starts_with("20"));
        let is_noise = tok.eq_ignore_ascii_case("and")
            || tok.eq_ignore_ascii_case("by")
            || tok.eq_ignore_ascii_case("x")
            || tok.eq_ignore_ascii_case("up")
            || (strip_live && tok.eq_ignore_ascii_case("live"))
            || is_year
            || NOISE_WORDS.iter().any(|w| tok.eq_ignore_ascii_case(w));
        if !is_noise {
            all_noise = false;
            break;
        }
    }
    saw_word && all_noise
}

fn is_pipe_noise(seg: &str) -> bool {
    let trimmed = seg.trim();
    if trimmed.is_empty() {
        return true;
    }
    let folded = trimmed.to_lowercase();
    let prefixes = [
        "album ",
        "ep ",
        "track ",
        "prod ",
        "prod.",
        "official ",
        "mv ",
        "m/v ",
        "teaser ",
        "trailer ",
        "nhạc phim",
        "nhac phim",
        "vietsub",
        "karaoke",
    ];
    if prefixes.iter().any(|p| folded.starts_with(p)) {
        return true;
    }
    // Only treat a pipe segment as noise if EVERY token is a known noise word/tag
    // (never drop real song titles like "HÃY TRAO CHO ANH ft. Snoop Dogg"!).
    is_all_noise_words(trimmed, false)
}

/// Strips trailing unbracketed noise tails (`"Official MV"`, `"Lyrics"`, `"HD"`, `"Karaoke"`, etc.)
/// and `ft.`/`feat.`/`(with ` clauses using UTF-8-safe ASCII case-insensitive slicing.
#[must_use]
pub fn clean_title_piece(raw: &str, strip_live: bool) -> String {
    let mut s = strip_noise_brackets(raw, strip_live);
    s = strip_feat_tail(&s);
    s = strip_noise_tails(&s);
    s = strip_outer_quotes(&s);
    collapse_spaces(&s)
}

fn strip_feat_tail(input: &str) -> String {
    for marker in [" feat. ", " ft. ", " feat ", " ft ", " featuring "] {
        if let Some(idx) = find_ascii_ci(input, marker) {
            let head = input[..idx].trim();
            if !head.is_empty() {
                return head.to_owned();
            }
        }
    }
    input.to_owned()
}

fn strip_noise_tails(input: &str) -> String {
    const TAILS: &[&str] = &[
        " - official music video",
        " - official video",
        " - official audio",
        " - official mv",
        " - official m/v",
        " - lyric video",
        " - lyrics video",
        " - lyrics",
        " - lyric",
        " - karaoke version",
        " - karaoke",
        " - remastered",
        " - remaster",
        " - hd",
        " - 4k",
        " official music video",
        " official video",
        " official audio",
        " official mv",
        " official m/v",
        " lyric video",
        " lyrics video",
        " karaoke version",
        " karaoke",
        " vietsub",
        " lyrics",
        " 4k",
        " hd",
        " hq",
    ];
    let mut s = input.trim().to_owned();
    loop {
        let before = s.len();
        for tail in TAILS {
            if s.len() > tail.len() {
                let start = s.len() - tail.len();
                if s.is_char_boundary(start) && s[start..].eq_ignore_ascii_case(tail) {
                    let head = s[..start].trim();
                    if !head.is_empty() {
                        s = head.to_owned();
                        break;
                    }
                }
            }
        }
        if s.len() == before {
            break;
        }
    }
    s
}

fn strip_outer_quotes(s: &str) -> String {
    let trimmed = s.trim();
    for (open, close) in [('"', '"'), ('\'', '\''), ('“', '”'), ('「', '」')] {
        if let Some(inner) = trimmed
            .strip_prefix(open)
            .and_then(|rest| rest.strip_suffix(close))
        {
            let inner = inner.trim();
            if !inner.is_empty() {
                return inner.to_owned();
            }
        }
    }
    trimmed.to_owned()
}

fn collapse_spaces(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut prev_space = true;
    for ch in s.chars() {
        if ch.is_whitespace() {
            if !prev_space {
                out.push(' ');
                prev_space = true;
            }
        } else {
            out.push(ch);
            prev_space = false;
        }
    }
    if out.ends_with(' ') {
        out.pop();
    }
    out
}

/// Splits a noisy title into `(left, right)` using `|` first (discarding pipe noise segments),
/// else the earliest of `" - "`, `" – "`, `" — "`.
///
/// Preserves hyphenated stage names like `"JACK - J97"` and `"Sơn Tùng M-TP"` because `|`
/// takes precedence over `" - "` and `"M-TP"` has no spaces around `-`.
fn split_title_segments(title: &str) -> Option<(String, String)> {
    if title.contains('|') {
        let kept: Vec<&str> = title
            .split('|')
            .map(str::trim)
            .filter(|seg| !is_pipe_noise(seg))
            .collect();
        if kept.len() >= 2 {
            return Some((kept[0].to_owned(), kept[1].to_owned()));
        }
        if let Some(only) = kept.first() {
            return split_dash_pair(only);
        }
        return None;
    }
    split_dash_pair(title)
}

fn split_dash_pair(s: &str) -> Option<(String, String)> {
    let mut earliest: Option<(usize, &str)> = None;
    for sep in [" - ", " \u{2013} ", " \u{2014} "] {
        if let Some(idx) = s.find(sep) {
            match earliest {
                Some((prev, _)) if idx >= prev => {}
                _ => earliest = Some((idx, sep)),
            }
        }
    }
    let (idx, sep) = earliest?;
    let left = s[..idx].trim();
    let right = s[idx + sep.len()..].trim();
    if left.is_empty() || right.is_empty() {
        None
    } else {
        Some((left.to_owned(), right.to_owned()))
    }
}

fn push_unique_hypothesis(out: &mut Vec<TitleHypothesis>, h: TitleHypothesis, max_len: usize) {
    if out.len() >= max_len || h.title.trim().is_empty() {
        return;
    }
    let key_a = fold_exact(&h.artist);
    let key_t = fold_exact(&h.title);
    if out.iter().any(|existing| {
        fold_exact(&existing.artist) == key_a
            && fold_exact(&existing.title) == key_t
            && existing.allow_synced_only_if_duration_fits == h.allow_synced_only_if_duration_fits
    }) {
        return;
    }
    out.push(h);
}

/// Normalizes raw SMTC track metadata and generates ranked `(artist, title)` hypotheses.
#[must_use]
pub fn normalize_query(
    raw_title: &str,
    raw_artist: &str,
    raw_album: &str,
    duration_s: Option<f64>,
    is_browser: bool,
) -> NormalizedQuery {
    let sanitized_title = sanitize_field(raw_title, MAX_TITLE_BYTES);
    let sanitized_album = sanitize_field(raw_album, MAX_ALBUM_BYTES);
    let speed_variant = detect_speed_variant(&sanitized_title);
    let is_live = detect_is_live(&sanitized_title);
    let is_karaoke = detect_is_karaoke(&sanitized_title);
    let channel = clean_channel_name(raw_artist);

    // First clean title while preserving `(Live)` markers so live records match first.
    let kept_title_stage = if sanitized_title.contains('|') {
        let kept: Vec<&str> = sanitized_title
            .split('|')
            .map(str::trim)
            .filter(|seg| !is_pipe_noise(seg))
            .collect();
        if kept.is_empty() {
            sanitized_title.clone()
        } else {
            kept.join(" | ")
        }
    } else {
        sanitized_title.clone()
    };

    let mut hypotheses: Vec<TitleHypothesis> = Vec::new();
    let split = split_title_segments(&kept_title_stage);

    let (primary_artist, primary_title) = if is_browser {
        if let Some((left_raw, right_raw)) = split {
            let left = clean_title_piece(&left_raw, false);
            let right = clean_title_piece(&right_raw, false);
            let left_noise = left.is_empty() || is_pipe_noise(&left_raw);
            let right_noise = right.is_empty() || is_pipe_noise(&right_raw);
            if right_noise && !left_noise {
                push_unique_hypothesis(
                    &mut hypotheses,
                    TitleHypothesis {
                        artist: channel.clone(),
                        title: left.clone(),
                        allow_synced_only_if_duration_fits: false,
                    },
                    MAX_GUESSES,
                );
                (channel.clone(), left)
            } else if left_noise && !right_noise {
                push_unique_hypothesis(
                    &mut hypotheses,
                    TitleHypothesis {
                        artist: channel.clone(),
                        title: right.clone(),
                        allow_synced_only_if_duration_fits: false,
                    },
                    MAX_GUESSES,
                );
                (channel.clone(), right)
            } else {
                let left_artist = clean_channel_name(&left);
                // Hypothesis 1: Artist - Title (or Artist | Title)
                push_unique_hypothesis(
                    &mut hypotheses,
                    TitleHypothesis {
                        artist: left_artist.clone(),
                        title: right.clone(),
                        allow_synced_only_if_duration_fits: false,
                    },
                    MAX_GUESSES,
                );
                // Hypothesis 2: Title - Artist (or Title | Artist)
                push_unique_hypothesis(
                    &mut hypotheses,
                    TitleHypothesis {
                        artist: clean_channel_name(&right),
                        title: left.clone(),
                        allow_synced_only_if_duration_fits: false,
                    },
                    MAX_GUESSES,
                );
                if !channel.is_empty() {
                    // Hypothesis 3: Channel artist + left side (e.g. "Như Một Người Rưng - ... | OSAD")
                    push_unique_hypothesis(
                        &mut hypotheses,
                        TitleHypothesis {
                            artist: channel.clone(),
                            title: left.clone(),
                            allow_synced_only_if_duration_fits: false,
                        },
                        MAX_GUESSES,
                    );
                    // Hypothesis 4: Channel artist + right side
                    push_unique_hypothesis(
                        &mut hypotheses,
                        TitleHypothesis {
                            artist: channel.clone(),
                            title: right.clone(),
                            allow_synced_only_if_duration_fits: false,
                        },
                        MAX_GUESSES,
                    );
                }
                (left_artist, right)
            }
        } else {
            let clean = clean_title_piece(&kept_title_stage, false);
            push_unique_hypothesis(
                &mut hypotheses,
                TitleHypothesis {
                    artist: channel.clone(),
                    title: clean.clone(),
                    allow_synced_only_if_duration_fits: false,
                },
                MAX_GUESSES,
            );
            (channel.clone(), clean)
        }
    } else {
        let clean = clean_title_piece(&sanitized_title, false);
        push_unique_hypothesis(
            &mut hypotheses,
            TitleHypothesis {
                artist: channel.clone(),
                title: clean.clone(),
                allow_synced_only_if_duration_fits: false,
            },
            MAX_GUESSES,
        );
        (channel, clean)
    };

    // Lower-priority live-stripped fallback (only accepts synced records matching duration ±8s).
    if is_live {
        let stripped_live = clean_title_piece(&primary_title, true);
        if !stripped_live.is_empty() && fold_exact(&stripped_live) != fold_exact(&primary_title) {
            push_unique_hypothesis(
                &mut hypotheses,
                TitleHypothesis {
                    artist: primary_artist.clone(),
                    title: stripped_live,
                    allow_synced_only_if_duration_fits: true,
                },
                MAX_GUESSES + 1,
            );
        }
    }

    NormalizedQuery {
        artist: primary_artist,
        title: primary_title,
        album: sanitized_album,
        duration_s: duration_s.filter(|d| d.is_finite() && *d > 0.0),
        speed_variant,
        is_live,
        is_karaoke,
        is_browser,
        hypotheses,
    }
}

/// Exact Unicode-preserving fold retaining Vietnamese tone marks (`á`, `đ`, `ơ`, `ư`, etc.),
/// keeping only alphanumeric characters separated by single spaces.
#[must_use]
pub fn fold_exact(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut prev_space = true;
    for ch in input.chars().flat_map(char::to_lowercase) {
        if ch.is_alphanumeric() {
            out.push(ch);
            prev_space = false;
        } else if !prev_space {
            out.push(' ');
            prev_space = true;
        }
    }
    if out.ends_with(' ') {
        out.pop();
    }
    out
}

/// ASCII diacritic-folded normalization delegating to `notchi_protocol::text::fold_vietnamese_ascii`.
#[must_use]
pub fn fold_ascii(input: &str) -> String {
    let folded = fold_vietnamese_ascii(input);
    let mut out = String::with_capacity(folded.len());
    let mut prev_space = true;
    for ch in folded.chars() {
        if ch.is_alphanumeric() {
            out.push(ch);
            prev_space = false;
        } else if !prev_space {
            out.push(' ');
            prev_space = true;
        }
    }
    if out.ends_with(' ') {
        out.pop();
    }
    out
}

/// Computes token overlap ratio in `[0.0, 1.0]` (Jaccard-like recall over query tokens).
#[must_use]
pub fn token_overlap(query_folded: &str, candidate_folded: &str) -> f64 {
    let q_tokens: Vec<&str> = query_folded.split_whitespace().collect();
    if q_tokens.is_empty() {
        return 0.0;
    }
    let c_tokens: Vec<&str> = candidate_folded.split_whitespace().collect();
    if c_tokens.is_empty() {
        return 0.0;
    }
    let matches = q_tokens.iter().filter(|qt| c_tokens.contains(qt)).count();
    (matches as f64) / (q_tokens.len().max(c_tokens.len()) as f64)
}

/// Checks whether two artist strings share a primary artist (handling `feat.`, `,`, `x`, `&`).
#[must_use]
pub fn shares_artist(query_artist: &str, candidate_artist: &str) -> bool {
    let qa = fold_exact(query_artist);
    let ca = fold_exact(candidate_artist);
    if !qa.is_empty() && !ca.is_empty() {
        if qa == ca || qa.contains(&ca) || ca.contains(&qa) {
            return true;
        }
        if split_artist_atoms(query_artist)
            .iter()
            .any(|a| split_artist_atoms(candidate_artist).contains(a))
        {
            return true;
        }
    }
    let qa_ascii = fold_ascii(query_artist);
    let ca_ascii = fold_ascii(candidate_artist);
    if qa_ascii.is_empty() || ca_ascii.is_empty() {
        return false;
    }
    qa_ascii == ca_ascii || qa_ascii.contains(&ca_ascii) || ca_ascii.contains(&qa_ascii)
}

fn split_artist_atoms(raw: &str) -> Vec<String> {
    let mut parts = Vec::new();
    let lower = raw.to_lowercase();
    for seg in lower.split([',', '&', '/', ';']) {
        for sub in seg.split(" x ") {
            let f = fold_exact(sub);
            if !f.is_empty() {
                parts.push(f);
            }
        }
    }
    parts
}

/// Computes speed-scale ratio `record_s / playing_s` if valid for a slowed/sped-up variant.
#[must_use]
pub fn speed_scale_ratio(variant: SpeedVariant, playing_s: f64, record_s: f64) -> Option<f64> {
    if !playing_s.is_finite() || !record_s.is_finite() || playing_s <= 1.0 || record_s <= 1.0 {
        return None;
    }
    let ratio = record_s / playing_s;
    match variant {
        SpeedVariant::Normal => None,
        // Slowed playing is longer than studio record -> record / playing < 1.0?
        // Wait: RFC-03 §2.2 says Slowed valid ratio 1.04..=1.50 (playing_s / record_s).
        SpeedVariant::Slowed => {
            let playback_stretch = playing_s / record_s;
            if (1.04..=1.50).contains(&playback_stretch) {
                Some(ratio)
            } else {
                None
            }
        }
        SpeedVariant::SpedUp => {
            let playback_stretch = playing_s / record_s;
            if (0.62..=0.96).contains(&playback_stretch) {
                Some(ratio)
            } else {
                None
            }
        }
    }
}

/// Inputs describing a candidate lyrics record for unified scoring.
#[derive(Clone, Debug)]
pub struct CandidateScoreInput<'a> {
    /// Candidate track title.
    pub title: &'a str,
    /// Candidate artist name.
    pub artist: &'a str,
    /// Candidate duration in seconds.
    pub duration_s: Option<f64>,
    /// Whether the candidate has line-synced lyrics.
    pub has_synced: bool,
    /// Whether the candidate has word-synced lyrics (`lyricsfile` or YRC).
    pub has_word_sync: bool,
    /// Whether the candidate is marked instrumental.
    pub instrumental: bool,
}

/// Scores a candidate record against a normalized `(artist, title)` query.
///
/// Returns `None` if the candidate fails duration compatibility, lacks artist agreement
/// on an ASCII diacritic-folded fallback, or scores below [`MIN_SCORE`].
#[must_use]
pub fn score_candidate(
    query_artist: &str,
    query_title: &str,
    playing_s: Option<f64>,
    speed_variant: SpeedVariant,
    allow_synced_only_if_duration_fits: bool,
    cand: &CandidateScoreInput<'_>,
) -> Option<i32> {
    let qt = fold_exact(query_title);
    let ct = fold_exact(cand.title);
    if qt.is_empty() || ct.is_empty() {
        return None;
    }

    if allow_synced_only_if_duration_fits {
        if !cand.has_synced {
            return None;
        }
        if let (Some(p), Some(c)) = (playing_s, cand.duration_s) {
            if (c - p).abs() > 8.0 {
                return None;
            }
        }
    }

    let artist_exact = !query_artist.is_empty()
        && fold_exact(query_artist) == fold_exact(cand.artist)
        && !fold_exact(cand.artist).is_empty();
    let artist_exact_ascii = !query_artist.is_empty()
        && fold_ascii(query_artist) == fold_ascii(cand.artist)
        && !fold_ascii(cand.artist).is_empty();
    let artist_shared = !query_artist.is_empty() && shares_artist(query_artist, cand.artist);

    // Exact Unicode-preserving title match first; fallback to Vietnamese ASCII-folded with -4 penalty.
    let mut used_ascii_fallback = false;
    let mut score: i32 = if qt == ct {
        40
    } else {
        let overlap = token_overlap(&qt, &ct);
        if overlap >= 0.60 {
            (overlap * 35.0).round() as i32
        } else {
            let qt_a = fold_ascii(query_title);
            let ct_a = fold_ascii(cand.title);
            if qt_a == ct_a && !qt_a.is_empty() {
                used_ascii_fallback = true;
                36
            } else {
                let overlap_a = token_overlap(&qt_a, &ct_a);
                if overlap_a >= 0.60 {
                    used_ascii_fallback = true;
                    ((overlap_a * 35.0).round() as i32) - 4
                } else {
                    return None;
                }
            }
        }
    };

    if used_ascii_fallback && (!artist_shared || playing_s.is_none() || cand.duration_s.is_none()) {
        // ADR-005: ASCII diacritic-folded fallback requires artist + duration agreement.
        return None;
    }

    if artist_exact {
        score += 30;
    } else if artist_exact_ascii || artist_shared {
        score += 25;
    }

    if let (Some(p), Some(c)) = (playing_s, cand.duration_s) {
        if p.is_finite() && c.is_finite() && p > 0.0 && c > 0.0 {
            if speed_variant == SpeedVariant::Normal {
                let diff = (c - p).abs();
                if diff > 25.0 {
                    return None;
                }
                if diff <= 2.0 {
                    score += 25;
                } else if diff <= 5.0 {
                    score += 15;
                } else if diff <= 6.0 {
                    score += 10;
                } else if diff > 15.0 {
                    score -= 10;
                }
            } else if speed_scale_ratio(speed_variant, p, c).is_some() {
                score += 15;
            } else {
                return None;
            }
        }
    }

    if cand.has_synced {
        score += 20;
    }
    if cand.has_word_sync {
        score += 15;
    }

    if score >= MIN_SCORE {
        Some(score)
    } else {
        None
    }
}

/// Relaxed Official-MV scoring fallback allowing `-15..=+210 s` duration slack
/// (e.g. drama intro/outro skits on YouTube MVs) only when title and artist match strongly.
#[must_use]
pub fn score_candidate_mv_relaxed(
    query_artist: &str,
    query_title: &str,
    mv_duration_s: f64,
    cand: &CandidateScoreInput<'_>,
) -> Option<i32> {
    if !mv_duration_s.is_finite() || mv_duration_s < 60.0 {
        return None;
    }
    let cand_s = cand.duration_s?;
    if !cand_s.is_finite() || cand_s < 45.0 {
        return None;
    }
    let diff = mv_duration_s - cand_s;
    if !(-15.0..=210.0).contains(&diff) {
        return None;
    }
    let qt = fold_exact(query_title);
    let ct = fold_exact(cand.title);
    let qt_a = fold_ascii(query_title);
    let ct_a = fold_ascii(cand.title);
    if qt.is_empty() || ct.is_empty() {
        return None;
    }
    let title_exact = qt == ct;
    let title_overlap = token_overlap(&qt, &ct);
    let title_ascii_exact = !qt_a.is_empty() && qt_a == ct_a;
    let title_ascii_overlap = token_overlap(&qt_a, &ct_a);
    let title_score = if title_exact {
        40
    } else if title_overlap >= 0.82 {
        (title_overlap * 36.0).round() as i32
    } else if title_ascii_exact {
        36
    } else if title_ascii_overlap >= 0.82 {
        ((title_ascii_overlap * 36.0).round() as i32) - 4
    } else {
        return None;
    };

    let artist_ok = if query_artist.trim().is_empty() {
        false
    } else {
        let qa = fold_ascii(query_artist);
        let ca = fold_ascii(cand.artist);
        (!qa.is_empty() && qa == ca)
            || shares_artist(query_artist, cand.artist)
            || token_overlap(&qa, &ca) >= 0.70
    };
    if !artist_ok {
        return None;
    }

    let mut score = title_score + 26;
    if cand.has_synced {
        score += 20;
    }
    if cand.has_word_sync {
        score += 15;
    }
    if diff.abs() <= 45.0 {
        score += 8;
    }
    if score >= MIN_SCORE {
        Some(score)
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bracket_stripper_is_linear_and_handles_nested_and_cjk() {
        let evil = "(mv) ".repeat(1_000);
        let stripped = strip_noise_brackets(&evil, false);
        assert!(!stripped.is_empty()); // Never collapses to empty if all noise

        let s = "Song Name (Official Music Video) [4K] [Vietsub + Kara] 【Lyrics】 （HD）";
        assert_eq!(strip_noise_brackets(s, false), "Song Name");

        // Preserves meaningful non-noise subtitle.
        let meaningful = "Song Name (Acoustic) [Official MV]";
        assert_eq!(
            strip_noise_brackets(meaningful, false),
            "Song Name (Acoustic)"
        );

        // Turkish capital dotted I and Kelvin sign do not panic on ASCII-CI slice search.
        let tricky = "İstanbul Kelvin feat. Guest";
        assert_eq!(clean_title_piece(tricky, false), "İstanbul Kelvin");
    }

    #[test]
    fn normalizes_vietnamese_pipe_titles_and_hyphenated_artists() {
        let q = normalize_query(
            "JACK - J97 | NGƯỜI DƯNG | Album TAM THÁI TỬ - Track No.2",
            "J97 Official",
            "",
            Some(250.0),
            true,
        );
        assert_eq!(q.artist, "JACK - J97");
        assert_eq!(q.title, "NGƯỜI DƯNG");
        assert!(q.hypotheses.len() <= MAX_GUESSES);

        let q2 = normalize_query(
            "SƠN TÙNG M-TP | HÃY TRAO CHO ANH ft. Snoop Dogg | Official MV",
            "Sơn Tùng M-TP Official",
            "",
            Some(245.0),
            true,
        );
        assert_eq!(q2.artist, "SƠN TÙNG M-TP");
        assert_eq!(q2.title, "HÃY TRAO CHO ANH");

        let q3 = normalize_query(
            "Như Một Người Rưng - Chủ Tịch Mai x Giám Đốc Hà | Official M/V",
            "OSAD Official",
            "",
            Some(210.0),
            true,
        );
        assert!(q3
            .hypotheses
            .iter()
            .any(|h| h.artist == "OSAD" && h.title == "Như Một Người Rưng"));
    }

    #[test]
    fn handles_channel_cleanup_karaoke_live_and_speed_variants() {
        assert_eq!(clean_channel_name("The Weeknd - Topic"), "The Weeknd");
        assert_eq!(clean_channel_name("TaylorSwiftVEVO"), "TaylorSwift");
        assert_eq!(clean_channel_name("BTS Official"), "BTS");
        assert_eq!(clean_channel_name("Adele Music"), "Adele");

        let karaoke = normalize_query(
            "Lạc Trôi [Karaoke] (Beat)",
            "Karaoke VN",
            "",
            Some(233.0),
            true,
        );
        assert!(karaoke.is_karaoke);
        assert_eq!(karaoke.title, "Lạc Trôi");

        let live = normalize_query(
            "Fix You (Live at Tokyo Dome)",
            "Coldplay",
            "",
            Some(310.0),
            true,
        );
        assert!(live.is_live);
        assert!(live
            .hypotheses
            .iter()
            .any(|h| h.title == "Fix You" && h.allow_synced_only_if_duration_fits));

        let slowed = normalize_query(
            "After Dark (Slowed + Reverb)",
            "Mr.Kitty",
            "",
            Some(280.0),
            true,
        );
        assert_eq!(slowed.speed_variant, SpeedVariant::Slowed);
        assert!(speed_scale_ratio(SpeedVariant::Slowed, 280.0, 230.0).is_some());
    }

    #[test]
    fn scoring_handles_vietnamese_diacritic_fallback_kpop_and_jpop() {
        // Unaccented YouTube title matches accented LRCLIB record with artist + duration agreement.
        let vn = CandidateScoreInput {
            title: "Hãy Trao Cho Anh",
            artist: "Sơn Tùng M-TP",
            duration_s: Some(245.0),
            has_synced: true,
            has_word_sync: false,
            instrumental: false,
        };
        let exact = score_candidate(
            "SƠN TÙNG M-TP",
            "HÃY TRAO CHO ANH",
            Some(245.0),
            SpeedVariant::Normal,
            false,
            &vn,
        );
        let folded = score_candidate(
            "SON TUNG M-TP",
            "HAY TRAO CHO ANH",
            Some(245.0),
            SpeedVariant::Normal,
            false,
            &vn,
        );
        assert!(exact.is_some());
        assert!(folded.is_some());
        assert!(exact.unwrap_or(0) > folded.unwrap_or(0));

        // Pure ASCII-folded fallback ("LAC TROI" vs "Lạc Trôi") requires duration per ADR-005.
        let lac_troi = CandidateScoreInput {
            title: "Lạc Trôi",
            artist: "Sơn Tùng M-TP",
            duration_s: Some(233.0),
            has_synced: true,
            has_word_sync: false,
            instrumental: false,
        };
        assert_eq!(
            score_candidate(
                "SON TUNG M-TP",
                "LAC TROI",
                None,
                SpeedVariant::Normal,
                false,
                &lac_troi
            ),
            None
        );
        assert!(score_candidate(
            "SON TUNG M-TP",
            "LAC TROI",
            Some(233.0),
            SpeedVariant::Normal,
            false,
            &lac_troi
        )
        .is_some());

        // K-pop and J-pop Unicode titles match cleanly.
        let kpop = CandidateScoreInput {
            title: "봄날",
            artist: "BTS",
            duration_s: Some(274.0),
            has_synced: true,
            has_word_sync: true,
            instrumental: false,
        };
        assert!(
            score_candidate(
                "BTS",
                "봄날",
                Some(274.0),
                SpeedVariant::Normal,
                false,
                &kpop
            )
            .unwrap_or(0)
                >= 100
        );

        let jpop = CandidateScoreInput {
            title: "夜に駆ける",
            artist: "YOASOBI",
            duration_s: Some(261.0),
            has_synced: true,
            has_word_sync: false,
            instrumental: false,
        };
        assert!(score_candidate(
            "YOASOBI",
            "夜に駆ける",
            Some(260.0),
            SpeedVariant::Normal,
            false,
            &jpop
        )
        .is_some());
    }

    #[test]
    fn scoring_rejects_large_duration_mismatch_and_prefers_synced_close_match() {
        let plain = CandidateScoreInput {
            title: "Blinding Lights",
            artist: "The Weeknd",
            duration_s: Some(200.0),
            has_synced: false,
            has_word_sync: false,
            instrumental: false,
        };
        let synced = CandidateScoreInput {
            title: "Blinding Lights",
            artist: "The Weeknd",
            duration_s: Some(201.0),
            has_synced: true,
            has_word_sync: false,
            instrumental: false,
        };
        let bad_dur = CandidateScoreInput {
            title: "Blinding Lights",
            artist: "The Weeknd",
            duration_s: Some(260.0),
            has_synced: true,
            has_word_sync: false,
            instrumental: false,
        };
        let s_plain = score_candidate(
            "The Weeknd",
            "Blinding Lights",
            Some(200.0),
            SpeedVariant::Normal,
            false,
            &plain,
        )
        .unwrap_or(0);
        let s_synced = score_candidate(
            "The Weeknd",
            "Blinding Lights",
            Some(200.0),
            SpeedVariant::Normal,
            false,
            &synced,
        )
        .unwrap_or(0);
        assert!(s_synced > s_plain);
        assert_eq!(
            score_candidate(
                "The Weeknd",
                "Blinding Lights",
                Some(200.0),
                SpeedVariant::Normal,
                false,
                &bad_dur
            ),
            None
        );
    }
}
