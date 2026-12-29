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
struct Index {
    entries: BTreeMap<String, Vec<Word>>,
    edges: BTreeMap<(u16, u16), i32>,
    max_bytes: usize,
}

/// Clones share an immutable index. Updates use copy-on-write.
#[derive(Clone)]
pub struct Dictionary(Arc<Index>);

impl Default for Dictionary {
    fn default() -> Self {
        let mut d = Self::empty();
        d.import_skk(include_str!("sample.skk"));
        d
    }
}

#[derive(Clone)]
struct Path<'a> {
    previous: Option<Arc<Path<'a>>>,
    word: &'a str,
    cost: i64,
    right: u16,
}

impl Dictionary {
    pub fn empty() -> Self {
        Self(Arc::default())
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
        let entries = index.entries.entry(reading.into()).or_default();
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
        Arc::make_mut(&mut self.0)
            .edges
            .insert((previous, next), cost);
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
        for (key, values) in &self.0.entries {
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
            .unwrap_or_default()
    }
    pub fn predict(&self, prefix: &str, limit: usize) -> Vec<String> {
        self.0
            .entries
            .range(prefix.to_owned()..)
            .take_while(|(k, _)| k.starts_with(prefix))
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

    /// Keep the cheapest N paths per right context at each UTF-8 boundary.
    pub fn convert(&self, text: &str, limit: usize) -> Vec<String> {
        if text.is_empty() || limit == 0 {
            return Vec::new();
        }
        let n = limit.min(64);
        // Bound both path depth and the scratch lattice on pasted documents.
        if text.len() > 4096 {
            return vec![text.to_owned()];
        }
        let mut lattice = vec![BTreeMap::<u16, Vec<Arc<Path>>>::new(); text.len() + 1];
        lattice[0].insert(
            0,
            vec![Arc::new(Path {
                previous: None,
                word: "",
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
        let mut end: Vec<_> = lattice[text.len()].values().flatten().collect();
        end.sort_by_key(|p| p.cost + self.edge(p.right, 0));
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
        for ((left, right), cost) in &self.0.edges {
            dst.write_all(&[1])?;
            dst.write_all(&left.to_le_bytes())?;
            dst.write_all(&right.to_le_bytes())?;
            dst.write_all(&cost.to_le_bytes())?;
        }
        for (key, values) in &self.0.entries {
            for word in values {
                dst.write_all(&[2])?;
                dst.write_all(&word.left.to_le_bytes())?;
                dst.write_all(&word.right.to_le_bytes())?;
                dst.write_all(&word.cost.to_le_bytes())?;
                for field in [key, &word.surface] {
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
