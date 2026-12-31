//! Shared text normalization, Vietnamese diacritic folding, browser stem matching,
//! UTF-16 span conversion (for DirectWrite `DWRITE_TEXT_RANGE`), and grapheme-safe
//! ellipsis truncation.

/// Browser executable/AppUserModelID stems recognized for YouTube/SMTC media handling.
///
/// Mirrors ADR-005 and excludes `_crx_` PWAs in [`is_browser_app_id`].
pub const BROWSER_STEMS: &[&str] = &[
    "chrome",
    "msedge",
    "microsoftedge",
    "brave",
    "opera",
    "firefox",
    "vivaldi",
    "zen",
    "arc",
    "librewolf",
    "waterfox",
    "floorp",
];

/// UTF-16 code-unit span corresponding to DirectWrite's `DWRITE_TEXT_RANGE`.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, Hash, Default, serde::Serialize, serde::Deserialize,
)]
pub struct Utf16Span {
    /// Zero-based UTF-16 code-unit offset from the start of the string.
    pub start: u32,
    /// Length in UTF-16 code units.
    pub len: u32,
}

impl Utf16Span {
    /// Creates a new UTF-16 span.
    #[must_use]
    pub const fn new(start: u32, len: u32) -> Self {
        Self { start, len }
    }

    /// Returns `true` when the span covers zero UTF-16 code units.
    #[must_use]
    pub const fn is_empty(&self) -> bool {
        self.len == 0
    }

    /// Returns the exclusive end offset in UTF-16 code units (saturating).
    #[must_use]
    pub const fn end(&self) -> u32 {
        self.start.saturating_add(self.len)
    }
}

/// Strips zero-width and invisible bidirectional format characters (e.g., `U+200B`,
/// `U+200C`, `U+200D`, `U+FEFF`, and directional isolates `U+2066..=U+2069`).
#[must_use]
pub fn strip_invisible_format_chars(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for ch in input.chars() {
        if !is_invisible_format_char(ch) {
            out.push(ch);
        }
    }
    out
}

const fn is_invisible_format_char(ch: char) -> bool {
    matches!(
        ch,
        '\u{200B}' // ZERO WIDTH SPACE
            | '\u{200C}' // ZERO WIDTH NON-JOINER
            | '\u{200D}' // ZERO WIDTH JOINER
            | '\u{200E}' // LEFT-TO-RIGHT MARK
            | '\u{200F}' // RIGHT-TO-LEFT MARK
            | '\u{202A}'..='\u{202E}' // Bidi embedding / override
            | '\u{2060}' // WORD JOINER
            | '\u{2066}'..='\u{2069}' // Bidi directional isolates (LRI, RLI, FSI, PDI)
            | '\u{FEFF}' // ZERO WIDTH NO-BREAK SPACE / BOM
    )
}

const fn is_combining_mark(ch: char) -> bool {
    matches!(
        ch,
        '\u{0300}'..='\u{036F}' // Combining Diacritical Marks
            | '\u{1AB0}'..='\u{1AFF}' // Combining Diacritical Marks Extended
            | '\u{1DC0}'..='\u{1DFF}' // Combining Diacritical Marks Supplement
            | '\u{20D0}'..='\u{20FF}' // Combining Diacritical Marks for Symbols
            | '\u{FE20}'..='\u{FE2F}' // Combining Half Marks
    )
}

/// Maps precomposed Vietnamese (and closely related Latin) vowels plus `đ`/`Đ`
/// to lowercase ASCII base letters.
const fn fold_precomposed_latin(ch: char) -> Option<char> {
    match ch {
        'đ' | 'Đ' => Some('d'),
        'à' | 'á' | 'ả' | 'ã' | 'ạ' | 'ă' | 'ằ' | 'ắ' | 'ẳ' | 'ẵ' | 'ặ' | 'â' | 'ầ' | 'ấ' | 'ẩ'
        | 'ẫ' | 'ậ' | 'À' | 'Á' | 'Ả' | 'Ã' | 'Ạ' | 'Ă' | 'Ằ' | 'Ắ' | 'Ẳ' | 'Ẵ' | 'Ặ' | 'Â'
        | 'Ầ' | 'Ấ' | 'Ẩ' | 'Ẫ' | 'Ậ' | 'ä' | 'Ä' | 'å' | 'Å' => Some('a'),
        'è' | 'é' | 'ẻ' | 'ẽ' | 'ẹ' | 'ê' | 'ề' | 'ế' | 'ể' | 'ễ' | 'ệ' | 'È' | 'É' | 'Ẻ' | 'Ẽ'
        | 'Ẹ' | 'Ê' | 'Ề' | 'Ế' | 'Ể' | 'Ễ' | 'Ệ' | 'ë' | 'Ë' => Some('e'),
        'ì' | 'í' | 'ỉ' | 'ĩ' | 'ị' | 'Ì' | 'Í' | 'Ỉ' | 'Ĩ' | 'Ị' | 'ï' | 'Ï' | 'î' | 'Î' => {
            Some('i')
        }
        'ò' | 'ó' | 'ỏ' | 'õ' | 'ọ' | 'ô' | 'ồ' | 'ố' | 'ổ' | 'ỗ' | 'ộ' | 'ơ' | 'ờ' | 'ớ' | 'ở'
        | 'ỡ' | 'ợ' | 'Ò' | 'Ó' | 'Ỏ' | 'Õ' | 'Ọ' | 'Ô' | 'Ồ' | 'Ố' | 'Ổ' | 'Ỗ' | 'Ộ' | 'Ơ'
        | 'Ờ' | 'Ớ' | 'Ở' | 'Ỡ' | 'Ợ' | 'ö' | 'Ö' => Some('o'),
        'ù' | 'ú' | 'ủ' | 'ũ' | 'ụ' | 'ư' | 'ừ' | 'ứ' | 'ử' | 'ữ' | 'ự' | 'Ù' | 'Ú' | 'Ủ' | 'Ũ'
        | 'Ụ' | 'Ư' | 'Ừ' | 'Ứ' | 'Ử' | 'Ữ' | 'Ự' | 'ü' | 'Ü' => Some('u'),
        'ỳ' | 'ý' | 'ỷ' | 'ỹ' | 'ỵ' | 'Ỳ' | 'Ý' | 'Ỷ' | 'Ỹ' | 'Ỵ' | 'ÿ' | 'Ÿ' => {
            Some('y')
        }
        'ç' | 'Ç' => Some('c'),
        'ñ' | 'Ñ' => Some('n'),
        _ => None,
    }
}

/// Folds Vietnamese diacritics (both NFC precomposed and NFD combining sequences)
/// and `đ`/`Đ` to lowercase ASCII.
#[must_use]
pub fn fold_vietnamese_ascii(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for ch in input.chars() {
        if is_combining_mark(ch) {
            continue;
        }
        if let Some(ascii) = fold_precomposed_latin(ch) {
            out.push(ascii);
        } else {
            for lower in ch.to_lowercase() {
                if !is_combining_mark(lower) {
                    out.push(lower);
                }
            }
        }
    }
    out
}

/// Returns `true` if `app_id` matches a desktop browser in [`BROWSER_STEMS`]
/// or a 16-hex-digit Firefox install hash AppUserModelID, **excluding** `_crx_` PWAs.
#[must_use]
pub fn is_browser_app_id(app_id: &str) -> bool {
    let cleaned = normalize_app_id(app_id);
    if cleaned.is_empty() || cleaned.contains("_crx_") {
        return false;
    }
    matches_browser_id(&cleaned)
}

/// Returns `true` if `app_id` matches a desktop browser **or** a Chromium `_crx_` PWA.
///
/// Used by playback-timeline buffering freezes (ADR-005), where Chromium PWAs such
/// as YouTube Music behave like Chromium browsers (`playback_rate == 0.0` buffering).
#[must_use]
pub fn is_browser_or_pwa_app_id(app_id: &str) -> bool {
    let cleaned = normalize_app_id(app_id);
    if cleaned.is_empty() {
        return false;
    }
    if cleaned.contains("_crx_") || cleaned.contains("youtube") || cleaned.contains("ytmusic") {
        return true;
    }
    matches_browser_id(&cleaned)
}

fn normalize_app_id(raw: &str) -> String {
    let stripped = strip_invisible_format_chars(raw);
    let trimmed = stripped.trim().to_ascii_lowercase();
    let basename = trimmed
        .rsplit(['\\', '/'])
        .next()
        .unwrap_or(trimmed.as_str());
    basename.strip_suffix(".exe").unwrap_or(basename).to_owned()
}

fn matches_browser_id(cleaned: &str) -> bool {
    if is_firefox_hex_hash(cleaned) {
        return true;
    }
    let mut prev_token = "";
    for token in cleaned.split(|c: char| !c.is_ascii_alphanumeric()) {
        if token.is_empty() {
            continue;
        }
        if (prev_token == "microsoft" && token == "edge")
            || (prev_token == "google" && token == "chrome")
        {
            return true;
        }
        if is_firefox_hex_hash(token) || BROWSER_STEMS.contains(&token) {
            return true;
        }
        // Handle compound package tokens like `operagxstable`, `googlechrome`,
        // `microsoftedgestable`, `firefoxdeveloperedition` without matching short
        // 3-letter words like `search` or `frozen`.
        for stem in BROWSER_STEMS {
            if stem.len() >= 5 && (token.starts_with(stem) || token.ends_with(stem)) {
                return true;
            }
        }
        if token == "zenbrowser"
            || token == "arcbrowser"
            || token.contains("coccoc")
            || token.contains("chromium")
            || token.contains("thorium")
            || token.contains("whale")
            || token.contains("yandex")
        {
            return true;
        }
        prev_token = token;
    }
    false
}

fn is_firefox_hex_hash(token: &str) -> bool {
    token.len() == 16 && token.bytes().all(|b| b.is_ascii_hexdigit())
}

/// Converts a UTF-8 byte range `[byte_start, byte_end)` within `text` into a
/// [`Utf16Span`] suitable for DirectWrite.
///
/// Out-of-bounds offsets are clamped to `text.len()`, reversed ranges collapse
/// to length `0`, and non-boundary byte offsets snap safely to valid UTF-8
/// character boundaries without panicking.
#[must_use]
pub fn utf8_range_to_utf16_span(text: &str, byte_start: usize, byte_end: usize) -> Utf16Span {
    let start_b = floor_char_boundary(text, byte_start.min(text.len()));
    let end_b = floor_char_boundary(text, byte_end.min(text.len()));
    let (lo, hi) = if start_b <= end_b {
        (start_b, end_b)
    } else {
        (end_b, end_b)
    };
    let start_u16 = text.get(..lo).map_or(0, |s| s.encode_utf16().count());
    let len_u16 = text.get(lo..hi).map_or(0, |s| s.encode_utf16().count());
    Utf16Span {
        start: u32::try_from(start_u16).unwrap_or(u32::MAX),
        len: u32::try_from(len_u16).unwrap_or(u32::MAX),
    }
}

pub(crate) fn floor_char_boundary(text: &str, index: usize) -> usize {
    let mut i = index.min(text.len());
    while i > 0 && !text.is_char_boundary(i) {
        i -= 1;
    }
    i
}

/// Truncates `text` to at most `max_chars` user-perceived grapheme clusters,
/// appending `'…'` when truncated.
///
/// Pure-Rust cluster boundary handling keeps combining marks (e.g., NFD Vietnamese
/// diacritics), variation selectors, skin-tone modifiers, and ZWJ emoji sequences
/// attached to their base character.
#[must_use]
pub fn truncate_grapheme_ellipsis(text: &str, max_chars: usize) -> String {
    if max_chars == 0 {
        return String::new();
    }
    let clusters = grapheme_cluster_ends(text);
    if clusters.len() <= max_chars {
        return text.to_owned();
    }
    if max_chars == 1 {
        return "…".to_owned();
    }
    let keep = max_chars - 1;
    let cut_byte = clusters.get(keep - 1).copied().unwrap_or(0);
    let mut out = String::with_capacity(cut_byte + '…'.len_utf8());
    if let Some(prefix) = text.get(..cut_byte) {
        out.push_str(prefix);
    }
    out.push('…');
    out
}

fn is_cluster_extender(ch: char) -> bool {
    is_combining_mark(ch)
        || matches!(
            ch,
            '\u{200D}' // ZWJ
                | '\u{FE0E}' | '\u{FE0F}' // Variation selectors
                | '\u{1F3FB}'
                ..='\u{1F3FF}' // Emoji skin-tone modifiers
                | '\u{20E3}' // Combining enclosing keycap
        )
}

fn grapheme_cluster_ends(text: &str) -> Vec<usize> {
    let mut ends = Vec::new();
    let mut prev_was_zwj = false;
    for (byte_idx, ch) in text.char_indices() {
        let char_end = byte_idx + ch.len_utf8();
        let attach_to_prev = !ends.is_empty() && (prev_was_zwj || is_cluster_extender(ch));
        if attach_to_prev {
            if let Some(last) = ends.last_mut() {
                *last = char_end;
            }
        } else {
            ends.push(char_end);
        }
        prev_was_zwj = ch == '\u{200D}';
    }
    ends
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;

    #[test]
    fn fold_vietnamese_nfc_all_vowels_and_d_stroke() {
        assert_eq!(
            fold_vietnamese_ascii("Em ơi đừng khóc — ệ, ữ, ồ, ắ! Đêm nay SƠN TÙNG M-TP"),
            "em oi dung khoc — e, u, o, a! dem nay son tung m-tp"
        );
        assert_eq!(
            fold_vietnamese_ascii("àáảãạăằắẳẵặâầấẩẫậ"),
            "aaaaaaaaaaaaaaaaa"
        );
        assert_eq!(fold_vietnamese_ascii("èéẻẽẹêềếểễệ"), "eeeeeeeeeee");
        assert_eq!(fold_vietnamese_ascii("ìíỉĩị"), "iiiii");
        assert_eq!(
            fold_vietnamese_ascii("òóỏõọôồốổỗộơờớởỡợ"),
            "ooooooooooooooooo"
        );
        assert_eq!(fold_vietnamese_ascii("ùúủũụưừứửữự"), "uuuuuuuuuuu");
        assert_eq!(fold_vietnamese_ascii("ỳýỷỹỵđĐ"), "yyyyydd");
    }

    #[test]
    fn fold_vietnamese_nfd_combining_marks() {
        // "Việt" decomposed into base letters + combining circumflex/dot below.
        let nfd = "Vie\u{0302}\u{0323}t Nam Đe\u{0323}p";
        assert_eq!(fold_vietnamese_ascii(nfd), "viet nam dep");
    }

    #[test]
    fn fold_vietnamese_turkish_dotted_i_drops_combining_dot() {
        assert_eq!(fold_vietnamese_ascii("İSTANBUL"), "istanbul");
    }

    #[test]
    fn strip_invisible_format_chars_removes_zwsp_bom_and_isolates() {
        let dirty =
            "Microsoft\u{200B} Edge\u{200C}\u{200D}\u{FEFF}\u{2066}tab\u{2069}\u{200E}\u{200F}";
        assert_eq!(strip_invisible_format_chars(dirty), "Microsoft Edgetab");
        assert_eq!(strip_invisible_format_chars("plain text"), "plain text");
    }

    #[test]
    fn browser_stems_include_all_12_expected_browsers() {
        assert_eq!(BROWSER_STEMS.len(), 12);
        for expected in [
            "chrome",
            "msedge",
            "microsoftedge",
            "brave",
            "opera",
            "firefox",
            "vivaldi",
            "zen",
            "arc",
            "librewolf",
            "waterfox",
            "floorp",
        ] {
            assert!(BROWSER_STEMS.contains(&expected), "missing {expected}");
            assert!(is_browser_app_id(expected), "not recognized: {expected}");
        }
    }

    #[test]
    fn is_browser_app_id_handles_paths_invisible_chars_and_firefox_hash() {
        assert!(is_browser_app_id(
            r"C:\Program Files\Google\Chrome\Application\chrome.exe"
        ));
        assert!(is_browser_app_id("Microsoft\u{200B} Edge"));
        assert!(is_browser_app_id("Microsoft\u{200B}Edge"));
        assert!(is_browser_app_id(
            "Microsoft.MicrosoftEdge_8wekyb3d8bbwe!MicrosoftEdge"
        ));
        assert!(is_browser_app_id("OperaSoftware.OperaGXStable"));
        assert!(is_browser_app_id("308046B0AF4A39CB"));
        assert!(is_browser_app_id("Firefox-308046B0AF4A39CB"));
        assert!(is_browser_app_id("TheBrowserCompany.Arc"));
        assert!(is_browser_app_id("zen.exe"));
    }

    #[test]
    fn is_browser_app_id_excludes_crx_pwas_and_false_positives() {
        assert!(!is_browser_app_id("Chrome._crx_abcdef123456"));
        assert!(!is_browser_app_id("MSEdge._crx_ytmusic"));
        assert!(is_browser_or_pwa_app_id("Chrome._crx_abcdef123456"));
        assert!(is_browser_or_pwa_app_id("MSEdge._crx_ytmusic"));
        assert!(!is_browser_app_id("Spotify.exe"));
        assert!(!is_browser_app_id("vlc.exe"));
        assert!(!is_browser_app_id("research.exe"));
        assert!(!is_browser_app_id("frozen.exe"));
        assert!(!is_browser_app_id("arcade.exe"));
        assert!(!is_browser_app_id(""));
        assert!(!is_browser_or_pwa_app_id(""));
    }

    #[test]
    fn utf8_range_to_utf16_span_vietnamese_and_emoji() {
        // "🎵" is 4 UTF-8 bytes and 2 UTF-16 code units; "ơ" is 2 UTF-8 bytes and 1 UTF-16 unit.
        let s = "🎵 Em ơi đừng khóc";
        let em_start = s.find("Em").unwrap();
        let em_end = em_start + "Em".len();
        assert_eq!(
            utf8_range_to_utf16_span(s, em_start, em_end),
            Utf16Span::new(3, 2)
        );

        let oi_start = s.find("ơi").unwrap();
        let oi_end = oi_start + "ơi".len();
        assert_eq!(
            utf8_range_to_utf16_span(s, oi_start, oi_end),
            Utf16Span::new(6, 2)
        );

        let dung_start = s.find("đừng").unwrap();
        let dung_end = dung_start + "đừng".len();
        let span = utf8_range_to_utf16_span(s, dung_start, dung_end);
        assert_eq!(span, Utf16Span::new(9, 4));
        assert_eq!(span.end(), 13);
        assert!(!span.is_empty());
    }

    #[test]
    fn utf8_range_to_utf16_span_handles_non_boundaries_and_bounds() {
        let s = "🎵ệ";
        // Mid-emoji byte index floors safely to 0.
        assert_eq!(utf8_range_to_utf16_span(s, 2, 100), Utf16Span::new(0, 3));
        // Reversed range collapses to zero-length span.
        assert!(utf8_range_to_utf16_span(s, 5, 2).is_empty());
    }

    #[test]
    fn truncate_grapheme_ellipsis_preserves_nfd_and_zwj_emoji() {
        let nfd = "Vie\u{0302}\u{0323}t Nam";
        assert_eq!(truncate_grapheme_ellipsis(nfd, 8), nfd);
        assert_eq!(truncate_grapheme_ellipsis(nfd, 4), "Vie\u{0302}\u{0323}…");
        assert_eq!(truncate_grapheme_ellipsis(nfd, 1), "…");
        assert_eq!(truncate_grapheme_ellipsis(nfd, 0), "");

        let family = "👨‍👩‍👧‍👦 ok!";
        assert_eq!(truncate_grapheme_ellipsis(family, 3), "👨‍👩‍👧‍👦 …");
        assert_eq!(truncate_grapheme_ellipsis("short", 10), "short");
    }
}
