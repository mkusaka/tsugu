use crate::Mode;
use std::{
    collections::BTreeMap,
    sync::{Arc, OnceLock},
};
use unicode_segmentation::UnicodeSegmentation;

#[derive(Clone)]
pub struct Rules(Arc<RuleTable>);

#[derive(Clone)]
struct RuleTable {
    entries: BTreeMap<String, String>,
    lengths: Vec<usize>,
    overlapping: bool,
    indexed_input: bool,
    lowercase: OnceLock<Vec<RuleNode>>,
}

#[derive(Clone, Default)]
struct RuleNode {
    next: [usize; 26],
    value: Option<String>,
}

const PROBE_BYTES: usize = 21;

impl RuleTable {
    // Share the index across sessions. A correction trial only contains
    // lowercase ASCII and can add at most one byte to a 20-byte input.
    fn lowercase(&self) -> &[RuleNode] {
        self.lowercase.get_or_init(|| {
            let mut nodes = vec![RuleNode::default()];
            for (key, value) in &self.entries {
                if key.len() > PROBE_BYTES || !key.bytes().all(|b| b.is_ascii_lowercase()) {
                    continue;
                }
                let mut node = 0;
                for b in key.bytes() {
                    let i = usize::from(b - b'a');
                    if nodes[node].next[i] == 0 {
                        nodes[node].next[i] = nodes.len();
                        nodes.push(RuleNode::default());
                    }
                    node = nodes[node].next[i];
                }
                nodes[node].value = Some(value.clone());
            }
            nodes
        })
    }
}

impl RuleTable {
    fn reindex(&mut self) {
        self.lengths.clear();
        self.lengths.extend(self.entries.keys().map(String::len));
        self.lengths.sort_unstable();
        self.lengths.dedup();
        // Sorted keys place each prefix next to its first extension.
        self.overlapping = self
            .entries
            .keys()
            .zip(self.entries.keys().skip(1))
            .any(|(key, next)| next.starts_with(key));
        // Share the correction trie only if it covers every lower-case
        // start and reaching a terminal never needs further lookahead.
        self.indexed_input = !self.overlapping
            && self.entries.keys().all(|key| {
                !key.as_bytes()[0].is_ascii_lowercase()
                    || (key.len() <= PROBE_BYTES && key.bytes().all(|b| b.is_ascii_lowercase()))
            });
    }

    fn extends(&self, raw: &str) -> bool {
        self.entries
            .range::<str, _>((std::ops::Bound::Excluded(raw), std::ops::Bound::Unbounded))
            .next()
            .is_some_and(|(key, _)| key.starts_with(raw))
    }
}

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
        let mut table = RuleTable {
            entries,
            lengths: Vec::new(),
            overlapping: false,
            indexed_input: false,
            lowercase: OnceLock::new(),
        };
        table.reindex();
        Self(Arc::new(table))
    }

    pub fn set(&mut self, key: &str, value: &str) {
        if key.is_empty() || !key.is_ascii() {
            return;
        }
        let table = Arc::make_mut(&mut self.0);
        table.lowercase.take();
        if value.is_empty() {
            if table.entries.remove(key).is_some() {
                table.reindex();
            }
        } else if table
            .entries
            .insert(key.to_owned(), value.to_owned())
            .is_none()
        {
            table.reindex();
        }
    }

    pub(crate) fn render_trial(&self, mut raw: &str, text: &mut String) {
        debug_assert!(raw.len() <= PROBE_BYTES && raw.bytes().all(|b| b.is_ascii_lowercase()));
        let nodes = self.0.lowercase();
        text.clear();
        while !raw.is_empty() {
            let (len, value, _) = self.token_with_index(raw, true, Some(nodes));
            text.push_str(value);
            raw = &raw[len..];
        }
    }

    /// Raw insertion point after the first unresolved consonant cluster.
    pub(crate) fn vowel_gap(&self, mut raw: &str) -> Option<usize> {
        let total = raw.len();
        let nodes = self.0.lowercase();
        let mut cluster = 0;
        while !raw.is_empty() {
            let (len, value, _) = self.token_with_index(raw, true, Some(nodes));
            if len == 1 && value == &raw[..1] {
                cluster = nodes[cluster].next[usize::from(raw.as_bytes()[0] - b'a')];
                if cluster == 0 {
                    return None;
                }
            } else if cluster != 0 {
                break;
            }
            raw = &raw[len..];
        }
        (cluster != 0).then_some(total - raw.len())
    }

    // For a single resolved okuri rule, find other initials producing
    // the same suffix. Rule edits and built-in syllable boundaries apply.
    pub(crate) fn okuri_initials(&self, raw: &str, suffix: &str) -> Vec<char> {
        let mut initials = Vec::new();
        // nn and n' resolve before the rule table. The configurable xn
        // spelling lives in that table and must still honor user edits.
        let built_in_nasal = suffix == "ん" && matches!(raw, "nn" | "n'");
        if !built_in_nasal && self.0.entries.get(raw).is_none_or(|v| v != suffix) {
            return initials;
        }
        for (key, value) in &self.0.entries {
            if value != suffix || !key.bytes().all(|b| b.is_ascii_lowercase()) {
                continue;
            }
            let initial = char::from(key.as_bytes()[0]);
            if raw.starts_with(initial) || initials.last() == Some(&initial) {
                continue;
            }
            let (len, rendered, _) = self.token(key, true);
            if len == key.len() && rendered == suffix {
                initials.push(initial);
            }
        }
        if suffix == "ん" && !raw.starts_with('n') && !initials.contains(&'n') {
            initials.push('n');
        }
        initials
    }

    fn token<'a>(&'a self, raw: &'a str, flush: bool) -> (usize, &'a str, bool) {
        self.token_with_index(raw, flush, None)
    }

    // Return a raw byte length, the corresponding text and whether it is tentative.
    fn token_with_index<'a>(
        &'a self,
        raw: &'a str,
        flush: bool,
        index: Option<&'a [RuleNode]>,
    ) -> (usize, &'a str, bool) {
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
        if let Some(nodes) = index {
            let mut best = (1, &raw[..1], false);
            let mut node = 0;
            for (i, b) in raw.bytes().enumerate() {
                node = nodes[node].next[usize::from(b - b'a')];
                if node == 0 {
                    break;
                }
                if let Some(value) = &nodes[node].value {
                    best = (i + 1, value.as_str(), false);
                }
            }
            return best;
        }
        if self.0.indexed_input && c.is_ascii_lowercase() {
            if !flush && raw == "tc" {
                return (2, raw, true);
            }
            let nodes = self.0.lowercase();
            let mut node = 0;
            for (i, b) in raw.bytes().enumerate() {
                let index = usize::from(b.wrapping_sub(b'a'));
                node = nodes[node].next.get(index).copied().unwrap_or(0);
                if node == 0 {
                    return (1, &raw[..1], !flush && raw == "n");
                }
                if let Some(value) = &nodes[node].value {
                    return (i + 1, value, false);
                }
            }
            return if flush {
                (1, &raw[..1], false)
            } else {
                (raw.len(), raw, true)
            };
        }
        if c.is_ascii() {
            // A long custom trigger must not cause a probe at every
            // intermediate byte length on each ordinary keystroke.
            let lengths = &self.0.lengths;
            let count = lengths.partition_point(|&size| size <= raw.len());
            // Never emit a shorter match to a streaming client while a
            // longer rule can still win. The default table is prefix-free.
            let may_extend = !flush && count < lengths.len();
            if !flush && raw == "tc" || may_extend && self.0.overlapping && self.0.extends(raw) {
                return (raw.len(), raw, true);
            }
            for &size in lengths[..count].iter().rev() {
                if let Some(value) = raw.get(..size).and_then(|s| self.0.entries.get(s)) {
                    return (size, value, false);
                }
            }
            if !flush && raw == "n" || may_extend && !self.0.overlapping && self.0.extends(raw) {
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
    b.is_ascii_alphanumeric() || matches!(b, b'_' | b':' | b'.' | b'#' | b'/' | b'-')
}

fn explicit_path(token: &str) -> bool {
    if token.starts_with("./") || token.starts_with("../") {
        return token.bytes().any(|b| b.is_ascii_alphabetic());
    }
    if let Some(path) = token.strip_prefix('/') {
        // A single slash can be the Japanese middle dot, e.g. /ka.
        return path.contains('/') && path.bytes().any(|b| b.is_ascii_alphabetic());
    }
    token.split_once("://").is_some_and(|(scheme, host)| {
        !host.is_empty()
            && scheme.starts_with(|c: char| c.is_ascii_alphabetic())
            && scheme
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.'))
    })
}

pub(crate) fn run(raw: &str) -> (usize, bool) {
    let n = raw.bytes().take_while(|&b| identifier_byte(b)).count();
    // Leave sentence punctuation to the active input rules. Explicit
    // directory and URL prefixes can also qualify extensionless paths.
    let token = raw[..n].trim_end_matches(['/', '-', '.']);
    if token.contains('/') && explicit_path(token) {
        let trailing = raw[token.len()..n]
            .bytes()
            .take_while(|&b| b == b'/')
            .count();
        return (token.len() + trailing, true);
    }
    let dotted = token.trim_start_matches(['.', '/']);
    let literal = token.contains("::")
        || token.contains('_')
        || token.contains('#')
        || token.bytes().any(|b| b.is_ascii_uppercase())
        || (dotted.contains('.')
            && dotted
                .split('.')
                .all(|s| !s.is_empty() && s.bytes().any(|b| b.is_ascii_alphabetic())));
    if literal {
        (token.len(), true)
    } else {
        (n, false)
    }
}

// Boundaries are sorted raw byte offsets. A literal protects one host ASCII
// character. An edit boundary only prevents a token from crossing the offset.
#[derive(Clone, Copy)]
struct Boundary {
    at: usize,
    literal: bool,
}

#[derive(Clone, Default)]
pub struct Composer {
    pub(crate) literals: Option<Arc<std::collections::HashSet<String>>>,
    pub rules: Rules,
    raw: String,
    cursor: usize,
    // A partial commit can leave the lowercase tail of a literal identifier.
    // Its original capitalization cue may already belong to the host.
    literal_prefix: usize,
    // Conversely, cutting a romanized token can expose a filename or a
    // configured literal word. Preserve that token's original treatment.
    roman_prefix: usize,
    protected: Vec<Boundary>,
}

impl Composer {
    pub fn raw(&self) -> &str {
        &self.raw
    }
    pub fn clear(&mut self) {
        self.raw.clear();
        self.protected.clear();
        self.literal_prefix = 0;
        self.roman_prefix = 0;
        self.cursor = 0;
    }
    pub(crate) fn has_literal_keys(&self) -> bool {
        self.literal_prefix != 0
            || self.protected.iter().any(|b| b.literal)
            || self
                .literals
                .as_ref()
                .is_some_and(|words| words.contains(&self.raw))
    }
    pub(crate) fn at_end(&self) -> bool {
        self.cursor == self.raw.len()
    }
    /// Inserting before a complete roman unit must not consume it as part
    /// of the new key sequence. Leave pending input and SKK streaming alone.
    pub(crate) fn insert_editable(&mut self, c: char) {
        let at = self.cursor;
        let mut protect_left = false;
        if c.is_ascii_alphabetic() && !self.at_end() {
            let mut start = 0;
            let mut protect_right = false;
            for (end, value, pending) in self.spans(false) {
                let converted = !pending
                    && self.raw.as_bytes()[start].is_ascii_lowercase()
                    && value != &self.raw[start..end];
                if end > at {
                    protect_right = start == at && converted;
                    break;
                }
                // An uppercase key also makes the preceding Latin run
                // literal unless we isolate the completed unit on its left.
                if end == at {
                    protect_left = c.is_ascii_uppercase() && converted;
                }
                start = end;
            }
            if protect_right {
                self.protect_edit(at);
            }
        }
        self.insert(c);
        if protect_left {
            self.protect_edit(at);
        }
    }

    fn protect_edit(&mut self, at: usize) {
        if let Err(i) = self.protected.binary_search_by_key(&at, |b| b.at) {
            self.protected.insert(i, Boundary { at, literal: false });
        }
    }

    pub fn insert(&mut self, c: char) {
        if self.cursor < self.roman_prefix {
            self.roman_prefix += c.len_utf8();
        }
        if self.cursor < self.literal_prefix {
            self.literal_prefix += c.len_utf8();
        }
        for boundary in &mut self.protected {
            if boundary.at >= self.cursor {
                boundary.at += c.len_utf8();
            }
        }
        self.raw.insert(self.cursor, c);
        self.cursor += c.len_utf8();
        self.snap_forward();
    }
    pub fn replace(&mut self, text: &str) {
        self.literal_prefix = 0;
        self.roman_prefix = 0;
        self.protected.clear();
        self.raw = text.to_owned();
        self.cursor = text.len();
    }
    /// A recovered reading already contains kana and literal host text.
    pub(crate) fn replace_literal(&mut self, text: &str) {
        self.replace(text);
        self.protected.extend(
            text.match_indices(|c: char| c.is_ascii())
                .map(|(at, _)| Boundary { at, literal: true }),
        );
    }
    fn splice_boundaries(&mut self, start: usize, end: usize, replacement: usize) {
        self.protected.retain_mut(|boundary| {
            if boundary.at < start {
                return true;
            }
            // A deletion touching an edit boundary can join the two sides
            // again. A host character survives until that character is removed.
            if boundary.at < end || (start < end && boundary.at == end && !boundary.literal) {
                return false;
            }
            boundary.at = boundary.at - (end - start) + replacement;
            true
        });
    }
    /// Discard committed reading bytes while keeping complete raw input units
    /// editable. A cut inside a multi-kana rule retains just its visible tail.
    pub(crate) fn commit_prefix(&mut self, mut bytes: usize) {
        let mut cut = 0;
        let mut tail = String::new();
        for (end, value, _) in self.spans(true) {
            if bytes == 0 {
                break;
            }
            cut = end;
            if bytes < value.len() {
                tail.push_str(&value[bytes..]);
                break;
            }
            bytes -= value.len();
        }
        if let Some((end, literal)) = self.identifier_across(cut) {
            if literal {
                self.literal_prefix = end;
            } else if self.identifier(cut, end).1 {
                self.roman_prefix = end;
            }
        }
        self.roman_prefix = self.roman_prefix.saturating_sub(cut);
        if self.roman_prefix != 0 {
            self.roman_prefix += tail.len();
        }
        self.literal_prefix = self.literal_prefix.saturating_sub(cut);
        self.splice_boundaries(0, cut, tail.len());
        self.raw.replace_range(..cut, &tail);
        self.literal_prefix += tail.len();
        self.finish_conversion();
    }

    pub(crate) fn restore_okuri(&mut self, ending: &str) {
        self.finish_conversion();
        // The two sides were composed independently. Keep the original
        // roman units and prevent reinterpretation such as "nn" + "i".
        self.protected.push(Boundary {
            at: self.raw.len(),
            literal: false,
        });
        self.raw.push_str(ending);
        self.cursor = self.raw.len();
    }

    fn finish_conversion(&mut self) {
        // Conversion already resolved a final ambiguous n. Preserve that
        // reading when returning from candidate selection to editing.
        if self.raw.ends_with('n')
            && self
                .spans(false)
                .last()
                .is_some_and(|(_, value, pending)| pending && value == "n")
        {
            self.raw.pop();
            self.raw.push('ん');
        }
        self.cursor = self.raw.len();
    }
    fn identifier_across(&self, cut: usize) -> Option<(usize, bool)> {
        // Classify the split identifier in the same interval as spans().
        // A capital before an edit boundary cannot make later kana literal.
        if cut > self.literal_prefix
            && cut < self.raw.len()
            && identifier_byte(self.raw.as_bytes()[cut - 1])
        {
            let i = self.protected.partition_point(|b| b.at < cut);
            let left = self.protected[..i]
                .last()
                .map_or(0, |b| b.at + usize::from(b.literal))
                .max(self.literal_prefix);
            let right = self.protected.get(i).map_or(self.raw.len(), |b| b.at);
            let start = left
                + self.raw[left..cut]
                    .trim_end_matches(|c: char| c.is_ascii() && identifier_byte(c as u8))
                    .len();
            if start < cut && cut < right {
                let (len, literal) = self.identifier(start, right);
                if start + len > cut {
                    return Some((start + len, literal));
                }
            }
        }
        None
    }

    fn identifier(&self, offset: usize, end: usize) -> (usize, bool) {
        let raw = &self.raw[offset..end];
        let (n, literal) = run(raw);
        if offset < self.roman_prefix && offset + n <= self.roman_prefix {
            return (n, false);
        }
        if !literal && n > 0 {
            if let Some(words) = &self.literals {
                // Punctuation belongs to the composer, outside the word.
                let word = raw[..n].trim_end_matches(['.', '/', '-']);
                if words.contains(word) {
                    return (word.len(), true);
                }
            }
        }
        (n, literal)
    }

    fn spans(&self, flush: bool) -> impl Iterator<Item = (usize, &str, bool)> {
        let mut offset = 0;
        let mut token_end = 0;
        let mut literal = false;
        let mut boundaries = self.protected.iter().peekable();
        std::iter::from_fn(move || {
            if offset == self.raw.len() {
                return None;
            }
            let boundary = boundaries.next_if(|b| b.at == offset);
            if offset < self.literal_prefix || boundary.is_some_and(|b| b.literal) {
                let start = offset;
                offset += self.raw[offset..].chars().next().unwrap().len_utf8();
                return Some((offset, &self.raw[start..offset], false));
            }
            let next = boundaries.peek();
            let stop = next.map_or(self.raw.len(), |b| b.at);
            if offset >= token_end {
                // Rule triggers and identifier bytes are ASCII. Recovered
                // kana and other Unicode text can bypass both lookups.
                if !self.raw.as_bytes()[offset].is_ascii() {
                    let start = offset;
                    offset += self.raw[offset..].chars().next().unwrap().len_utf8();
                    return Some((offset, &self.raw[start..offset], false));
                }
                let (n, is_literal) = self.identifier(offset, stop);
                token_end = offset + n;
                literal = is_literal;
            }
            if literal && offset < token_end {
                offset += 1;
                return Some((offset, &self.raw[offset - 1..offset], false));
            }
            // A nasal is tentative only while typing at the edit boundary.
            // Moving away must resolve it without merging the following unit.
            let raw = &self.raw[offset..stop];
            let resolve = next.is_some_and(|b| b.literal || (raw == "n" && self.cursor != stop));
            let (len, value, pending) = self.rules.token(raw, flush || resolve);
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
        for (end, value, pending) in self.spans(flush) {
            text.push_str(value);
            if prev < self.cursor {
                // A tentative unit is still editable as individual ASCII keys.
                position += if pending && self.cursor < end {
                    self.cursor - prev
                } else {
                    value.encode_utf16().count()
                }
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
    // A shifted key can complete a pending roman unit. Return its start
    // only when the new key extends that unit, including custom rules.
    // A lone n is a syllable boundary here (e.g. HonI -> ほん + い).
    pub(crate) fn continued_unit(&self, next: char) -> Option<usize> {
        if !self.at_end() {
            return None;
        }
        let (end, tail, pending) = self.spans(false).last()?;
        if !pending || tail == "n" {
            return None;
        }
        let mut joined = String::from(tail);
        joined.push(next);
        (self.rules.token(&joined, false).0 == joined.len()).then_some(end - tail.len())
    }

    pub(crate) fn split_off(&mut self, position: usize, suffix: &mut Self) {
        suffix.replace(&self.raw[position..]);
        self.raw.truncate(position);
        self.protected.retain(|b| b.at < position);
        self.cursor = position;
        self.literal_prefix = self.literal_prefix.min(position);
        self.roman_prefix = self.roman_prefix.min(position);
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
        self.splice_boundaries(0, end, 0);
        self.raw.drain(..end);
        self.literal_prefix = self.literal_prefix.saturating_sub(end);
        self.roman_prefix = self.roman_prefix.saturating_sub(end);
        self.cursor = self.cursor.saturating_sub(end);
        if mode == Mode::Katakana {
            katakana(&out)
        } else {
            out
        }
    }
    /// An editable boundary must end both a roman input unit and an
    /// extended grapheme of the rendered text. A combining mark can join
    /// a kana produced by a rule, so segmenting raw input alone is unsafe.
    fn boundaries(&self) -> Vec<usize> {
        let mut text = String::with_capacity(self.raw.len());
        let mut spans = vec![(0, 0)];
        for (end, value, pending) in self.spans(false) {
            if pending {
                let start = end - value.len();
                spans.extend((1..=value.len()).map(|n| (start + n, text.len() + n)));
            } else {
                spans.push((end, text.len() + value.len()));
            }
            text.push_str(value);
        }
        let mut edges = text
            .grapheme_indices(true)
            .map(|(i, _)| i)
            .chain([text.len()])
            .peekable();
        spans
            .into_iter()
            .filter_map(|(raw, rendered)| {
                while edges.peek().is_some_and(|&i| i < rendered) {
                    edges.next();
                }
                (edges.peek() == Some(&rendered)).then_some(raw)
            })
            .collect()
    }
    fn snap_forward(&mut self) {
        if self.cursor != 0 && self.cursor < self.raw.len() {
            self.cursor = self
                .boundaries()
                .into_iter()
                .find(|&i| i >= self.cursor)
                .unwrap_or(self.raw.len());
        }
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
        self.remove(self.cursor, end);
    }
    fn remove(&mut self, start: usize, end: usize) {
        if start < self.roman_prefix {
            self.roman_prefix -= end.min(self.roman_prefix) - start;
        }
        if start < self.literal_prefix {
            self.literal_prefix -= end.min(self.literal_prefix) - start;
        }
        // While shortening an identifier at either edge, keep the
        // remaining letters separate from neighbouring romanized kana.
        let touches_edit = start > 0
            && end < self.raw.len()
            && self
                .protected
                .iter()
                .any(|b| !b.literal && (b.at == start || b.at == end));
        self.splice_boundaries(start, end, 0);
        self.raw.drain(start..end);
        if touches_edit && matches!(self.identifier_across(start), Some((_, true))) {
            self.protect_edit(start);
        }
        self.cursor = start;
        self.snap_forward();
    }
    pub fn delete(&mut self) {
        let start = self.cursor;
        self.right();
        self.remove(start, self.cursor);
    }
}

pub fn romanize(raw: &str) -> String {
    let mut c = Composer::default();
    c.replace(raw);
    c.render(Mode::Hiragana, true).0
}

#[cfg(test)]
mod rule_tests {
    use super::*;

    #[test]
    fn indexed_input_matches_ordered_rules_before_and_after_edits() {
        let mut rules = Rules::default();
        for (key, value, indexed) in [
            ("ka", "か", true),
            ("ka", "仮", true),
            ("qz", "補", true),
            ("qza", "補完", false),
            ("qza", "", true),
            ("a!", "強調", false),
            ("a!", "", true),
            ("abcdefghijklmnopqrstuvwxyz", "長", false),
            ("abcdefghijklmnopqrstuvwxyz", "", true),
        ] {
            rules.set(key, value);
            assert_eq!(rules.0.indexed_input, indexed, "{key}");
            let mut reference = rules.clone();
            Arc::make_mut(&mut reference.0).indexed_input = false;
            for trigger in rules.0.entries.keys() {
                for end in 1..=trigger.len() {
                    let prefix = &trigger[..end];
                    for suffix in ["", "n", "a", "!", "👩‍💻"] {
                        let raw = format!("{prefix}{suffix}");
                        for flush in [false, true] {
                            assert_eq!(
                                rules.token(&raw, flush),
                                reference.token(&raw, flush),
                                "{raw:?} flush={flush}"
                            );
                        }
                    }
                }
            }
        }
    }
}
