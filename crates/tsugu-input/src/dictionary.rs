use std::{
    collections::{BTreeMap, HashSet},
    io::{self, Read, Write},
    sync::Arc,
};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Word {
    pub surface: String,
    pub left: u16,
    pub right: u16,
    pub cost: i32,
}

#[derive(Clone, Default)]
pub(crate) struct Index {
    pub(crate) mapped: Option<Arc<crate::mapped::Mapped>>,
    base: Arc<[(String, Vec<Word>)]>,
    entries: BTreeMap<String, Vec<Word>>,
    pub(crate) edges: Arc<BTreeMap<(u16, u16), i32>>,
    pub(crate) max_bytes: usize,
}

impl Index {
    fn len(&self) -> usize {
        self.mapped.as_ref().map_or(self.base.len(), |m| m.len())
    }
    fn key(&self, i: usize) -> &str {
        self.mapped
            .as_ref()
            .map_or_else(|| self.base[i].0.as_str(), |m| m.key(i))
    }
    fn words(&self, i: usize) -> &[Word] {
        self.mapped
            .as_ref()
            .map_or_else(|| self.base[i].1.as_slice(), |m| m.words(i))
    }
    fn lower_bound(&self, key: &str) -> usize {
        let (mut lo, mut hi) = (0, self.len());
        while lo < hi {
            let mid = lo + (hi - lo) / 2;
            if self.key(mid) < key {
                lo = mid + 1
            } else {
                hi = mid
            }
        }
        lo
    }
    fn base_words(&self, key: &str) -> &[Word] {
        let i = self.lower_bound(key);
        if i < self.len() && self.key(i) == key {
            self.words(i)
        } else {
            &[]
        }
    }
    // Merge the sorted base and overlay while suppressing shadowed readings.
    fn range<'a>(&'a self, prefix: &'a str) -> impl Iterator<Item = (&'a str, &'a [Word])> {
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

struct Path<'a> {
    previous: Option<Arc<Path<'a>>>,
    word: &'a str,
    reading: &'a str,
    cost: i64,
    right: u16,
}

// Release a unique predecessor chain iteratively on small IME thread stacks.
impl Drop for Path<'_> {
    fn drop(&mut self) {
        let mut next = self.previous.take();
        while let Some(mut path) = next.and_then(Arc::into_inner) {
            next = path.previous.take();
        }
    }
}
impl Dictionary {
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
    fn add(&mut self, reading: &str, word: Word) {
        if reading.is_empty() || word.surface.is_empty() {
            return;
        }
        let index = Arc::make_mut(&mut self.0);
        index.max_bytes = index.max_bytes.max(reading.len());
        let entries = if index.len() == 0 {
            index.entries.entry(reading.into()).or_default()
        } else {
            if !index.entries.contains_key(reading) {
                let words = index.base_words(reading).to_owned();
                index.entries.insert(reading.into(), words);
            }
            index.entries.get_mut(reading).unwrap()
        };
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
    pub fn import_skk(&mut self, text: &str) -> usize {
        let mut count = 0;
        for line in text.lines() {
            if line.starts_with(';') {
                continue;
            }
            let Some((key, values)) = line.split_once(char::is_whitespace) else {
                continue;
            };
            if key.is_empty() || !values.trim().starts_with('/') {
                continue;
            }
            for (i, entry) in values.trim().split('/').skip(1).enumerate() {
                if entry.starts_with('[') {
                    break;
                }
                let surface = entry.split(';').next().unwrap();
                if surface.is_empty() || surface.starts_with('(') {
                    continue;
                }
                self.insert(key, surface, 1000 + i.min(999) as i32);
                count += 1;
            }
        }
        count
    }
    pub fn export_skk(&self) -> String {
        let mut result = String::new();
        for (key, values) in self.0.range("") {
            if key.contains(char::is_whitespace) || key.starts_with(';') {
                continue;
            }
            result.push_str(key);
            result.push_str(" /");
            for word in values {
                if !word.surface.contains(['\n', '\r', '/', ';'])
                    && !word.surface.starts_with(['[', '('])
                {
                    result.push_str(&word.surface);
                    result.push('/');
                }
            }
            result.push('\n');
        }
        result
    }
    pub fn exact(&self, reading: &str) -> &[Word] {
        self.0
            .entries
            .get(reading)
            .map(Vec::as_slice)
            .unwrap_or_else(|| self.0.base_words(reading))
    }
    pub fn predict(&self, prefix: &str, limit: usize) -> Vec<String> {
        self.0
            .range(prefix)
            .flat_map(|(_, v)| v.iter().map(|w| w.surface.clone()))
            .take(limit)
            .collect()
    }
    pub fn prefixes<'a>(&'a self, text: &'a str) -> impl Iterator<Item = (&'a str, &'a Word)> + 'a {
        text.char_indices()
            .map(|(i, c)| i + c.len_utf8())
            .take_while(|&end| end <= self.0.max_bytes)
            .flat_map(move |end| {
                self.exact(&text[..end])
                    .iter()
                    .map(move |w| (&text[..end], w))
            })
    }
    fn edge(&self, previous: u16, next: u16) -> i64 {
        i64::from(*self.0.edges.get(&(previous, next)).unwrap_or(&0))
    }

    /// Return lexical segments on the minimum-cost path.
    pub fn segments(&self, text: &str) -> Vec<Segment> {
        let mut parts = Vec::new();
        let end = self.paths(text, 1);
        let mut current = end.first().map(Arc::as_ref);
        while let Some(path) = current {
            if !path.reading.is_empty() {
                parts.push(Segment {
                    reading: path.reading.into(),
                    surface: path.word.into(),
                });
            }
            current = path.previous.as_deref();
        }
        parts.reverse();
        parts
    }

    /// Keep the cheapest N paths per right context at each UTF-8 boundary.
    fn paths<'a>(&'a self, text: &'a str, limit: usize) -> Vec<Arc<Path<'a>>> {
        if text.is_empty() || limit == 0 {
            return Vec::new();
        }
        let n = limit.min(64);
        // Bound both path depth and the scratch lattice on pasted documents.
        if text.len() > 4096 {
            return vec![Arc::new(Path {
                previous: None,
                word: text,
                reading: text,
                cost: 0,
                right: 0,
            })];
        }
        let mut lattice = vec![BTreeMap::<u16, Vec<Arc<Path>>>::new(); text.len() + 1];
        lattice[0].insert(
            0,
            vec![Arc::new(Path {
                previous: None,
                word: "",
                reading: "",
                right: 0,
                cost: 0,
            })],
        );
        for (start, c) in text.char_indices() {
            let incoming = std::mem::take(&mut lattice[start]);
            let mut visit = |len: usize, surface, left, right, cost: i32| {
                let bucket = lattice[start + len].entry(right).or_default();
                for path in incoming.values().flatten() {
                    let score = path.cost + self.edge(path.right, left) + i64::from(cost);
                    let i = bucket.partition_point(|p| p.cost <= score);
                    if i < n {
                        bucket.insert(
                            i,
                            Arc::new(Path {
                                previous: Some(path.clone()),
                                word: surface,
                                reading: &text[start..start + len],
                                cost: score,
                                right,
                            }),
                        );
                        bucket.truncate(n);
                    }
                }
            };
            for (key, w) in self.prefixes(&text[start..]) {
                visit(key.len(), w.surface.as_str(), w.left, w.right, w.cost)
            }
            visit(
                c.len_utf8(),
                &text[start..start + c.len_utf8()],
                0,
                0,
                20000,
            );
        }
        let mut end: Vec<_> = lattice.pop().unwrap().into_values().flatten().collect();
        end.sort_by_key(|p| p.cost + self.edge(p.right, 0));
        end
    }
    pub fn convert(&self, text: &str, limit: usize) -> Vec<String> {
        let n = limit.min(64);
        let end = self.paths(text, limit);
        let mut seen = HashSet::new();
        end.into_iter()
            .map(|p| {
                let mut parts = Vec::new();
                let mut cursor = Some(p.as_ref());
                while let Some(path) = cursor {
                    parts.push(path.word);
                    cursor = path.previous.as_deref();
                }
                parts.into_iter().rev().collect::<String>()
            })
            .filter(|s| seen.insert(s.clone()))
            .take(n)
            .collect()
    }

    pub fn write_to(&self, mut dst: impl Write) -> io::Result<()> {
        dst.write_all(b"TSGD\x01")?;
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
        if &read::<5>(&mut src)? != b"TSGD\x01" {
            return Err(io::ErrorKind::InvalidData.into());
        }
        let mut d = Self::empty();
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
