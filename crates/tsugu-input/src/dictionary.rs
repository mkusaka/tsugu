use std::{
    collections::{BTreeMap, HashMap, HashSet},
    io::{self, Read, Write},
    sync::Arc,
};
use unicode_segmentation::UnicodeSegmentation;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Word {
    pub surface: String,
    pub left: u16,
    pub right: u16,
    pub cost: i32,
}

// Replay is immutable and shared by sessions. Store sorted surface and
// reading pairs in one buffer to avoid cloning the whole registration
// history when a session records its next explicit reading.
#[derive(Default)]
pub(crate) struct Readings {
    text: String,
    offsets: Vec<(usize, usize)>,
}

impl Readings {
    fn from_log(latest: HashMap<&str, &str>) -> Self {
        let mut rows: Vec<_> = latest.into_iter().collect();
        rows.sort_unstable_by_key(|&(surface, _)| surface);
        let bytes = rows.iter().map(|(s, k)| s.len() + k.len()).sum();
        let mut text = String::with_capacity(bytes);
        let mut offsets = Vec::with_capacity(rows.len());
        for (surface, key) in rows {
            let start = text.len();
            text.push_str(surface);
            offsets.push((start, text.len()));
            text.push_str(key);
        }
        Self { text, offsets }
    }

    fn get(&self, surface: &str) -> Option<&str> {
        let i = self
            .offsets
            .binary_search_by(|&(start, mid)| self.text[start..mid].cmp(surface))
            .ok()?;
        let end = self
            .offsets
            .get(i + 1)
            .map_or(self.text.len(), |&(next, _)| next);
        Some(&self.text[self.offsets[i].1..end])
    }
}

#[derive(Clone, Default)]
pub(crate) struct Index {
    // Explicit readings break reverse-lookup ties independently of the
    // sorted base, mutable overlays and order of dictionary compaction.
    pub(crate) replayed: Arc<Readings>,
    pub(crate) live_readings: Arc<HashMap<String, String>>,
    pub(crate) okuri: Arc<BTreeMap<String, BTreeMap<String, String>>>,
    pub(crate) literals: Option<Arc<HashSet<String>>>,
    pub(crate) matrix: Option<Arc<crate::matrix::Matrix>>,
    pub(crate) mapped: Option<Arc<crate::mapped::Mapped>>,
    pub(crate) base: Arc<[(String, Vec<Word>)]>,
    pub(crate) entries: BTreeMap<String, Vec<Word>>,
    pub(crate) edges: Arc<BTreeMap<(u16, u16), i32>>,
    pub(crate) jisyo: Arc<BTreeMap<String, crate::jisyo::Notes>>,
    pub(crate) max_bytes: usize,
}

impl Index {
    pub(crate) fn preferred_reading(&self, surface: &str) -> Option<&str> {
        self.live_readings
            .get(surface)
            .map(String::as_str)
            .or_else(|| self.replayed.get(surface))
    }

    fn len(&self) -> usize {
        self.mapped.as_ref().map_or(self.base.len(), |m| m.len())
    }
    fn key(&self, i: usize) -> &str {
        self.mapped
            .as_ref()
            .map_or_else(|| self.base[i].0.as_str(), |m| m.key(i))
    }
    // UTF-8 byte order is the lexicon order. Accessing an immutable key
    // for comparison alone does not need another UTF-8 validation pass.
    fn key_bytes(&self, i: usize) -> &[u8] {
        self.mapped
            .as_ref()
            .map_or_else(|| self.base[i].0.as_bytes(), |m| m.key_bytes(i))
    }
    fn words(&self, i: usize) -> &[Word] {
        self.mapped
            .as_ref()
            .map_or_else(|| self.base[i].1.as_slice(), |m| m.words(i))
    }
    pub(crate) fn lower_bound(&self, key: &str) -> usize {
        let (mut lo, mut hi) = self
            .mapped
            .as_ref()
            .map_or((0, self.base.len()), |m| m.search_range(key));
        while lo < hi {
            let mid = lo + (hi - lo) / 2;
            if self.key_bytes(mid) < key.as_bytes() {
                lo = mid + 1
            } else {
                hi = mid
            }
        }
        lo
    }
    fn base_words(&self, key: &str) -> &[Word] {
        let i = self.lower_bound(key);
        if i < self.len() && self.key_bytes(i) == key.as_bytes() {
            self.words(i)
        } else {
            &[]
        }
    }
    // An empty hit means a longer key is possible. None terminates the
    // search only after ruling out longer keys in both sorted sources.
    fn prefix_words(&self, key: &str) -> Option<&[Word]> {
        let overlay = self
            .entries
            .range::<str, _>((std::ops::Bound::Included(key), std::ops::Bound::Unbounded))
            .next();
        if let Some((k, words)) = overlay {
            if k == key {
                return Some(words);
            }
        }
        let i = self.lower_bound(key);
        if i < self.len() {
            let candidate = self.key_bytes(i);
            if candidate == key.as_bytes() {
                return Some(self.words(i));
            }
            if candidate.starts_with(key.as_bytes()) {
                return Some(&[]);
            }
        }
        overlay.filter(|(k, _)| k.starts_with(key)).map(|_| &[][..])
    }
    // Merge the sorted base and overlay while suppressing shadowed readings.
    fn range<'a: 'p, 'p>(
        &'a self,
        prefix: &'p str,
    ) -> impl Iterator<Item = (&'a str, &'a [Word])> + 'p {
        let mut i = self.lower_bound(prefix);
        let mut delta = self
            .entries
            .range::<str, _>((
                std::ops::Bound::Included(prefix),
                std::ops::Bound::Unbounded,
            ))
            .peekable();
        std::iter::from_fn(move || {
            if let Some((key, _)) = delta.peek() {
                let order = if i < self.len() {
                    key.as_str().cmp(self.key(i))
                } else {
                    std::cmp::Ordering::Less
                };
                if !order.is_gt() {
                    if order.is_eq() {
                        i += 1
                    }
                    let (k, v) = delta.next()?;
                    return Some((k.as_str(), v.as_slice()));
                }
            }
            if i == self.len() || !self.key(i).starts_with(prefix) {
                return None;
            }
            let row = (self.key(i), self.words(i));
            i += 1;
            Some(row)
        })
        .take_while(move |(k, _)| k.starts_with(prefix))
    }
}

/// A lattice edge in reading and display order.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Segment {
    pub reading: String,
    pub surface: String,
}

/// Clones share an immutable index. Updates use copy-on-write.
#[derive(Clone)]
pub struct Dictionary(pub(crate) Arc<Index>);

impl Default for Dictionary {
    fn default() -> Self {
        let mut d = Self::empty();
        d.import_skk(include_str!("sample.skk"));
        d
    }
}

#[derive(Clone, Copy)]
struct Path {
    // Local slot in the finalized row at start. Edges starting at zero
    // have no lexical predecessor.
    previous: u32,
    start: u16,
    end: u16,
    // One-based index into the destination row's shared surfaces.
    word: Option<std::num::NonZeroUsize>,
    cost: i64,
}
impl Path {
    fn previous<'a>(&self, rows: &'a [Row]) -> Option<&'a Path> {
        (self.start != 0).then(|| &rows[self.start as usize].nodes[self.previous as usize])
    }
    fn reading<'a>(&self, text: &'a str) -> &'a str {
        &text[self.start as usize..self.end as usize]
    }
    fn surface<'a>(&self, text: &'a str, rows: &'a [Row]) -> &'a str {
        self.word.map_or_else(
            || self.reading(text),
            |i| {
                let row = &rows[self.end as usize];
                let index = i.get() - 1;
                let start = if index == 0 { 0 } else { row.ends[index - 1] };
                &row.words[start..row.ends[index]]
            },
        )
    }
}

/// Session-local prefix lattice. The dictionary identity, N and common UTF-8
/// prefix must all match before a previous row can be reused.
#[derive(Default)]
pub struct ConversionCache {
    pub(crate) has_literal_edge: bool,
    dictionary: std::sync::Weak<Index>,
    text: String,
    n: usize,
    rows: Vec<Row>,
}

// Each destination owns one arena. Buckets rank local slots, not paths,
// so insertion never moves a predecessor. An edit drops entire suffix
// arenas. Every surviving edge points strictly into an earlier row.
#[derive(Default)]
struct Row {
    nodes: Vec<Path>,
    // Path indices survive growth of the shared UTF-8 buffer.
    words: String,
    ends: Vec<usize>,
    buckets: BTreeMap<u16, Vec<usize>>,
}

impl Row {
    // A long conversion retains no reusable prefix. Once a row has emitted
    // every outgoing edge, discard its ranking buckets and keep only nodes
    // still reachable from those destinations. Rewrite each reference once.
    fn retire(&mut self, start: usize, destinations: &mut [Row]) {
        self.buckets.clear();
        if self.nodes.len() <= 64 {
            return;
        }
        let mut slots = vec![u32::MAX; self.nodes.len()];
        let mut live = Vec::new();
        for edge in destinations.iter_mut().flat_map(|row| &mut row.nodes) {
            if edge.start as usize == start {
                let old = edge.previous as usize;
                if slots[old] == u32::MAX {
                    slots[old] = live.len() as u32;
                    live.push(self.nodes[old]);
                }
                edge.previous = slots[old];
            }
        }
        self.nodes = live;
    }
}

impl ConversionCache {
    fn trace(&self, slot: usize) -> impl Iterator<Item = &Path> {
        let last = &self.rows.last().unwrap().nodes[slot];
        std::iter::successors(Some(last), |path| path.previous(&self.rows))
    }
}

// The four-field header is ignored by earlier readers. Honor it only
// immediately before a valid five-field registration of the same pair.
fn okuri_header(line: &str) -> Option<(&str, &str, &str)> {
    let rest = line.strip_prefix("#okuri-v1\t")?.lines().next()?;
    let (key, rest) = rest.split_once('\t')?;
    let (suffix, word) = rest.split_once('\t')?;
    (key.ends_with(|c: char| c.is_ascii_lowercase())
        && !suffix.is_empty()
        && !suffix.contains(char::is_control)
        && !word.contains(char::is_control))
    .then_some((key, suffix, word))
}

impl Dictionary {
    /// Load the same base and local overlays in every process. Preserve the
    /// mapped base so a small personal dictionary never expands it into RAM.
    pub fn from_profile(dir: &std::path::Path) -> io::Result<Self> {
        let path = dir.join("dictionary.bin");
        let base = if path.try_exists()? {
            Self::open(path)?
        } else {
            Self::default()
        };
        Ok(base.with_overlays(dir))
    }

    /// The native keyboard can still use personal words if a compiled base
    /// is missing or corrupt. Ignore unreadable optional text files.
    pub fn with_overlays(mut self, dir: &std::path::Path) -> Self {
        let path = dir.join("literal-words.txt");
        if path
            .symlink_metadata()
            .is_ok_and(|m| m.is_file() && m.len() <= 65536)
        {
            if let Ok(words) = std::fs::read_to_string(path) {
                let words: HashSet<_> = words
                    .lines()
                    .map(str::trim)
                    .filter(|word| {
                        (1..=64).contains(&word.len())
                            && word.bytes().all(|b| b.is_ascii_lowercase())
                    })
                    .map(str::to_owned)
                    .collect();
                if !words.is_empty() {
                    Arc::make_mut(&mut self.0).literals = Some(Arc::new(words));
                }
            }
        }
        for name in ["dictionary.skk", "dictionary.tsv", "registered.tsv"] {
            let path = dir.join(name);
            if !path.symlink_metadata().is_ok_and(|m| m.is_file()) {
                continue;
            }
            if name == "registered.tsv" {
                // One interrupted UTF-8 append must not hide earlier or
                // later complete registrations. Never rewrite the source.
                if let Ok(data) = std::fs::read(path) {
                    let mut latest = HashMap::new();
                    let mut condition = None;
                    for row in data.split_inclusive(|&b| b == b'\n') {
                        let prior = condition.take();
                        let Ok(line) = std::str::from_utf8(row) else {
                            continue;
                        };
                        if self.import_tsv(line, Some(&mut latest)) == 1 {
                            if let Some((key, suffix, word)) = prior {
                                let value = line
                                    .lines()
                                    .next()
                                    .and_then(|s| s.strip_prefix(key))
                                    .and_then(|s| s.strip_prefix("\t0\t0\t0\t"));
                                if value == Some(word) {
                                    self.prefer_okuri(key, suffix, word);
                                }
                            }
                        } else {
                            condition = okuri_header(line);
                        }
                    }
                    self.remember_readings(latest);
                }
            } else if let Ok(data) = std::fs::read_to_string(path) {
                if name == "dictionary.skk" {
                    self.import_skk(&data);
                } else {
                    self.import_mozc(&data);
                }
            }
        }
        if self.0.mapped.is_none() {
            self.compact();
        }
        self
    }

    // Ties can appear later, when a mapped row moves into the overlay,
    // the base is compacted, or another dictionary is imported.
    fn remember_readings(&mut self, latest: HashMap<&str, &str>) {
        if latest.is_empty() {
            return;
        }
        let index = Arc::make_mut(&mut self.0);
        if index.replayed.offsets.is_empty() && index.live_readings.is_empty() {
            index.replayed = Arc::new(Readings::from_log(latest));
        } else {
            // Reapplying overlays must preserve previous, unrelated choices.
            Arc::make_mut(&mut index.live_readings).extend(
                latest
                    .into_iter()
                    .map(|(v, k)| (v.to_owned(), k.to_owned())),
            );
        }
    }

    pub fn empty() -> Self {
        Self(Arc::default())
    }
    /// Freeze bulk imports to a sorted base. Future registrations copy only
    /// the mutable overlay and the touched reading's candidates.
    pub fn compact(&mut self) {
        if self.0.entries.is_empty() {
            return;
        }
        let index = Arc::make_mut(&mut self.0);
        let mut rows = Vec::with_capacity(index.len() + index.entries.len());
        if index.len() == 0 {
            for (k, mut v) in std::mem::take(&mut index.entries) {
                v.shrink_to_fit();
                rows.push((k, v));
            }
        } else {
            rows.extend(index.range("").map(|(k, v)| (k.to_owned(), v.to_owned())));
            index.entries.clear();
        }
        index.mapped = None;
        index.base = rows.into();
    }
    pub fn insert(&mut self, reading: &str, surface: &str, cost: i32) {
        self.add(
            reading,
            Word {
                surface: surface.into(),
                left: 0,
                right: 0,
                cost,
            },
        );
    }
    /// Replay explicit registrations in append order. The latest wins ties
    /// without dropping homographs or changing normal lexicon import order.
    pub(crate) fn register(&mut self, reading: &str, surface: &str) {
        if reading.is_empty() || surface.is_empty() {
            return;
        }
        if !reading.ends_with(|c: char| c.is_ascii_lowercase()) {
            let recent = Arc::make_mut(&mut Arc::make_mut(&mut self.0).live_readings);
            if let Some(previous) = recent.get_mut(surface) {
                reading.clone_into(previous);
            } else {
                recent.insert(surface.to_owned(), reading.to_owned());
            }
        }
        self.register_word(reading, surface);
    }

    fn register_word(&mut self, reading: &str, surface: &str) {
        // Move an existing row directly. Long-lived logs can repeat the
        // same homophones thousands of times, already in sorted buckets.
        let words = self.mutable_words(reading);
        let start = words.partition_point(|w| w.cost < 0);
        if let Some(position) = words
            .iter()
            .position(|w| w.left == 0 && w.right == 0 && w.surface == surface)
        {
            if position >= start {
                words[position].cost = 0;
                words[start..=position].rotate_right(1);
            }
        } else {
            words.insert(
                start,
                Word {
                    surface: surface.to_owned(),
                    left: 0,
                    right: 0,
                    cost: 0,
                },
            );
        }
    }
    fn mutable_words(&mut self, reading: &str) -> &mut Vec<Word> {
        let index = Arc::make_mut(&mut self.0);
        index.max_bytes = index.max_bytes.max(reading.len());
        if index.len() == 0 {
            index.entries.entry(reading.into()).or_default()
        } else {
            if !index.entries.contains_key(reading) {
                let words = index.base_words(reading).to_owned();
                index.entries.insert(reading.into(), words);
            }
            index.entries.get_mut(reading).unwrap()
        }
    }
    fn add(&mut self, reading: &str, word: Word) {
        if reading.is_empty() || word.surface.is_empty() {
            return;
        }
        let entries = self.mutable_words(reading);
        if let Some(w) = entries
            .iter_mut()
            .find(|w| w.left == word.left && w.right == word.right && w.surface == word.surface)
        {
            w.cost = w.cost.min(word.cost);
        } else {
            entries.push(word)
        }
        entries.sort_by_key(|w| w.cost);
    }
    pub fn connect(&mut self, previous: u16, next: u16, cost: i32) {
        Arc::make_mut(&mut Arc::make_mut(&mut self.0).edges).insert((previous, next), cost);
    }
    pub fn import_mozc(&mut self, text: &str) -> usize {
        self.import_tsv(text, None)
    }
    fn import_tsv<'a>(
        &mut self,
        text: &'a str,
        mut registrations: Option<&mut HashMap<&'a str, &'a str>>,
    ) -> usize {
        let mut count = 0;
        for line in text.lines() {
            let mut fields = line.split('\t');
            let (Some(key), Some(left), Some(right), Some(cost), Some(surface)) = (
                fields.next(),
                fields.next(),
                fields.next(),
                fields.next(),
                fields.next(),
            ) else {
                continue;
            };
            let (Ok(left), Ok(right), Ok(cost)) = (left.parse(), right.parse(), cost.parse())
            else {
                continue;
            };
            if key.is_empty() || surface.is_empty() {
                continue;
            }
            if registrations.is_some()
                && (fields.next().is_some()
                    || key.contains(char::is_control)
                    || surface.contains(char::is_control))
            {
                continue;
            }
            if let Some(latest) = registrations
                .as_deref_mut()
                .filter(|_| (left, right, cost) == (0, 0, 0))
            {
                if !key.ends_with(|c: char| c.is_ascii_lowercase()) {
                    latest.insert(surface, key);
                }
                self.register_word(key, surface);
                count += 1;
                continue;
            }
            self.add(
                key,
                Word {
                    surface: surface.into(),
                    left,
                    right,
                    cost,
                },
            );
            count += 1;
        }
        count
    }
    pub fn export_skk(&self) -> String {
        self.skk_text(true)
    }

    /// Export only the fields retained by the compact binary lexicon.
    pub fn export_skk_surfaces(&self) -> String {
        self.skk_text(false)
    }

    fn skk_text(&self, metadata: bool) -> String {
        let mut result = String::new();
        let empty = crate::jisyo::Notes::default();
        let mut seen = HashSet::new();
        for (key, values) in self.0.range("") {
            if key.contains(char::is_whitespace) || key.starts_with(';') {
                continue;
            }
            let notes = if metadata {
                self.0.jisyo.get(key).unwrap_or(&empty)
            } else {
                &empty
            };
            result.push_str(key);
            result.push_str(" /");
            // SKK has no POS field. Emit each visible surface in rank
            // order once, without allocating a set for short rows.
            if values.len() > 16 {
                seen.clear();
            }
            for (i, word) in values.iter().enumerate() {
                let first = if values.len() <= 16 {
                    !values[..i]
                        .iter()
                        .any(|other| other.surface == word.surface)
                } else {
                    seen.insert(word.surface.as_str())
                };
                if first {
                    notes.write(&mut result, &word.surface);
                }
            }
            if metadata {
                notes.write_groups(&mut result, self.0.okuri.get(key));
            }
            result.push('\n');
        }
        if metadata {
            for (key, notes) in self.0.jisyo.iter() {
                if self.exact(key).is_empty() {
                    result.push_str(key);
                    result.push_str(" /");
                    notes.write_groups(&mut result, None);
                    result.push('\n');
                }
            }
        }
        result
    }
    /// One whole selected surface. Preserve ambiguous alternatives in normal
    /// lookup order and exclude abbreviated SKK okuri keys.
    pub fn reading_for(&self, surface: &str) -> Option<String> {
        if surface.is_empty() {
            return None;
        }
        let index = &self.0;
        let preferred = index.preferred_reading(surface);
        let mut best: Option<(i32, String)> = None;
        let mut consider = |reading: &str, cost: i32| {
            if !reading.ends_with(|c: char| c.is_ascii_lowercase())
                && best.as_ref().is_none_or(|(old, _)| {
                    cost < *old || (cost == *old && preferred.is_some_and(|key| key == reading))
                })
            {
                best = Some((cost, reading.into()));
            }
        };
        for (key, words) in index
            .entries
            .iter()
            .chain(index.base.iter().map(|(k, v)| (k, v)))
        {
            if let Some(w) = words.iter().find(|w| w.surface == surface) {
                consider(key, w.cost);
            }
        }
        if let Some(mapped) = &index.mapped {
            if let Some((offset, first)) = surface
                .char_indices()
                .find(|&(_, c)| crate::reconversion::kanji(c))
            {
                let mask = crate::mapped::continuation_mask(&surface[offset + first.len_utf8()..]);
                for (key, value, cost, _) in mapped.kanji_records(first, offset == 0, mask) {
                    if value == surface.as_bytes() {
                        consider(std::str::from_utf8(key).unwrap(), cost);
                    }
                }
            } else {
                for i in mapped.matching_rows(surface) {
                    if let Some((_, cost, _)) = mapped
                        .surfaces(i)
                        .find(|(value, _, _)| *value == surface.as_bytes())
                    {
                        consider(mapped.key(i), cost);
                    }
                }
            }
        }
        best.map(|(_, reading)| reading)
    }

    pub fn exact(&self, reading: &str) -> &[Word] {
        self.0
            .entries
            .get(reading)
            .map(Vec::as_slice)
            .unwrap_or_else(|| self.0.base_words(reading))
    }

    /// Tab first asks for the entire prefix. On a miss, keep the converted
    /// words through a standalone particle and complete the final kana.
    pub(crate) fn predict_phrase(&self, text: &str) -> Vec<String> {
        let direct = self.predict(text, 16);
        if !direct.is_empty() || text.len() > 512 || text.chars().take(4).count() < 4 {
            return direct;
        }
        let parts = self.segments(text);
        let mut rest = text;
        let mut split = None;
        for (i, part) in parts.iter().enumerate() {
            let Some(tail) = rest.strip_prefix(&part.reading) else {
                return direct;
            };
            rest = tail;
            // The final kana of an incomplete word may itself look like
            // a particle (e.g. も in しつも). Require two kana after it.
            if rest.chars().nth(1).is_none() {
                break;
            }
            if i == 0
                || part.reading != part.surface
                || !matches!(
                    part.reading.as_str(),
                    "は" | "が" | "を" | "に" | "の" | "で" | "と" | "も" | "から" | "まで"
                )
            {
                continue;
            }
            let previous = &parts[i - 1];
            if previous.surface != previous.reading
                || !previous.reading.chars().all(|c| ('ぁ'..='ゖ').contains(&c))
            {
                split = Some((&parts[..=i], rest));
            }
        }
        let Some((head, tail)) = split else {
            return direct;
        };
        if !tail
            .chars()
            .all(|c| ('ぁ'..='ゖ').contains(&c) || c == 'ー')
        {
            return direct;
        }

        // Bound work even for common prefixes. One row per possible next
        // kana prevents early lexical branches from filling the panel.
        let mut words = Vec::new();
        let mut key = tail.to_owned();
        for kana in ('ぁ'..='ゖ').chain(['ー']) {
            key.push(kana);
            if let Some((reading, entries)) = self.0.range(&key).next() {
                if !reading.ends_with(|c: char| c.is_ascii_lowercase()) {
                    for word in entries.iter().take(2) {
                        words.push((
                            self.edge(0, word.left) + i64::from(word.cost),
                            word.surface.as_str(),
                        ));
                    }
                }
            }
            key.pop();
        }
        words.sort_by_key(|w| w.0);
        let prefix: String = head.iter().map(|p| p.surface.as_str()).collect();
        let mut seen = HashSet::new();
        words
            .into_iter()
            .filter(|(_, word)| seen.insert(*word))
            .take(16)
            .map(|(_, word)| format!("{prefix}{word}"))
            .collect()
    }

    pub fn predict(&self, prefix: &str, limit: usize) -> Vec<String> {
        // Several readings and part-of-speech edges can display the same
        // surface. Keep the earliest occurrence and clone only visible words.
        let surfaces = self
            .0
            .range(prefix)
            .flat_map(|(_, words)| words.iter().map(|word| word.surface.as_str()));
        // A normal Tab panel fits in one small vector. Larger API requests
        // retain hashed membership to avoid quadratic comparisons.
        if limit == 0 {
            return Vec::new();
        }
        if limit <= 16 {
            let mut choices = Vec::with_capacity(limit);
            for surface in surfaces {
                if !choices.iter().any(|s| s == surface) {
                    choices.push(surface.to_owned());
                    if choices.len() == limit {
                        break;
                    }
                }
            }
            return choices;
        }
        let mut seen = HashSet::new();
        surfaces
            .filter(|&surface| seen.insert(surface))
            .take(limit)
            .map(str::to_owned)
            .collect()
    }
    pub fn prefixes<'a>(&'a self, text: &'a str) -> impl Iterator<Item = (&'a str, &'a Word)> + 'a {
        text.char_indices()
            .map(|(i, c)| i + c.len_utf8())
            .take_while(|&end| end <= self.0.max_bytes)
            .map_while(move |end| {
                let key = &text[..end];
                self.0.prefix_words(key).map(|words| (key, words))
            })
            .flat_map(|(key, words)| words.iter().map(move |w| (key, w)))
    }
    pub(super) fn edge(&self, previous: u16, next: u16) -> i64 {
        i64::from(
            self.0
                .edges
                .get(&(previous, next))
                .copied()
                .or_else(|| self.0.matrix.as_ref()?.get(previous, next))
                .unwrap_or(0),
        )
    }

    // Across の, prefer a noun spelling supported by the cheapest
    // compound of the same two readings. Require two kanji on each
    // side so short particles and inflections cannot supply evidence.
    fn nominal_hint(&self, (noun, spelling): (&str, &str), key: &str) -> Option<String> {
        let nominal =
            |s: &str| s.chars().nth(1).is_some() && s.chars().all(crate::reconversion::kanji);
        if !nominal(spelling) || key.chars().nth(1).is_none() {
            return None;
        }
        let compound = self.exact(&format!("{noun}{key}")).first()?;
        let rest = compound.surface.strip_prefix(spelling)?;
        nominal(rest).then(|| rest.to_owned())
    }

    /// A noun plus the continuative form of a godan verb can also appear
    /// as a compound noun. Use only its cheapest attested spelling as weak
    /// evidence. The verb must already exist and retain most of its cost.
    fn predicate_hint(&self, (noun, spelling): (&str, &str), key: &str) -> Option<String> {
        let last = key.chars().next_back()?;
        let (plain, ending) = "うくぐすつぬぶむる"
            .chars()
            .zip("いきぎしちにびみり".chars())
            .find(|&(plain, ending)| last == plain || last == ending)?;
        let reading = key.strip_suffix(last)?;
        if reading.is_empty() || !reading.chars().all(|c| ('ぁ'..='ゖ').contains(&c)) {
            return None;
        }
        let nominal = format!("{noun}{reading}{ending}");
        // Rendaku can obscure a compound such as 手振り. Use the voiced
        // spelling only when no direct compound exists and both verb
        // forms are attested without voicing.
        let best = if let Some(best) = self.exact(&nominal).first() {
            best
        } else {
            let first = reading.chars().next()?;
            let voiced = Self::voiced(first)?;
            let rest = &reading[first.len_utf8()..];
            let best = self
                .exact(&format!("{noun}{voiced}{rest}{ending}"))
                .first()?;
            let stem = best.surface.strip_prefix(spelling)?.strip_suffix(ending)?;
            if !spelling.chars().any(crate::reconversion::kanji)
                || ![ending, plain].into_iter().all(|suffix| {
                    self.exact(&format!("{reading}{suffix}"))
                        .iter()
                        .any(|w| w.surface.strip_suffix(suffix) == Some(stem))
                })
            {
                return None;
            }
            best
        };
        let stem = best.surface.strip_prefix(spelling)?.strip_suffix(ending)?;
        stem.chars()
            .any(|c| ('一'..='鿿').contains(&c))
            .then(|| format!("{stem}{last}"))
    }

    fn voiced(first: char) -> Option<char> {
        "かきくけこさしすせそたちつてとはひふへほ"
            .chars()
            .zip("がぎぐげござじずぜぞだぢづでどばびぶべぼ".chars())
            .find_map(|(plain, voiced)| (first == plain).then_some(voiced))
    }

    // A geminated stem can come from う, つ or る. Resolve it only if
    // an attested compound, continuative and plain verb agree on its
    // spelling. Conflicting analyses provide no ranking evidence.
    fn geminate_hint(&self, (noun, spelling): (&str, &str), key: &str) -> Option<String> {
        let raw = key.strip_suffix('っ')?;
        let first = raw.chars().next()?;
        if !spelling.chars().any(crate::reconversion::kanji) {
            return None;
        }
        let mut hint = None;
        for initial in std::iter::once(first).chain(Self::voiced(first)) {
            for (ending, plain) in [('い', 'う'), ('ち', 'つ'), ('り', 'る')] {
                let compound = format!("{noun}{initial}{}{ending}", &raw[first.len_utf8()..]);
                let Some(stem) = self
                    .exact(&compound)
                    .first()
                    .and_then(|w| w.surface.strip_prefix(spelling))
                    .and_then(|w| w.strip_suffix(ending))
                else {
                    continue;
                };
                if !stem.chars().any(crate::reconversion::kanji)
                    || ![ending, plain].into_iter().all(|last| {
                        self.exact(&format!("{raw}{last}"))
                            .iter()
                            .any(|w| w.surface.strip_suffix(last) == Some(stem))
                    })
                {
                    continue;
                }
                if hint.is_some_and(|other| other != stem) {
                    return None;
                }
                hint = Some(stem);
            }
        }
        hint.map(|stem| format!("{stem}っ"))
    }

    // An ichidan stem may undergo rendaku inside a compound, as in
    // 目 + 覚める (め + さめる → めざめる). Check both full dictionary
    // forms before using the compound as evidence for the bare stem.
    fn voiced_predicate_hint(&self, (noun, spelling): (&str, &str), key: &str) -> Option<String> {
        let first = key.chars().next()?;
        let voiced = Self::voiced(first)?;
        let rest = &key[first.len_utf8()..];
        if !rest.ends_with(|c| "いきぎしじちぢにひびぴみりえけげせぜてでねへべぺめれ".contains(c))
            || !spelling.chars().any(crate::reconversion::kanji)
        {
            return None;
        }
        let compound = self.exact(&format!("{noun}{voiced}{rest}る")).first()?;
        let verb = compound.surface.strip_prefix(spelling)?;
        let stem = verb.strip_suffix('る')?;
        if !stem.chars().any(crate::reconversion::kanji)
            || !self
                .exact(&format!("{key}る"))
                .iter()
                .any(|word| word.surface == verb)
        {
            return None;
        }
        Some(stem.to_owned())
    }

    // A one-kana modifier can be ambiguous with a particle. Accept an
    // alternate spelling only if the modifier, overlap and both adjacent
    // compounds are independently attested in this dictionary.
    fn compound_hint<'a>(&'a self, text: &'a str) -> Option<(&'a str, &'a str, &'a str)> {
        let first = text.chars().next()?;
        if !('ぁ'..='ゖ').contains(&first) || text.chars().take(4).count() < 4 {
            return None;
        }
        let (key, tail) = text.split_at(first.len_utf8());
        let noun = self.exact(tail).first()?.surface.as_str();
        let kanji = |c: char| ('一'..='鿿').contains(&c);
        if !noun.chars().all(kanji) || noun.chars().count() < 3 {
            return None;
        }
        let mut hint = None;
        for (prefix, word) in self.prefixes(text) {
            if prefix.len() <= key.len() || prefix.len() == text.len() {
                continue;
            }
            // A shorter kanji compound may precede a longer kana spelling
            // in the sorted lexicon. Check every proper prefix before ranking.
            if word
                .surface
                .strip_prefix(key)
                .is_some_and(|rest| !rest.is_empty() && noun.starts_with(rest))
            {
                return None;
            }
            if hint.is_some() {
                continue;
            }
            let c = word.surface.chars().next()?;
            let (modifier, overlap) = word.surface.split_at(c.len_utf8());
            if kanji(c)
                && !overlap.is_empty()
                && noun.starts_with(overlap)
                && self
                    .exact(&prefix[key.len()..])
                    .iter()
                    .any(|w| w.surface == overlap)
                && self.exact(key).iter().any(|w| w.surface == modifier)
            {
                if self.exact(text).iter().any(|w| w.cost <= 0) {
                    return None;
                }
                hint = Some((key, modifier, noun));
            }
        }
        hint
    }

    /// Return lexical segments of the first ranked candidate.
    pub fn segments(&self, text: &str) -> Vec<Segment> {
        self.segments_cached(text, None, &mut ConversionCache::default())
    }

    pub(crate) fn segments_cached(
        &self,
        text: &str,
        selected: Option<&str>,
        cache: &mut ConversionCache,
    ) -> Vec<Segment> {
        // Use the panel's shortlist even when a long conversion evicted
        // the lattice. A selected alternative may be outside the best path.
        let limit = if selected.is_some() {
            16
        } else if cache.text == text && cache.dictionary.ptr_eq(&Arc::downgrade(&self.0)) {
            cache.n
        } else {
            1
        };
        if text.len() > 4096 {
            *cache = ConversionCache::default();
            return vec![Segment {
                reading: text.into(),
                surface: text.into(),
            }];
        }
        let end = self.paths(text, limit, cache);
        let mut parts = Vec::new();
        // Follow the path displaying the actual selection. Predictions and
        // generated alternatives may have no path. Leave them undivided.
        let slot = end.into_iter().find(|&slot| {
            let Some(mut rest) = selected else {
                return true;
            };
            for path in cache.trace(slot) {
                let Some(prefix) = rest.strip_suffix(path.surface(text, &cache.rows)) else {
                    return false;
                };
                rest = prefix;
            }
            rest.is_empty()
        });
        if let Some(slot) = slot {
            for path in cache.trace(slot) {
                parts.push(Segment {
                    reading: path.reading(text).into(),
                    surface: path.surface(text, &cache.rows).into(),
                });
            }
        }
        if text.len() > 512 {
            *cache = ConversionCache::default();
        }
        parts.reverse();
        parts
    }

    // A noun can span a verb stem and a sentence-final auxiliary. Only
    // discount the stem when both its dictionary form and the competing
    // noun are attested. Keep ordinary continuations such as 解体する.
    fn auxiliary_hint<'a>(&'a self, text: &str) -> Option<(usize, usize, &'a str)> {
        let (object, tail) = text.rsplit_once('を')?;
        if object.is_empty() {
            return None;
        }
        let stem = tail.strip_suffix("たい").or_else(|| {
            ["だ", "です", "なので", "だった", "でした"]
                .iter()
                .find_map(|end| tail.strip_suffix(end)?.strip_suffix("そう"))
        })?;
        let aux = if tail.ends_with("たい") {
            "たい"
        } else {
            "そう"
        };
        let whole = &tail[..stem.len() + aux.len()];
        if !self.exact(aux).iter().any(|w| w.surface == aux)
            || !self
                .exact(whole)
                .first()
                .is_some_and(|w| w.cost > 0 && w.surface.chars().all(crate::reconversion::kanji))
        {
            return None;
        }
        let last = stem.chars().next_back()?;
        let plain = "いきぎしちにびみり"
            .chars()
            .zip("うくぐすつぬぶむる".chars())
            .find_map(|(i, u)| (i == last).then_some(u))?;
        let forms = self.exact(&format!("{}{plain}", stem.strip_suffix(last)?));
        let spelling = self.exact(stem).iter().find(|w| {
            w.cost > 0
                && w.surface.strip_suffix(last).is_some_and(|base| {
                    base.chars().any(crate::reconversion::kanji)
                        && forms
                            .iter()
                            .any(|v| v.surface.strip_suffix(plain) == Some(base))
                })
        })?;
        Some((text.len() - tail.len(), stem.len(), &spelling.surface))
    }

    /// Keep the cheapest N paths per right context at each grapheme boundary.
    fn paths(&self, text: &str, limit: usize, cache: &mut ConversionCache) -> Vec<usize> {
        if text.is_empty() || limit == 0 {
            *cache = ConversionCache::default();
            return Vec::new();
        }
        let hint = self.compound_hint(text);
        // Keep the same shortlist for segmentation and candidate display.
        let n = if hint.is_some() {
            limit.clamp(16, 64)
        } else {
            limit.min(64)
        };
        let id = Arc::downgrade(&self.0);
        let reusable = n == cache.n && cache.dictionary.ptr_eq(&id);
        let finish = |rows: &[Row]| {
            let row = rows.last().unwrap();
            let mut scored = Vec::with_capacity(row.nodes.len());
            for (&right, slots) in &row.buckets {
                let cost = self.edge(right, 0);
                scored.extend(slots.iter().map(|&i| (row.nodes[i].cost + cost, i)));
            }
            scored.sort_by_key(|&(cost, _)| cost);
            let mut end: Vec<_> = scored.into_iter().map(|(_, i)| i).collect();
            if let Some((key, modifier, noun)) = hint {
                let matches = |&slot: &usize, head: &str| {
                    let path = &row.nodes[slot];
                    path.word.is_some()
                        && path.surface(text, rows) == noun
                        && path.previous(rows).is_some_and(|p| {
                            p.start == 0
                                && p.end as usize == key.len()
                                && p.word.is_some()
                                && p.surface(text, rows) == head
                        })
                };
                if end.first().is_some_and(|p| matches(p, key)) {
                    if let Some(i) = end.iter().position(|p| matches(p, modifier)) {
                        end[..=i].rotate_right(1);
                    }
                }
            }
            end
        };
        if reusable && cache.text == text {
            return finish(&cache.rows);
        }
        let mut shared: usize = if reusable {
            cache
                .text
                .graphemes(true)
                .zip(text.graphemes(true))
                .take_while(|(a, b)| a == b)
                .map(|(a, _)| a.len())
                .sum()
        } else {
            0
        };
        let auxiliary = self.auxiliary_hint(text);
        // The final auxiliary can disappear when typing continues.
        for (start, _, _) in auxiliary
            .into_iter()
            .chain(self.auxiliary_hint(&cache.text))
        {
            shared = shared.min(start);
        }
        // Extending a Latin run can turn roman input into an identifier.
        // Revisit its first byte when either side of an edit contains one.
        if shared < text.len() || shared < cache.text.len() {
            while shared > 0 && crate::composer::identifier_byte(text.as_bytes()[shared - 1]) {
                shared -= 1;
            }
        }
        let retained = text.len() <= 512;
        let rows = &mut cache.rows;
        if shared == 0 {
            rows.clear();
            let start = Path {
                previous: 0,
                start: 0,
                end: 0,
                word: None,
                cost: 0,
            };
            rows.push(Row {
                nodes: vec![start],
                words: String::new(),
                ends: Vec::new(),
                buckets: BTreeMap::from([(0, vec![0])]),
            });
        } else {
            rows.truncate(shared + 1);
        }
        rows.resize_with(text.len() + 1, Row::default);
        let mut token_end = 0;
        let mut boundary = vec![false; text.len() + 1];
        for (i, _) in text.grapheme_indices(true) {
            boundary[i] = true;
        }
        boundary[text.len()] = true;
        for (start, c) in text.grapheme_indices(true) {
            let mut literal = false;
            if start >= token_end && c.is_ascii() {
                let (n, is_literal) = crate::composer::run(&text[start..]);
                token_end = start + n;
                literal = is_literal;
            }
            // Identifier rollback can end inside a grapheme with Prepend
            // characters. Rebuild any unknown edge crossing that byte.
            if start.saturating_add(self.0.max_bytes.max(c.len())) <= shared {
                continue;
            }
            let (previous, following) = rows.split_at_mut(start + 1);
            let incoming = &previous[start];
            let mut farthest = 0;
            // Each reading boundary has the same incoming paths for all
            // words with a shared left context. Cache their best base cost.
            let mut minima = [None; 64];
            // Keep the source order for ties and reuse its bounds across
            // every outgoing word at this reading boundary.
            #[derive(Clone, Copy, Default)]
            struct Source<'a> {
                right: u16,
                paths: &'a [usize],
                first: i64,
                last: Option<i64>,
                edge: i64,
            }
            let mut small = [Source::default(); 64];
            let mut large;
            let count = incoming.buckets.len();
            let sources = if count <= small.len() {
                &mut small[..count]
            } else {
                large = vec![Source::default(); count];
                &mut large[..]
            };
            for (src, (&right, paths)) in sources.iter_mut().zip(&incoming.buckets) {
                src.right = right;
                src.paths = paths;
                src.first = incoming.nodes[paths[0]].cost;
                src.last = paths.get(n - 1).map(|&slot| incoming.nodes[slot].cost);
            }
            let mut visit = |len: usize, surface: Option<&str>, left, right, cost: i32| {
                if start + len <= shared || !boundary[start + len] {
                    return;
                }
                farthest = farthest.max(len);
                let row = &mut following[len - 1];
                let bucket = row
                    .buckets
                    .entry(right)
                    .or_insert_with(|| Vec::with_capacity(n));
                let minimum = &mut minima[usize::from(left) % 64];
                if bucket.len() == n
                    && minimum.is_some_and(|(id, best)| {
                        id == left && row.nodes[bucket[n - 1]].cost <= best + i64::from(cost)
                    })
                {
                    return;
                }
                let mut best = i64::MAX;
                let mut word = None;
                let mut surface_id = || {
                    if word.is_none() {
                        if let Some(s) = surface {
                            // Start with eight two-kanji spellings. Rows
                            // containing only literal paths allocate neither.
                            if row.ends.is_empty() {
                                row.words.reserve(48);
                                row.ends.reserve(8);
                            }
                            row.words.push_str(s);
                            row.ends.push(row.words.len());
                            word = std::num::NonZeroUsize::new(row.ends.len());
                        }
                    }
                    word
                };
                // At most 65536 distinct right IDs times 64 paths,
                // and at most 4096 bytes in one conversion.
                let path = |slot: usize, cost, word| Path {
                    previous: slot as u32,
                    start: start as u16,
                    end: (start + len) as u16,
                    word,
                    cost,
                };
                // Every path in a source bucket receives the same edge
                // and word costs. A full bucket supplies n paths at or
                // below its last adjusted cost. Skip a source only if even
                // its first path is strictly more expensive than that bound.
                let mut cutoff = i64::MAX;
                for src in sources.iter_mut() {
                    src.edge = self.edge(src.right, left);
                    best = best.min(src.first + src.edge);
                    if let Some(last) = src.last {
                        cutoff = cutoff.min(last + src.edge);
                    }
                }
                for src in sources.iter() {
                    if src.first + src.edge > cutoff {
                        continue;
                    }
                    let paths = src.paths;
                    let delta = src.edge + i64::from(cost);
                    if bucket.is_empty() {
                        let base = row.nodes.len();
                        let id = surface_id();
                        row.nodes.extend(
                            paths
                                .iter()
                                .map(|&slot| path(slot, incoming.nodes[slot].cost + delta, id)),
                        );
                        bucket.extend(base..row.nodes.len());
                        continue;
                    }
                    // A full source can replace the entire destination in
                    // order. Keep the usual merge on ties for stable ranking.
                    if n > 1
                        && paths.len() == n
                        && bucket.len() == n
                        && incoming.nodes[paths[n - 1]].cost + delta < row.nodes[bucket[0]].cost
                    {
                        let id = surface_id();
                        for (&from, &to) in paths.iter().zip(bucket.iter()) {
                            row.nodes[to] = path(from, incoming.nodes[from].cost + delta, id);
                        }
                        continue;
                    }
                    // Vacant slots always accept the first paths. After
                    // that, compare ascending new and descending old scores
                    // to find exactly how many incumbents are displaced.
                    // If more paths remain, keep + take == n, so
                    // keep is positive while take < paths.len() <= n.
                    let room = (n - bucket.len()).min(paths.len());
                    let mut keep = bucket.len();
                    let mut take = room;
                    while take < paths.len()
                        && incoming.nodes[paths[take]].cost + delta
                            < row.nodes[bucket[keep - 1]].cost
                    {
                        keep -= 1;
                        take += 1;
                    }
                    if take == 0 {
                        continue;
                    }
                    let id = surface_id();
                    if room > 0 {
                        let base = row.nodes.len();
                        row.nodes.resize(base + room, path(0, 0, None));
                        bucket.extend(base..base + room);
                    }
                    // Merge backwards in place. Emit the new path last
                    // on ties. This row has not produced any descendants.
                    while take > 0 {
                        let slot = paths[take - 1];
                        let score = incoming.nodes[slot].cost + delta;
                        let dest = bucket[keep + take - 1];
                        if keep > 0 && row.nodes[bucket[keep - 1]].cost > score {
                            keep -= 1;
                            row.nodes[dest] = row.nodes[bucket[keep]];
                        } else {
                            take -= 1;
                            row.nodes[dest] = path(slot, score, id);
                        }
                    }
                }
                *minimum = Some((left, best));
            };
            if literal {
                visit(token_end - start, None, 0, 0, 0);
            }
            // Use a single context per boundary to preserve the sorted
            // per-right-ID cost buckets and the same result at any N.
            // Both objects and subjects can be attested as the noun in
            // noun + verb compounds. Require a separate, literal particle.
            let cheapest = || {
                incoming
                    .buckets
                    .values()
                    .filter_map(|v| v.first())
                    .map(|&slot| &incoming.nodes[slot])
                    .min_by_key(|p| p.cost)
            };
            let genitive = text[..start].ends_with('の');
            let noun = if genitive || text[..start].ends_with(['を', 'が']) {
                cheapest()
                    .filter(|p| {
                        matches!(p.reading(text), "を" | "が" | "の")
                            && p.surface(text, previous) == p.reading(text)
                    })
                    .and_then(|p| p.previous(previous))
                    .filter(|p| p.word.is_some())
                    .map(|p| (p.reading(text), p.surface(text, previous)))
            } else {
                None
            };
            // Distinguish 半 from homophones after a counted unit.
            // Require a literal number and independent dictionary evidence
            // for the complete unit + half, e.g. 年半.
            let counted_half = text[start..].starts_with("はん")
                && cheapest().is_some_and(|unit| {
                    let Some(number) = unit.previous(previous) else {
                        return false;
                    };
                    let digits = number.surface(text, previous);
                    !digits.is_empty()
                        && digits
                            .chars()
                            .all(|c| c.is_ascii_digit() || "一二三四五六七八九十百千万".contains(c))
                        && !self
                            .exact(&text[number.start as usize..start + "はん".len()])
                            .first()
                            .is_some_and(|w| w.surface.ends_with('半'))
                        && self
                            .exact(&format!("{}はん", unit.reading(text)))
                            .first()
                            .is_some_and(|word| {
                                word.surface.strip_suffix('半')
                                    == Some(unit.surface(text, previous))
                            })
                });
            // Prefixes arrive grouped by reading. Homographs share one lookup.
            let mut length = 0;
            let mut hint = None;
            for (key, w) in self.prefixes(&text[start..]) {
                if noun.is_some() && length != key.len() {
                    length = key.len();
                    hint = noun.and_then(|pair| {
                        if genitive {
                            return self.nominal_hint(pair, key);
                        }
                        if key.ends_with('っ') {
                            return self.geminate_hint(pair, key);
                        }
                        self.predicate_hint(pair, key)
                            .or_else(|| self.voiced_predicate_hint(pair, key))
                    });
                }
                let cost = if w.cost > 0
                    && noun.is_some()
                    && !genitive
                    && auxiliary == Some((start, key.len(), w.surface.as_str()))
                {
                    w.cost / 3
                } else if w.cost > 0
                    && ((counted_half && key == "はん" && w.surface == "半")
                        || hint.as_deref() == Some(w.surface.as_str()))
                {
                    w.cost - w.cost / 3
                } else {
                    w.cost
                };
                visit(key.len(), Some(w.surface.as_str()), w.left, w.right, cost);
            }
            visit(c.len(), None, 0, 0, 20000);
            if !retained && start >= shared {
                previous[start].retire(start, &mut following[..farthest]);
            }
        }
        let end = finish(rows);
        if retained {
            cache.n = n;
            cache.dictionary = id;
            cache.text.clear();
            cache.text.push_str(text);
        }
        end
    }
    pub fn convert(&self, text: &str, limit: usize) -> Vec<String> {
        self.convert_cached(text, limit, &mut ConversionCache::default())
    }
    pub fn convert_cached(
        &self,
        text: &str,
        limit: usize,
        cache: &mut ConversionCache,
    ) -> Vec<String> {
        if text.len() > 4096 && limit != 0 {
            *cache = ConversionCache::default();
            return vec![text.into()];
        }
        let n = limit.min(64);
        let end = self.paths(text, limit, cache);
        // A recognized prefix can hide a misspelled tail in the first surface.
        cache.has_literal_edge = end
            .first()
            .is_some_and(|&slot| cache.trace(slot).any(|part| part.word.is_none()));
        let mut candidates = Vec::with_capacity(n.min(end.len()));
        let mut parts = Vec::new();
        let mut seen = HashSet::new();
        for slot in end {
            // Reuse the trace buffer. Concatenation sizes the result once
            // from the surfaces instead of growing it after each segment.
            parts.clear();
            parts.extend(cache.trace(slot).map(|p| p.surface(text, &cache.rows)));
            parts.reverse();
            let surface = parts.concat();
            let unique = if n <= 16 {
                !candidates.contains(&surface)
            } else {
                seen.insert(surface.clone())
            };
            if unique {
                candidates.push(surface);
                if candidates.len() == n {
                    break;
                }
            }
        }
        if text.len() > 512 {
            *cache = ConversionCache::default();
        }
        candidates
    }

    pub fn write_to(&self, mut dst: impl Write) -> io::Result<()> {
        if let Some(matrix) = &self.0.matrix {
            matrix.write(&mut dst)?
        } else {
            dst.write_all(b"TSGD\x01")?
        }
        for ((left, right), cost) in self.0.edges.iter() {
            dst.write_all(&[1])?;
            dst.write_all(&left.to_le_bytes())?;
            dst.write_all(&right.to_le_bytes())?;
            dst.write_all(&cost.to_le_bytes())?;
        }
        for (key, values) in self.0.range("") {
            for word in values {
                dst.write_all(&[2])?;
                dst.write_all(&word.left.to_le_bytes())?;
                dst.write_all(&word.right.to_le_bytes())?;
                dst.write_all(&word.cost.to_le_bytes())?;
                for field in [key, word.surface.as_str()] {
                    let len =
                        u16::try_from(field.len()).map_err(|_| io::ErrorKind::InvalidInput)?;
                    dst.write_all(&len.to_le_bytes())?;
                    dst.write_all(field.as_bytes())?;
                }
            }
        }
        dst.write_all(&[0])
    }
    pub fn read_from(mut src: impl Read) -> io::Result<Self> {
        fn read<const N: usize>(src: &mut impl Read) -> io::Result<[u8; N]> {
            let mut buffer = [0; N];
            src.read_exact(&mut buffer)?;
            Ok(buffer)
        }
        fn field(src: &mut impl Read) -> io::Result<String> {
            let len = u16::from_le_bytes(read(src)?) as usize;
            if len == 0 {
                return Err(io::ErrorKind::InvalidData.into());
            }
            let mut bytes = vec![0; len];
            src.read_exact(&mut bytes)?;
            String::from_utf8(bytes).map_err(|_| io::ErrorKind::InvalidData.into())
        }
        let mut d = Self::empty();
        Arc::make_mut(&mut d.0).matrix = crate::matrix::Matrix::read(&mut src)?;
        loop {
            let [tag] = read(&mut src)?;
            if tag == 0 {
                d.compact();
                return Ok(d);
            }
            let left = u16::from_le_bytes(read(&mut src)?);
            let right = u16::from_le_bytes(read(&mut src)?);
            let cost = i32::from_le_bytes(read(&mut src)?);
            match tag {
                1 => d.connect(left, right, cost),
                2 => d.add(
                    &field(&mut src)?,
                    Word {
                        left,
                        right,
                        cost,
                        surface: field(&mut src)?,
                    },
                ),
                _ => return Err(io::ErrorKind::InvalidData.into()),
            }
        }
    }
}

#[cfg(test)]
mod path_tests {
    use super::*;

    #[test]
    fn segment_focus_preserves_full_lattice_until_the_dictionary_changes() {
        use crate::{Engine, Key, Session};

        let mut d = Dictionary::empty();
        d.insert("を", "を", 1);
        d.insert("みる", "見る", 1);
        d.insert("みる", "観る", 1);
        let reading = "APIをみる";
        let mut session = Session::new(Engine::Standard, d);
        for c in reading.chars() {
            session.handle(Key::Char(c));
        }
        let first = session.handle(Key::Space);
        assert_eq!(first.preedit, "APIを見る");
        let original = session.standard.cache.dictionary.clone();
        for key in [Key::Right, Key::Left, Key::Escape, Key::Space] {
            session.handle(key);
            let cache = &session.standard.cache;
            assert_eq!(cache.text, reading);
            assert!(original.ptr_eq(&cache.dictionary));
        }
        session.dictionary_mut().insert("みる", "診る", 0);
        let updated = session.handle(Key::Left);
        assert_eq!(updated.preedit, "APIを診る");
        assert_eq!(updated.candidates[0], "診る");
        assert!(!original.ptr_eq(&session.standard.cache.dictionary));
    }

    #[test]
    fn a_full_bucket_keeps_earlier_ties_but_checks_other_right_ids() {
        let mut d = Dictionary::empty();
        d.import_mozc(concat!(
            "あい\t0\t3\t10\tA\n",
            "あい\t0\t3\t10\tB\n",
            "あ\t0\t1\t10\tX\n",
            "あ\t0\t1\t10\tY\n",
            "あ\t0\t2\t25\tZ\n",
            "い\t3\t3\t0\tI\n",
        ));
        // XI and YI tie A and B. The later Z path is costlier until
        // its distinct connection cost is included.
        d.connect(2, 3, -20);
        let expected = ["ZI", "A", "B", "XI", "YI"];
        for n in 1..=expected.len() {
            let mut cache = ConversionCache::default();
            d.convert_cached("あ", n, &mut cache);
            assert_eq!(d.convert_cached("あい", n, &mut cache), expected[..n]);
            assert_eq!(d.convert("あい", n), expected[..n]);
        }
    }

    #[test]
    fn replacing_full_buckets_preserves_ties_and_distinct_left_contexts() {
        let mut d = Dictionary::empty();
        d.import_mozc(concat!(
            "あ\t0\t1\t1\tA\n",
            "あ\t0\t1\t2\tB\n",
            "あ\t0\t2\t20\tC\n",
            "あ\t0\t2\t21\tD\n",
            "い\t5\t3\t0\tX\n",
            "い\t5\t3\t1\tW\n",
            "い\t69\t3\t2\tY\n",
            "い\t69\t3\t3\tZ\n",
        ));
        // IDs 5 and 69 share a cache slot but have different minima.
        // CX and DX replace AX and BX, then AY and BY beat both.
        // AZ ties BY at the cutoff and must not displace it.
        d.connect(2, 5, -40);
        d.connect(1, 69, -60);
        let mut cache = ConversionCache::default();
        assert_eq!(d.convert_cached("あい", 2, &mut cache), ["AY", "BY"]);
        assert_eq!(d.convert_cached("あい", 3, &mut cache), ["AY", "BY", "AZ"]);
        // AY now ties CX. Earlier paths must remain first.
        d.connect(1, 69, -23);
        assert_eq!(d.convert_cached("あい", 2, &mut cache), ["CX", "AY"]);
        assert_eq!(d.convert_cached("あい", 1, &mut cache), ["CX"]);
    }

    #[test]
    fn source_cutoff_keeps_earlier_ties_and_ignores_incomplete_upper_bounds() {
        let mut d = Dictionary::empty();
        d.import_mozc(concat!(
            "あ\t0\t1\t3\tA\n",
            "あ\t0\t2\t8\tB\n",
            "あ\t0\t2\t9\tC\n",
            "あ\t0\t3\t10\tD\n",
            "あ\t0\t3\t11\tE\n",
            "あ\t0\t4\t1\tF\n",
            "い\t7\t8\t5\tI\n",
            "い\t9\t8\t6\tJ\n",
        ));
        // D and E give a full bound of 3. A ties E but arrives
        // earlier. F has the lowest single cost but is not a full set.
        d.connect(3, 7, -8);
        assert_eq!(d.convert("あい", 2), ["FI", "DI"]);
        // Different outgoing left IDs need their own bounds.
        d.connect(4, 9, 100);
        assert_eq!(d.convert("あい", 3), ["FI", "DI", "AI"]);
        d.connect(4, 7, 100);
        assert_eq!(d.convert("あい", 2), ["DI", "AI"]);
        d.connect(2, 9, -12);
        assert_eq!(d.convert("あい", 2), ["BJ", "CJ"]);
    }

    #[test]
    fn surface_offsets_survive_growth_and_cached_unicode_edits() {
        let mut d = Dictionary::empty();
        let mut expected = Vec::new();
        for i in 0..16 {
            let value = format!("{i}{}", "字𠮷は\u{3099}".repeat(i + 1));
            d.insert("あ", &value, i as i32);
            expected.push(value);
        }
        let mut cache = ConversionCache::default();
        for suffix in ["", "🦀", "い", ""] {
            let text = format!("あ{suffix}");
            let values: Vec<_> = expected.iter().map(|v| format!("{v}{suffix}")).collect();
            assert_eq!(d.convert_cached(&text, 16, &mut cache), values);
            let path = d.segments_cached(&text, Some(&values[15]), &mut cache);
            assert_eq!(path[0].surface, expected[15]);
        }
    }

    #[test]
    fn merged_source_buckets_preserve_earlier_ties_and_limit_changes() {
        let mut d = Dictionary::empty();
        d.import_mozc(concat!(
            "あ\t0\t0\t0\tA\n",
            "あ\t0\t0\t3\tB\n",
            "あ\t0\t0\t4\tC\n",
            "あ\t0\t1\t2\tD\n",
            "あ\t0\t1\t4\tE\n",
            "あ\t0\t1\t4\tF\n",
            "あ\t0\t1\t6\tG\n",
            "い\t2\t3\t0\tI\n",
        ));
        d.connect(1, 2, -1);
        // D falls between A and B. E and F tie B and must precede C.
        let expected = ["AI", "DI", "BI", "EI", "FI", "CI", "GI"];
        let mut cache = ConversionCache::default();
        for n in [7, 3, 1, 4, 5, 6, 2] {
            d.convert_cached("あ", n, &mut cache);
            assert_eq!(d.convert_cached("あい", n, &mut cache), expected[..n]);
        }
    }

    #[test]
    fn in_place_merge_matches_stable_sort_at_every_capacity() {
        let mut d = Dictionary::empty();
        let mut expected = Vec::new();
        // Initial gaps, interleaving runs, ties at both ends and a final
        // singleton. Distinct surfaces make every retained rank visible.
        for (right, size, edge) in [(1, 27, 0), (2, 26, -5), (3, 24, 6), (4, 1, -1)] {
            d.connect(right, 5, edge);
            for i in 0..size {
                let cost = i * 3 + i % 2;
                let word = format!("{right}-{i}");
                d.import_mozc(&format!("あ\t0\t{right}\t{cost}\t{word}"));
                expected.push((cost + edge, format!("{word}字")));
            }
        }
        d.import_mozc("い\t5\t6\t0\t字");
        expected.sort_by_key(|entry| entry.0);
        let expected: Vec<_> = expected.into_iter().map(|(_, word)| word).collect();
        let mut cache = ConversionCache::default();
        for n in 1..=64 {
            d.convert_cached("あ", n, &mut cache);
            assert_eq!(d.convert_cached("あい", n, &mut cache), expected[..n]);
        }
        for word in &expected[..16] {
            let path = d.segments_cached("あい", Some(word), &mut cache);
            assert_eq!(path.len(), 2);
            assert_eq!(path[0].surface, word.strip_suffix('字').unwrap());
            assert_eq!(path[1].surface, "字");
        }
    }

    #[test]
    fn long_suffix_reclaims_only_unused_predecessors() {
        let mut d = Dictionary::empty();
        for i in 1..=80 {
            d.import_mozc(&format!("あ\t0\t{i}\t{i}\t{i}"));
        }
        d.insert("あい", "続", 1);
        let mut cache = ConversionCache::default();
        let prefix = "あい".repeat(80);
        let long = format!("{prefix}{}", "あい".repeat(12));
        assert_eq!(d.convert_cached(&prefix, 8, &mut cache)[0], "続".repeat(80));
        let actual = d.convert_cached(&long, 8, &mut cache);
        assert_eq!(actual, d.convert(&long, 8));
        assert_eq!(actual[0], "続".repeat(92));
        assert!(cache.rows.is_empty());
        assert_eq!(d.segments(&long).len(), 92);
    }

    #[test]
    fn repeated_eviction_keeps_predecessors_and_stable_ties() {
        let mut d = Dictionary::empty();
        for id in 1..=24 {
            // Later right IDs have cheaper outgoing edges, in tied pairs.
            d.import_mozc(&format!("あ\t0\t{id}\t0\t{id}"));
            d.connect(id, 30, -i32::from((id - 1) / 2));
        }
        d.import_mozc("い\t30\t31\t0\t甲\nう\t31\t0\t0\t乙");
        let mut cache = ConversionCache::default();
        for (key, suffix) in [("あい", "甲"), ("あいう", "甲乙"), ("あい", "甲")] {
            let expected = [23, 24, 21, 22, 19, 20, 17, 18].map(|id| format!("{id}{suffix}"));
            assert_eq!(d.convert_cached(key, 8, &mut cache), expected);
            assert_eq!(d.convert(key, 1), [format!("23{suffix}")]);
        }
    }
}
