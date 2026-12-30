//! Pure-`std` RFC 8259 JSON parser, compact serializer, and UTF-8 safe truncators.
//!
//! Designed specifically for `notchi-hook` to keep runtime dependencies at zero and
//! panic paths completely absent.

use std::fmt;

/// Maximum nesting depth permitted while parsing untrusted JSON input.
pub const MAX_JSON_DEPTH: usize = 64;

/// Parsed JSON numeric value preserving exact integers for timestamps, ports, and counters.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum JsonNumber {
    /// Non-negative integer representable as `u64`.
    U64(u64),
    /// Negative integer representable as `i64`.
    I64(i64),
    /// Floating-point or out-of-range numeric literal retained verbatim.
    Raw(String),
}

impl JsonNumber {
    /// Returns the number as a `u64` if it is a non-negative integer within range.
    pub fn as_u64(&self) -> Option<u64> {
        match self {
            Self::U64(v) => Some(*v),
            Self::I64(v) => u64::try_from(*v).ok(),
            Self::Raw(_) => None,
        }
    }

    /// Writes the canonical JSON representation of this number into `out`.
    pub fn write_to(&self, out: &mut String) {
        use std::fmt::Write as _;
        match self {
            Self::U64(v) => {
                let _ = write!(out, "{v}");
            }
            Self::I64(v) => {
                let _ = write!(out, "{v}");
            }
            Self::Raw(raw) => out.push_str(raw),
        }
    }
}

/// Minimal owned JSON value tree (insertion-ordered objects, zero hash map overhead).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Value {
    Null,
    Bool(bool),
    Number(JsonNumber),
    String(String),
    Array(Vec<Value>),
    Object(Vec<(String, Value)>),
}

impl Value {
    /// Looks up a key in a JSON object (last matching key wins, matching `serde_json`).
    pub fn get(&self, key: &str) -> Option<&Value> {
        match self {
            Self::Object(entries) => entries.iter().rev().find(|(k, _)| k == key).map(|(_, v)| v),
            _ => None,
        }
    }

    /// Returns the string contents if this value is a JSON string.
    pub fn as_str(&self) -> Option<&str> {
        match self {
            Self::String(s) => Some(s.as_str()),
            _ => None,
        }
    }

    /// Returns the boolean value if this value is a JSON boolean.
    pub fn as_bool(&self) -> Option<bool> {
        match self {
            Self::Bool(b) => Some(*b),
            _ => None,
        }
    }

    /// Returns the unsigned 64-bit integer value if this value is a non-negative integer.
    pub fn as_u64(&self) -> Option<u64> {
        match self {
            Self::Number(n) => n.as_u64(),
            _ => None,
        }
    }

    /// Returns slice of elements if this value is a JSON array.
    pub fn as_array(&self) -> Option<&[Value]> {
        match self {
            Self::Array(items) => Some(items.as_slice()),
            _ => None,
        }
    }

    /// Serializes this value into compact JSON.
    pub fn to_compact_json(&self) -> String {
        let mut out = String::new();
        self.write_compact(&mut out);
        out
    }

    /// Appends the compact JSON encoding of this value to `out`.
    pub fn write_compact(&self, out: &mut String) {
        match self {
            Self::Null => out.push_str("null"),
            Self::Bool(true) => out.push_str("true"),
            Self::Bool(false) => out.push_str("false"),
            Self::Number(n) => n.write_to(out),
            Self::String(s) => write_json_string(out, s),
            Self::Array(items) => {
                out.push('[');
                for (idx, item) in items.iter().enumerate() {
                    if idx > 0 {
                        out.push(',');
                    }
                    item.write_compact(out);
                }
                out.push(']');
            }
            Self::Object(entries) => {
                out.push('{');
                for (idx, (k, v)) in entries.iter().enumerate() {
                    if idx > 0 {
                        out.push(',');
                    }
                    write_json_string(out, k);
                    out.push(':');
                    v.write_compact(out);
                }
                out.push('}');
            }
        }
    }
}

/// Errors returned by [`parse`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum JsonError {
    /// Input bytes were not valid UTF-8.
    InvalidUtf8,
    /// Unexpected end of input while parsing a value.
    UnexpectedEof,
    /// Invalid syntax token at byte offset.
    InvalidSyntax(usize),
    /// Malformed escape sequence inside a string at byte offset.
    InvalidEscape(usize),
    /// Nesting depth exceeded [`MAX_JSON_DEPTH`].
    DepthLimit,
    /// Non-whitespace bytes remained after the root JSON value.
    TrailingData(usize),
}

impl fmt::Display for JsonError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidUtf8 => f.write_str("invalid UTF-8"),
            Self::UnexpectedEof => f.write_str("unexpected end of JSON input"),
            Self::InvalidSyntax(pos) => write!(f, "invalid JSON syntax at byte {pos}"),
            Self::InvalidEscape(pos) => write!(f, "invalid JSON escape at byte {pos}"),
            Self::DepthLimit => write!(f, "JSON nesting exceeded {MAX_JSON_DEPTH}"),
            Self::TrailingData(pos) => write!(f, "trailing data after JSON value at byte {pos}"),
        }
    }
}

/// Parses UTF-8 bytes into a JSON [`Value`], stripping an optional leading UTF-8 BOM.
pub fn parse_bytes(bytes: &[u8]) -> Result<Value, JsonError> {
    let text = std::str::from_utf8(bytes).map_err(|_| JsonError::InvalidUtf8)?;
    parse(text)
}

/// Parses a JSON string slice into a [`Value`], stripping an optional leading UTF-8 BOM.
pub fn parse(input: &str) -> Result<Value, JsonError> {
    let trimmed = input.strip_prefix('\u{feff}').unwrap_or(input);
    let mut parser = Parser {
        src: trimmed,
        bytes: trimmed.as_bytes(),
        pos: 0,
    };
    parser.skip_ws();
    let value = parser.parse_value(0)?;
    parser.skip_ws();
    if parser.pos < parser.bytes.len() {
        return Err(JsonError::TrailingData(parser.pos));
    }
    Ok(value)
}

struct Parser<'a> {
    src: &'a str,
    bytes: &'a [u8],
    pos: usize,
}

impl<'a> Parser<'a> {
    fn peek(&self) -> Option<u8> {
        self.bytes.get(self.pos).copied()
    }

    fn bump(&mut self) -> Option<u8> {
        let b = self.peek()?;
        self.pos = self.pos.saturating_add(1);
        Some(b)
    }

    fn skip_ws(&mut self) {
        while let Some(b) = self.peek() {
            if matches!(b, b' ' | b'\t' | b'\r' | b'\n') {
                self.pos = self.pos.saturating_add(1);
            } else {
                break;
            }
        }
    }

    fn parse_value(&mut self, depth: usize) -> Result<Value, JsonError> {
        if depth > MAX_JSON_DEPTH {
            return Err(JsonError::DepthLimit);
        }
        self.skip_ws();
        let Some(b) = self.peek() else {
            return Err(JsonError::UnexpectedEof);
        };
        match b {
            b'"' => self.parse_string().map(Value::String),
            b'{' => self.parse_object(depth + 1),
            b'[' => self.parse_array(depth + 1),
            b't' => self.expect_literal(b"true", Value::Bool(true)),
            b'f' => self.expect_literal(b"false", Value::Bool(false)),
            b'n' => self.expect_literal(b"null", Value::Null),
            b'-' | b'0'..=b'9' => self.parse_number().map(Value::Number),
            _ => Err(JsonError::InvalidSyntax(self.pos)),
        }
    }

    fn expect_literal(&mut self, lit: &[u8], value: Value) -> Result<Value, JsonError> {
        let start = self.pos;
        let end = start.saturating_add(lit.len());
        let slice = self.bytes.get(start..end).ok_or(JsonError::UnexpectedEof)?;
        if slice == lit {
            self.pos = end;
            Ok(value)
        } else {
            Err(JsonError::InvalidSyntax(start))
        }
    }

    fn parse_array(&mut self, depth: usize) -> Result<Value, JsonError> {
        if depth > MAX_JSON_DEPTH {
            return Err(JsonError::DepthLimit);
        }
        self.pos = self.pos.saturating_add(1); // consume '['
        self.skip_ws();
        let mut items = Vec::new();
        if self.peek() == Some(b']') {
            self.pos = self.pos.saturating_add(1);
            return Ok(Value::Array(items));
        }
        loop {
            let item = self.parse_value(depth)?;
            items.push(item);
            self.skip_ws();
            match self.bump() {
                Some(b',') => continue,
                Some(b']') => return Ok(Value::Array(items)),
                Some(_) => return Err(JsonError::InvalidSyntax(self.pos.saturating_sub(1))),
                None => return Err(JsonError::UnexpectedEof),
            }
        }
    }

    fn parse_object(&mut self, depth: usize) -> Result<Value, JsonError> {
        if depth > MAX_JSON_DEPTH {
            return Err(JsonError::DepthLimit);
        }
        self.pos = self.pos.saturating_add(1); // consume '{'
        self.skip_ws();
        let mut entries = Vec::new();
        if self.peek() == Some(b'}') {
            self.pos = self.pos.saturating_add(1);
            return Ok(Value::Object(entries));
        }
        loop {
            self.skip_ws();
            if self.peek() != Some(b'"') {
                return match self.peek() {
                    Some(_) => Err(JsonError::InvalidSyntax(self.pos)),
                    None => Err(JsonError::UnexpectedEof),
                };
            }
            let key = self.parse_string()?;
            self.skip_ws();
            match self.bump() {
                Some(b':') => {}
                Some(_) => return Err(JsonError::InvalidSyntax(self.pos.saturating_sub(1))),
                None => return Err(JsonError::UnexpectedEof),
            }
            let val = self.parse_value(depth)?;
            entries.push((key, val));
            self.skip_ws();
            match self.bump() {
                Some(b',') => continue,
                Some(b'}') => return Ok(Value::Object(entries)),
                Some(_) => return Err(JsonError::InvalidSyntax(self.pos.saturating_sub(1))),
                None => return Err(JsonError::UnexpectedEof),
            }
        }
    }

    fn parse_string(&mut self) -> Result<String, JsonError> {
        self.pos = self.pos.saturating_add(1); // consume opening '"'
        let mut out = String::new();
        let mut chunk_start = self.pos;

        while let Some(b) = self.peek() {
            if b == b'"' {
                if let Some(chunk) = self.src.get(chunk_start..self.pos) {
                    out.push_str(chunk);
                }
                self.pos = self.pos.saturating_add(1);
                return Ok(out);
            }
            if b == b'\\' {
                if let Some(chunk) = self.src.get(chunk_start..self.pos) {
                    out.push_str(chunk);
                }
                let esc_pos = self.pos;
                self.pos = self.pos.saturating_add(1);
                let Some(esc) = self.bump() else {
                    return Err(JsonError::UnexpectedEof);
                };
                match esc {
                    b'"' => out.push('"'),
                    b'\\' => out.push('\\'),
                    b'/' => out.push('/'),
                    b'b' => out.push('\u{0008}'),
                    b'f' => out.push('\u{000c}'),
                    b'n' => out.push('\n'),
                    b'r' => out.push('\r'),
                    b't' => out.push('\t'),
                    b'u' => {
                        let code = self.parse_hex4(esc_pos)?;
                        if (0xD800..=0xDBFF).contains(&code) {
                            // High surrogate: consume paired low surrogate if present.
                            let saved = self.pos;
                            if self.bytes.get(self.pos..self.pos.saturating_add(2)) == Some(b"\\u")
                            {
                                self.pos = self.pos.saturating_add(2);
                                let low = self.parse_hex4(saved)?;
                                if (0xDC00..=0xDFFF).contains(&low) {
                                    let combined = 0x10000_u32
                                        + ((u32::from(code) - 0xD800) << 10)
                                        + (u32::from(low) - 0xDC00);
                                    out.push(char::from_u32(combined).unwrap_or('\u{FFFD}'));
                                } else {
                                    // Unpaired high surrogate followed by non-low `\uXXXX`.
                                    self.pos = saved;
                                    out.push('\u{FFFD}');
                                }
                            } else {
                                out.push('\u{FFFD}');
                            }
                        } else if (0xDC00..=0xDFFF).contains(&code) {
                            // Unpaired low surrogate.
                            out.push('\u{FFFD}');
                        } else {
                            out.push(char::from_u32(u32::from(code)).unwrap_or('\u{FFFD}'));
                        }
                    }
                    _ => return Err(JsonError::InvalidEscape(esc_pos)),
                }
                chunk_start = self.pos;
            } else if b < 0x20 {
                // RFC 8259 forbids unescaped control characters inside strings.
                return Err(JsonError::InvalidSyntax(self.pos));
            } else {
                self.pos = self.pos.saturating_add(1);
            }
        }
        Err(JsonError::UnexpectedEof)
    }

    fn parse_hex4(&mut self, err_pos: usize) -> Result<u16, JsonError> {
        let start = self.pos;
        let end = start.saturating_add(4);
        let slice = self.bytes.get(start..end).ok_or(JsonError::UnexpectedEof)?;
        let mut acc = 0_u16;
        for &b in slice {
            let digit = match b {
                b'0'..=b'9' => u16::from(b - b'0'),
                b'a'..=b'f' => u16::from(b - b'a' + 10),
                b'A'..=b'F' => u16::from(b - b'A' + 10),
                _ => return Err(JsonError::InvalidEscape(err_pos)),
            };
            acc = (acc << 4) | digit;
        }
        self.pos = end;
        Ok(acc)
    }

    fn parse_number(&mut self) -> Result<JsonNumber, JsonError> {
        let start = self.pos;
        let mut is_negative = false;
        let mut is_float = false;

        if self.peek() == Some(b'-') {
            is_negative = true;
            self.pos = self.pos.saturating_add(1);
        }

        match self.peek() {
            Some(b'0') => {
                self.pos = self.pos.saturating_add(1);
                if matches!(self.peek(), Some(b'0'..=b'9')) {
                    return Err(JsonError::InvalidSyntax(self.pos));
                }
            }
            Some(b'1'..=b'9') => {
                self.pos = self.pos.saturating_add(1);
                while matches!(self.peek(), Some(b'0'..=b'9')) {
                    self.pos = self.pos.saturating_add(1);
                }
            }
            Some(_) => return Err(JsonError::InvalidSyntax(self.pos)),
            None => return Err(JsonError::UnexpectedEof),
        }

        if self.peek() == Some(b'.') {
            is_float = true;
            self.pos = self.pos.saturating_add(1);
            if !matches!(self.peek(), Some(b'0'..=b'9')) {
                return Err(JsonError::InvalidSyntax(self.pos));
            }
            while matches!(self.peek(), Some(b'0'..=b'9')) {
                self.pos = self.pos.saturating_add(1);
            }
        }

        if matches!(self.peek(), Some(b'e' | b'E')) {
            is_float = true;
            self.pos = self.pos.saturating_add(1);
            if matches!(self.peek(), Some(b'+' | b'-')) {
                self.pos = self.pos.saturating_add(1);
            }
            if !matches!(self.peek(), Some(b'0'..=b'9')) {
                return Err(JsonError::InvalidSyntax(self.pos));
            }
            while matches!(self.peek(), Some(b'0'..=b'9')) {
                self.pos = self.pos.saturating_add(1);
            }
        }

        let raw = self
            .src
            .get(start..self.pos)
            .ok_or(JsonError::InvalidSyntax(start))?;
        if !is_float {
            if is_negative {
                if let Ok(v) = raw.parse::<i64>() {
                    return Ok(JsonNumber::I64(v));
                }
            } else if let Ok(v) = raw.parse::<u64>() {
                return Ok(JsonNumber::U64(v));
            }
        }
        Ok(JsonNumber::Raw(raw.to_owned()))
    }
}

/// Appends `text` as a quoted RFC 8259 JSON string to `out`, preserving valid UTF-8.
pub fn write_json_string(out: &mut String, text: &str) {
    out.push('"');
    for ch in text.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\u{0008}' => out.push_str("\\b"),
            '\u{000c}' => out.push_str("\\f"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => {
                use std::fmt::Write as _;
                let _ = write!(out, "\\u{:04x}", c as u32);
            }
            c => out.push(c),
        }
    }
    out.push('"');
}

/// Minimal compact JSON object builder that avoids constructing an intermediate `Value` tree.
pub struct JsonObjectBuilder {
    buf: String,
    has_field: bool,
}

impl JsonObjectBuilder {
    /// Creates an empty object builder with pre-allocated capacity.
    pub fn with_capacity(cap: usize) -> Self {
        let mut buf = String::with_capacity(cap.max(2));
        buf.push('{');
        Self {
            buf,
            has_field: false,
        }
    }

    fn key(&mut self, name: &str) {
        if self.has_field {
            self.buf.push(',');
        }
        self.has_field = true;
        write_json_string(&mut self.buf, name);
        self.buf.push(':');
    }

    /// Appends a string field.
    pub fn str_field(&mut self, name: &str, value: &str) {
        self.key(name);
        write_json_string(&mut self.buf, value);
    }

    /// Appends an optional string field (`null` when `None`).
    pub fn opt_str_field(&mut self, name: &str, value: Option<&str>) {
        self.key(name);
        match value {
            Some(s) => write_json_string(&mut self.buf, s),
            None => self.buf.push_str("null"),
        }
    }

    /// Appends an unsigned 64-bit integer field.
    pub fn u64_field(&mut self, name: &str, value: u64) {
        use std::fmt::Write as _;
        self.key(name);
        let _ = write!(self.buf, "{value}");
    }

    /// Appends an optional unsigned 64-bit integer field (`null` when `None`).
    pub fn opt_u64_field(&mut self, name: &str, value: Option<u64>) {
        self.key(name);
        match value {
            Some(v) => {
                use std::fmt::Write as _;
                let _ = write!(self.buf, "{v}");
            }
            None => self.buf.push_str("null"),
        }
    }

    /// Appends an optional unsigned 32-bit integer field (`null` when `None`).
    pub fn opt_u32_field(&mut self, name: &str, value: Option<u32>) {
        self.opt_u64_field(name, value.map(u64::from));
    }

    /// Appends a pre-encoded raw JSON value (caller must supply valid JSON).
    pub fn raw_field(&mut self, name: &str, raw_json: &str) {
        self.key(name);
        self.buf.push_str(raw_json);
    }

    /// Closes the object and returns the serialized JSON string.
    pub fn finish(mut self) -> String {
        self.buf.push('}');
        self.buf
    }
}

/// Truncates `s` to at most `head_chars` leading and `tail_chars` trailing Unicode
/// scalar values joined by `"\n…\n"`, matching `notchi_protocol::truncate_prompt_head_tail`.
pub fn truncate_prompt_head_tail(s: &str, head_chars: usize, tail_chars: usize) -> String {
    let total_chars = s.chars().count();
    if total_chars <= head_chars.saturating_add(tail_chars) {
        return s.to_owned();
    }

    let head_end = if head_chars == 0 {
        0
    } else {
        s.char_indices()
            .nth(head_chars)
            .map_or(s.len(), |(idx, _)| idx)
    };

    let tail_start = if tail_chars == 0 {
        s.len()
    } else {
        let keep_from_char = total_chars.saturating_sub(tail_chars);
        s.char_indices()
            .nth(keep_from_char)
            .map_or(s.len(), |(idx, _)| idx)
    };

    let separator = "\n…\n";
    let head = s.get(..head_end).unwrap_or("");
    let tail = s.get(tail_start..).unwrap_or("");
    let mut out = String::with_capacity(head.len() + separator.len() + tail.len());
    out.push_str(head);
    out.push_str(separator);
    out.push_str(tail);
    out
}

/// Truncates `text` to at most `max_bytes` UTF-8 bytes without splitting a character.
/// Appends `"…"` when truncation occurs and space permits (matching `notchi-agents`).
pub fn truncate_utf8_bytes(text: &str, max_bytes: usize) -> String {
    if text.len() <= max_bytes {
        return text.to_owned();
    }
    if max_bytes == 0 {
        return String::new();
    }
    let ellipsis = "…";
    if max_bytes <= ellipsis.len() {
        let mut end = max_bytes;
        while end > 0 && !text.is_char_boundary(end) {
            end -= 1;
        }
        return text.get(..end).unwrap_or("").to_owned();
    }
    let mut end = max_bytes - ellipsis.len();
    while end > 0 && !text.is_char_boundary(end) {
        end -= 1;
    }
    let prefix = text.get(..end).unwrap_or("");
    let mut out = String::with_capacity(prefix.len() + ellipsis.len());
    out.push_str(prefix);
    out.push_str(ellipsis);
    out
}

/// Truncates `text` to at most `max_chars` Unicode scalar values, appending `"…"` when truncated.
pub fn truncate_chars(text: &str, max_chars: usize) -> String {
    if max_chars == 0 {
        return String::new();
    }
    if text.chars().count() <= max_chars {
        return text.to_owned();
    }
    let mut out = String::new();
    for ch in text.chars().take(max_chars.saturating_sub(1)) {
        out.push(ch);
    }
    out.push('…');
    out
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;

    #[test]
    fn parses_escapes_surrogates_and_vietnamese_utf8() {
        let raw = r#"{"msg":"Xin chào ệ ữ ồ ắ\n\"ok\"\\\/ \t\b\f \u0041 \uD83D\uDE00"}"#;
        let val = parse(raw).unwrap();
        assert_eq!(
            val.get("msg").and_then(Value::as_str),
            Some("Xin chào ệ ữ ồ ắ\n\"ok\"\\/ \t\u{0008}\u{000c} A \u{1F600}")
        );

        // Lone high and low surrogates degrade cleanly to U+FFFD.
        let lone = parse(r#"{"a":"\uD800x","b":"\uDC00"}"#).unwrap();
        assert_eq!(lone.get("a").and_then(Value::as_str), Some("\u{FFFD}x"));
        assert_eq!(lone.get("b").and_then(Value::as_str), Some("\u{FFFD}"));
    }

    #[test]
    fn parses_nested_tool_call_and_numbers_booleans_arrays() {
        let raw = r#"{
            "conversationId": "c-1",
            "invocationNum": 0,
            "fullyIdle": true,
            "negative": -42,
            "ratio": 1.25e2,
            "workspacePaths": ["/a", "/b"],
            "toolCall": {
                "id": "tc-9",
                "name": "run_command",
                "args": {"CommandLine": "cargo test", "WaitMsBeforeAsync": 5000}
            }
        }"#;
        let val = parse(raw).unwrap();
        assert_eq!(val.get("invocationNum").and_then(Value::as_u64), Some(0));
        assert_eq!(val.get("fullyIdle").and_then(Value::as_bool), Some(true));
        assert_eq!(
            val.get("negative"),
            Some(&Value::Number(JsonNumber::I64(-42)))
        );
        assert_eq!(
            val.get("ratio"),
            Some(&Value::Number(JsonNumber::Raw("1.25e2".to_owned())))
        );
        assert_eq!(
            val.get("workspacePaths")
                .and_then(Value::as_array)
                .map(<[Value]>::len),
            Some(2)
        );
        let tc = val.get("toolCall").unwrap();
        assert_eq!(tc.get("id").and_then(Value::as_str), Some("tc-9"));
        assert_eq!(
            tc.get("args")
                .and_then(|a| a.get("CommandLine"))
                .and_then(Value::as_str),
            Some("cargo test")
        );
    }

    #[test]
    fn rejects_malformed_and_deeply_nested_and_trailing_json() {
        assert!(parse("").is_err());
        assert!(parse("{unquoted: 1}").is_err());
        assert!(parse(r#"{"a": 01}"#).is_err());
        assert!(parse("{\"a\": \"bad\nctrl\"}").is_err());
        assert!(parse(r#"{"a": 1} extra"#).is_err());
        assert!(parse(r#"{"a": "\u123"}"#).is_err());
        assert!(parse(r#"{"a": "\uZZZZ"}"#).is_err());

        let deep = "[".repeat(MAX_JSON_DEPTH + 4) + &"]".repeat(MAX_JSON_DEPTH + 4);
        assert_eq!(parse(&deep), Err(JsonError::DepthLimit));
    }

    #[test]
    fn strips_utf8_bom_and_roundtrips_compact_json() {
        let raw = "\u{feff}{\"k\":\"v\\n1\",\"arr\":[true,false,null,1798649400000]}";
        let val = parse(raw).unwrap();
        assert_eq!(
            val.to_compact_json(),
            r#"{"k":"v\n1","arr":[true,false,null,1798649400000]}"#
        );
    }

    #[test]
    fn truncates_prompt_head_tail_on_vietnamese_and_emoji_boundaries() {
        let short = "Tuyệt vời!";
        assert_eq!(truncate_prompt_head_tail(short, 1500, 500), short);

        let exact = "ế".repeat(2000);
        assert_eq!(truncate_prompt_head_tail(&exact, 1500, 500), exact);

        let head = "ệ".repeat(1500);
        let middle = "🎵".repeat(250);
        let tail_src = "đẹp quá".repeat(100); // 700 chars
        let full = format!("{head}{middle}{tail_src}");
        let truncated = truncate_prompt_head_tail(&full, 1500, 500);

        assert!(truncated.starts_with(&head));
        assert!(truncated.contains("\n…\n"));
        assert_eq!(truncated.chars().count(), 1500 + 3 + 500);
        let expected_tail: String = tail_src.chars().skip(200).collect();
        assert!(truncated.ends_with(&expected_tail));
    }

    #[test]
    fn truncates_utf8_bytes_safely() {
        let text = "ế".repeat(10); // 30 bytes
        let out = truncate_utf8_bytes(&text, 10);
        assert!(out.len() <= 10);
        assert!(out.ends_with('…'));
        assert_eq!(out, "ếế…"); // 6 + 3 = 9 bytes
        assert_eq!(truncate_utf8_bytes("abc", 3), "abc");
        assert_eq!(truncate_utf8_bytes("abcdef", 3), "abc");
        assert_eq!(truncate_utf8_bytes("abcdef", 0), "");
    }
}
