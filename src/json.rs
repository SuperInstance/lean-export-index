//! Minimal zero-dependency JSON parser tailored to lean4export records.
//!
//! It parses one complete line at a time into a small borrowed DOM. Strings
//! without escapes borrow from the input; escapes are unescaped into a
//! `String` (including UTF-16 surrogate pairs). Only integers are accepted as
//! numbers (the export schema has no floats).

use std::borrow::Cow;

#[derive(Debug, Clone, PartialEq)]
pub enum Json<'a> {
    Null,
    Bool(bool),
    Int(i64),
    Str(Cow<'a, str>),
    Arr(Vec<Json<'a>>),
    Obj(Vec<(&'a str, Json<'a>)>),
}

impl<'a> Json<'a> {
    pub fn get(&self, key: &str) -> Option<&Json<'a>> {
        match self {
            Json::Obj(fields) => fields.iter().find(|(k, _)| *k == key).map(|(_, v)| v),
            _ => None,
        }
    }

    pub fn as_u64(&self) -> Option<u64> {
        match self {
            Json::Int(i) if *i >= 0 => Some(*i as u64),
            _ => None,
        }
    }

    pub fn as_i64(&self) -> Option<i64> {
        match self {
            Json::Int(i) => Some(*i),
            _ => None,
        }
    }

    pub fn as_str(&self) -> Option<&str> {
        match self {
            Json::Str(s) => Some(s.as_ref()),
            _ => None,
        }
    }

    pub fn as_bool(&self) -> Option<bool> {
        match self {
            Json::Bool(b) => Some(*b),
            _ => None,
        }
    }

    pub fn as_array(&self) -> Option<&[Json<'a>]> {
        match self {
            Json::Arr(a) => Some(a),
            _ => None,
        }
    }

    pub fn as_object(&self) -> Option<&[(&'a str, Json<'a>)]> {
        match self {
            Json::Obj(o) => Some(o),
            _ => None,
        }
    }
}

struct Parser<'a> {
    input: &'a [u8],
    pos: usize,
}

pub fn parse(input: &[u8]) -> Result<Json<'_>, String> {
    let mut p = Parser { input, pos: 0 };
    p.skip_ws();
    let v = p.parse_value(0)?;
    p.skip_ws();
    if p.pos != p.input.len() {
        return Err(format!("trailing bytes at offset {}", p.pos));
    }
    Ok(v)
}

const MAX_DEPTH: usize = 64;

impl<'a> Parser<'a> {
    fn skip_ws(&mut self) {
        while self.pos < self.input.len() {
            match self.input[self.pos] {
                b' ' | b'\t' | b'\n' | b'\r' => self.pos += 1,
                _ => break,
            }
        }
    }

    fn peek(&self) -> Option<u8> {
        self.input.get(self.pos).copied()
    }

    fn parse_value(&mut self, depth: usize) -> Result<Json<'a>, String> {
        if depth > MAX_DEPTH {
            return Err("nesting too deep".to_string());
        }
        self.skip_ws();
        let b = self
            .peek()
            .ok_or_else(|| "unexpected end of input".to_string())?;
        match b {
            b'{' => self.parse_object(depth),
            b'[' => self.parse_array(depth),
            b'"' => {
                let s = self.parse_string()?;
                Ok(Json::Str(s))
            }
            b't' => {
                self.expect_lit(b"true")?;
                Ok(Json::Bool(true))
            }
            b'f' => {
                self.expect_lit(b"false")?;
                Ok(Json::Bool(false))
            }
            b'n' => {
                self.expect_lit(b"null")?;
                Ok(Json::Null)
            }
            b'-' | b'0'..=b'9' => self.parse_number(),
            other => Err(format!(
                "unexpected byte 0x{other:02x} at offset {}",
                self.pos
            )),
        }
    }

    fn expect_lit(&mut self, lit: &[u8]) -> Result<(), String> {
        if self.input.len() - self.pos >= lit.len()
            && &self.input[self.pos..self.pos + lit.len()] == lit
        {
            self.pos += lit.len();
            Ok(())
        } else {
            Err(format!("invalid literal at offset {}", self.pos))
        }
    }

    fn parse_number(&mut self) -> Result<Json<'a>, String> {
        let start = self.pos;
        let mut neg = false;
        if self.peek() == Some(b'-') {
            neg = true;
            self.pos += 1;
        }
        let digits_start = self.pos;
        while let Some(b'0'..=b'9') = self.peek() {
            self.pos += 1;
        }
        if self.pos == digits_start {
            return Err(format!("invalid number at offset {start}"));
        }
        if matches!(self.peek(), Some(b'.') | Some(b'e') | Some(b'E')) {
            return Err(format!(
                "non-integer number at offset {start} is not supported"
            ));
        }
        let text = std::str::from_utf8(&self.input[digits_start..self.pos])
            .map_err(|_| "invalid utf8 in number".to_string())?;
        let mag: i64 = text
            .parse()
            .map_err(|_| format!("integer overflow at offset {start}"))?;
        let val = if neg {
            mag.checked_neg()
                .ok_or_else(|| format!("integer overflow at offset {start}"))?
        } else {
            mag
        };
        Ok(Json::Int(val))
    }

    fn parse_string(&mut self) -> Result<Cow<'a, str>, String> {
        // Caller ensures current byte is '"'.
        let start_quote = self.pos;
        self.pos += 1;
        let content_start = self.pos;
        // Fast path: no escape and no control characters.
        let mut scan = self.pos;
        while scan < self.input.len() {
            let b = self.input[scan];
            if b == b'"' {
                let raw = &self.input[content_start..scan];
                let s = std::str::from_utf8(raw)
                    .map_err(|_| format!("invalid utf8 in string at offset {start_quote}"))?;
                self.pos = scan + 1;
                return Ok(Cow::Borrowed(s));
            }
            if b == b'\\' {
                break;
            }
            if b < 0x20 {
                return Err(format!("control character in string at offset {scan}"));
            }
            scan += 1;
        }
        // Slow path: build an owned string, copying unescaped runs.
        let mut out = String::new();
        let mut run_start = content_start;
        let mut i = scan;
        loop {
            if i >= self.input.len() {
                return Err(format!("unterminated string at offset {start_quote}"));
            }
            let b = self.input[i];
            match b {
                b'"' => {
                    let run = &self.input[run_start..i];
                    let s = std::str::from_utf8(run)
                        .map_err(|_| format!("invalid utf8 in string at offset {start_quote}"))?;
                    out.push_str(s);
                    self.pos = i + 1;
                    return Ok(Cow::Owned(out));
                }
                b'\\' => {
                    let run = &self.input[run_start..i];
                    let s = std::str::from_utf8(run)
                        .map_err(|_| format!("invalid utf8 in string at offset {start_quote}"))?;
                    out.push_str(s);
                    i += 1;
                    if i >= self.input.len() {
                        return Err(format!("unterminated escape at offset {i}"));
                    }
                    let esc = self.input[i];
                    i += 1;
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
                            let cp = Self::parse_hex4(self.input, &mut i)?;
                            if (0xD800..=0xDBFF).contains(&cp) {
                                // Expect a low surrogate.
                                if i + 1 < self.input.len()
                                    && self.input[i] == b'\\'
                                    && self.input[i + 1] == b'u'
                                {
                                    i += 2;
                                    let low = Self::parse_hex4(self.input, &mut i)?;
                                    if (0xDC00..=0xDFFF).contains(&low) {
                                        let combined = 0x10000
                                            + (((cp - 0xD800) as u32) << 10)
                                            + ((low - 0xDC00) as u32);
                                        if let Some(ch) = char::from_u32(combined) {
                                            out.push(ch);
                                        } else {
                                            out.push('\u{FFFD}');
                                        }
                                    } else {
                                        out.push('\u{FFFD}');
                                    }
                                } else {
                                    out.push('\u{FFFD}');
                                }
                            } else if (0xDC00..=0xDFFF).contains(&cp) {
                                out.push('\u{FFFD}');
                            } else if let Some(ch) = char::from_u32(cp as u32) {
                                out.push(ch);
                            } else {
                                out.push('\u{FFFD}');
                            }
                        }
                        other => {
                            return Err(format!("invalid escape \\{other} at offset {i}"));
                        }
                    }
                    run_start = i;
                }
                b if b < 0x20 => {
                    return Err(format!("control character in string at offset {i}"));
                }
                _ => {
                    i += 1;
                }
            }
        }
    }

    fn parse_hex4(input: &[u8], i: &mut usize) -> Result<u16, String> {
        if *i + 4 > input.len() {
            return Err("truncated \\u escape".to_string());
        }
        let mut v: u16 = 0;
        for _ in 0..4 {
            let b = input[*i];
            *i += 1;
            let d = match b {
                b'0'..=b'9' => b - b'0',
                b'a'..=b'f' => b - b'a' + 10,
                b'A'..=b'F' => b - b'A' + 10,
                _ => return Err("invalid hex digit in \\u escape".to_string()),
            };
            v = (v << 4) | d as u16;
        }
        Ok(v)
    }

    fn parse_array(&mut self, depth: usize) -> Result<Json<'a>, String> {
        self.pos += 1; // '['
        let mut items = Vec::new();
        self.skip_ws();
        if self.peek() == Some(b']') {
            self.pos += 1;
            return Ok(Json::Arr(items));
        }
        loop {
            let v = self.parse_value(depth + 1)?;
            items.push(v);
            self.skip_ws();
            match self.peek() {
                Some(b',') => {
                    self.pos += 1;
                }
                Some(b']') => {
                    self.pos += 1;
                    return Ok(Json::Arr(items));
                }
                _ => return Err(format!("expected ',' or ']' at offset {}", self.pos)),
            }
        }
    }

    fn parse_object(&mut self, depth: usize) -> Result<Json<'a>, String> {
        self.pos += 1; // '{'
        let mut fields = Vec::new();
        self.skip_ws();
        if self.peek() == Some(b'}') {
            self.pos += 1;
            return Ok(Json::Obj(fields));
        }
        loop {
            self.skip_ws();
            if self.peek() != Some(b'"') {
                return Err(format!("expected object key at offset {}", self.pos));
            }
            let key_start = self.pos + 1;
            let key = self.parse_string()?;
            let key: &'a str = match key {
                Cow::Borrowed(s) => s,
                Cow::Owned(_) => {
                    return Err(format!(
                        "escaped object key at offset {key_start} is not supported"
                    ))
                }
            };
            self.skip_ws();
            if self.peek() != Some(b':') {
                return Err(format!("expected ':' at offset {}", self.pos));
            }
            self.pos += 1;
            let val = self.parse_value(depth + 1)?;
            fields.push((key, val));
            self.skip_ws();
            match self.peek() {
                Some(b',') => {
                    self.pos += 1;
                }
                Some(b'}') => {
                    self.pos += 1;
                    return Ok(Json::Obj(fields));
                }
                _ => return Err(format!("expected ',' or '}}' at offset {}", self.pos)),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_typical_records() {
        let v = parse(br#"{"in":4,"str":{"pre":1,"str":"intro"}}"#).unwrap();
        assert_eq!(v.get("in").unwrap().as_u64(), Some(4));
        let inner = v.get("str").unwrap();
        assert_eq!(inner.get("pre").unwrap().as_u64(), Some(1));
        assert_eq!(inner.get("str").unwrap().as_str(), Some("intro"));

        let v = parse(br#"{"forallE":{"binderInfo":"default","body":0,"name":3,"type":0},"ie":1}"#)
            .unwrap();
        assert_eq!(v.get("ie").unwrap().as_u64(), Some(1));
        let f = v.get("forallE").unwrap();
        assert_eq!(f.get("binderInfo").unwrap().as_str(), Some("default"));

        let v = parse(br#"{"axiom":{"isUnsafe":false,"levelParams":[],"name":2648,"type":1300}}"#)
            .unwrap();
        let a = v.get("axiom").unwrap();
        assert_eq!(a.get("isUnsafe").unwrap().as_bool(), Some(false));
        assert_eq!(a.get("levelParams").unwrap().as_array().unwrap().len(), 0);
    }

    #[test]
    fn unescapes_strings() {
        let v = parse(br#"{"s":"a\"b\\c\n\u0041\ud83d\ude00"}"#).unwrap();
        assert_eq!(v.get("s").unwrap().as_str(), Some("a\"b\\c\nA\u{1f600}"));
    }

    #[test]
    fn rejects_malformed() {
        assert!(parse(b"{").is_err());
        assert!(parse(b"{\"a\":1}x").is_err());
        assert!(parse(b"{\"a\":1.5}").is_err());
        assert!(parse(b"{\"a\":01}").is_ok()); // leading zero accepted as integer text
    }
}
