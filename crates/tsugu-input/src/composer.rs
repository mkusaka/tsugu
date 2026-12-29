use crate::Mode;
use std::{
    collections::BTreeMap,
    sync::{Arc, OnceLock},
};

#[derive(Clone)]
pub struct Rules(Arc<BTreeMap<String, String>>, usize);

impl Default for Rules {
    fn default() -> Self {
        static RULES: OnceLock<Rules> = OnceLock::new();
        RULES
            .get_or_init(|| Self::parse(include_str!("romaji.txt")))
            .clone()
    }
}

impl Rules {
    /// Each nonempty line contains an ASCII key sequence and its output.
    pub fn parse(table: &str) -> Self {
        let entries: BTreeMap<String, String> = table
            .lines()
            .filter_map(|line| {
                let (key, value) = line.trim().split_once(' ')?;
                (!key.is_empty() && key.is_ascii() && !value.trim().is_empty())
                    .then(|| (key.to_owned(), value.trim().to_owned()))
            })
            .collect();
        let max = entries.keys().map(String::len).max().unwrap_or_default();
        Self(Arc::new(entries), max)
    }

    pub fn set(&mut self, key: &str, value: &str) {
        if key.is_empty() || !key.is_ascii() {
            return;
        }
        self.1 = self.1.max(key.len());
        let map = Arc::make_mut(&mut self.0);
        if value.is_empty() {
            map.remove(key);
        } else {
            map.insert(key.to_owned(), value.to_owned());
        }
    }

    // Return a raw byte length, the corresponding text and whether it is tentative.
    fn token<'a>(&'a self, raw: &'a str, flush: bool) -> (usize, &'a str, bool) {
        let c = raw.chars().next().unwrap();
        let next = raw.chars().nth(1);
        if c == 'n' {
            if next == Some('\'') {
                return (2, "ん", false);
            }
            if next == Some('n') {
                let third = raw.chars().nth(2);
                let keep = matches!(third, Some('a' | 'i' | 'u' | 'e' | 'o' | 'y'));
                return (if keep { 1 } else { 2 }, "ん", false);
            }
            if !matches!(next, Some('a' | 'i' | 'u' | 'e' | 'o' | 'y')) && (next.is_some() || flush)
            {
                return (1, "ん", false);
            }
        }
        if next == Some(c) && "bcdfghjklmpqrstvwxyz".contains(c) || raw.starts_with("tch") {
            return (1, "っ", false);
        }
        if c.is_ascii() {
            for size in (1..=raw.len().min(self.1)).rev() {
                if let Some(value) = raw.get(..size).and_then(|s| self.0.get(s)) {
                    return (size, value.as_str(), false);
                }
            }
            if !flush
                && (raw == "n"
                    || self
                        .0
                        .range::<str, _>((
                            std::ops::Bound::Included(raw),
                            std::ops::Bound::Unbounded,
                        ))
                        .next()
                        .is_some_and(|(k, _)| k.starts_with(raw)))
            {
                return (raw.len(), raw, true);
            }
        }
        (c.len_utf8(), &raw[..c.len_utf8()], false)
    }
}

pub fn katakana(text: &str) -> String {
    text.chars()
        .map(|c| {
            if ('ぁ'..='ゖ').contains(&c) {
                char::from_u32(c as u32 + 0x60).unwrap()
            } else {
                c
            }
        })
        .collect()
}

pub fn byte_to_utf16(text: &str, offset: usize) -> Option<usize> {
    Some(text.get(..offset)?.encode_utf16().count())
}

pub fn utf16_to_byte(text: &str, offset: usize) -> Option<usize> {
    let mut utf16 = 0;
    for (i, c) in text.char_indices() {
        if utf16 == offset {
            return Some(i);
        }
        utf16 += c.len_utf16();
        if utf16 > offset {
            return None;
        }
    }
    (utf16 == offset).then_some(text.len())
}

/// Preserve case-sensitive identifiers and Rust paths as literal text. Single
/// lowercase words remain available to the romanization rules.
pub(crate) fn identifier_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || matches!(b, b'_' | b':' | b'.' | b'#')
}
pub(crate) fn run(raw: &str) -> (usize, bool) {
    let n = raw.bytes().take_while(|&b| identifier_byte(b)).count();
    let token = &raw[..n];
    let literal = token.contains("::")
        || token.contains('_')
        || token.contains('#')
        || token.bytes().any(|b| b.is_ascii_uppercase())
        || (token.contains('.')
            && token
                .split('.')
                .all(|s| !s.is_empty() && s.bytes().any(|b| b.is_ascii_alphabetic())));
    (n, literal)
}

#[derive(Clone, Default)]
pub struct Composer {
    pub rules: Rules,
    raw: String,
    cursor: usize,
}

impl Composer {
    pub fn raw(&self) -> &str {
        &self.raw
    }
    pub fn clear(&mut self) {
        self.raw.clear();
        self.cursor = 0;
    }
    pub fn insert(&mut self, c: char) {
        self.raw.insert(self.cursor, c);
        self.cursor += c.len_utf8();
    }
    pub fn replace(&mut self, text: &str) {
        self.raw = text.to_owned();
        self.cursor = text.len();
    }
    fn spans(&self, flush: bool) -> impl Iterator<Item = (usize, &str, bool)> {
        let mut offset = 0;
        let mut token_end = 0;
        let mut literal = false;
        std::iter::from_fn(move || {
            if offset == self.raw.len() {
                return None;
            }
            if offset >= token_end {
                let (n, is_literal) = run(&self.raw[offset..]);
                token_end = offset + n;
                literal = is_literal;
            }
            if literal && offset < token_end {
                offset += 1;
                return Some((offset, &self.raw[offset - 1..offset], false));
            }
            let (len, value, pending) = self.rules.token(&self.raw[offset..], flush);
            offset += len;
            Some((offset, value, pending))
        })
    }
    pub fn render(&self, mode: Mode, flush: bool) -> (String, usize) {
        if mode == Mode::Ascii {
            return (
                self.raw.clone(),
                byte_to_utf16(&self.raw, self.cursor).unwrap(),
            );
        }
        let mut text = String::new();
        let mut position = 0;
        let mut prev = 0;
        for (end, value, _) in self.spans(flush) {
            text.push_str(value);
            if prev < self.cursor {
                position += value.encode_utf16().count()
            }
            prev = end;
        }
        if mode == Mode::Katakana {
            text = katakana(&text)
        }
        (text, position)
    }
    pub fn pending(&self) -> bool {
        self.spans(false).last().is_some_and(|v| v.2)
    }
    /// Emit completed units, retaining ambiguous roman input for the next key.
    pub fn drain_ready(&mut self, mode: Mode) -> String {
        // "nn" may become "nna" in a later key event.
        let mut end = 0;
        let mut out = String::new();
        for (i, s, pending) in self.spans(false) {
            if pending {
                break;
            }
            if i == self.raw.len() && &self.raw[end..i] == "nn" {
                break;
            }
            end = i;
            out.push_str(s);
        }
        self.raw.drain(..end);
        self.cursor = self.cursor.saturating_sub(end);
        if mode == Mode::Katakana {
            katakana(&out)
        } else {
            out
        }
    }
    fn boundaries(&self) -> Vec<usize> {
        let mut result = vec![0];
        for (i, _, pending) in self.spans(false) {
            if pending {
                let start = *result.last().unwrap();
                result.extend(start + 1..=i);
            } else {
                result.push(i)
            }
        }
        result
    }
    pub fn left(&mut self) {
        self.cursor = self
            .boundaries()
            .into_iter()
            .take_while(|&x| x < self.cursor)
            .last()
            .unwrap_or(0)
    }
    pub fn right(&mut self) {
        self.cursor = self
            .boundaries()
            .into_iter()
            .find(|&x| x > self.cursor)
            .unwrap_or(self.raw.len())
    }
    pub fn backspace(&mut self) {
        let end = self.cursor;
        self.left();
        self.raw.drain(self.cursor..end);
    }
    pub fn delete(&mut self) {
        let start = self.cursor;
        self.right();
        self.raw.drain(start..self.cursor);
        self.cursor = start;
    }
}

pub fn romanize(raw: &str) -> String {
    let mut c = Composer::default();
    c.replace(raw);
    c.render(Mode::Hiragana, true).0
}
