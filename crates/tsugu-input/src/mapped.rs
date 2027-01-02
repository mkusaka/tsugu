//! A private, read-only mmap snapshot. External file replacement, truncation
//! and edits cannot invalidate slices observed by the conversion engine.
use crate::{dictionary::Index, Dictionary, Word};
use memmap2::{Mmap, MmapMut};
use std::{
    collections::HashMap,
    fs::File,
    io::{self, Read},
    path::Path,
    sync::{Arc, OnceLock},
};

// Keep binary search on dense offsets. Allocate the larger per-reading
// decoding locks only for groups reached by a successful lookup.
const PAGE_ROWS: usize = 32;
type Page = [OnceLock<Box<[Word]>>; PAGE_ROWS];

// For lexicons up to 64 MiB the high six bits of a record offset
// can reject impossible continuations before reading the record.
// Zero means the surface ends at the first kanji. Larger lexicons
// retain their full offsets and skip this filter.
const OFFSET_BITS: u32 = 26;
const TAGGED_LIMIT: usize = 1 << OFFSET_BITS;
fn continuation(tail: &str) -> u32 {
    tail.chars().next().map_or(0, |c| 1 + c as u32 % 63)
}
pub(super) fn continuation_mask(tail: &str) -> u64 {
    1 << continuation(tail)
}

fn encoded_offset(bytes: usize, position: usize, tail: &str) -> u32 {
    if bytes <= TAGGED_LIMIT {
        position as u32 | (continuation(tail) << OFFSET_BITS)
    } else {
        position as u32
    }
}
fn matching_offsets(offsets: &[u32], bytes: usize, mask: u64) -> impl Iterator<Item = usize> + '_ {
    // An untagged offset can use all high bits. Keep them intact.
    let (mask, offset_mask) = if bytes <= TAGGED_LIMIT {
        (mask, TAGGED_LIMIT - 1)
    } else {
        (u64::MAX, usize::MAX)
    };
    offsets
        .iter()
        .filter(move |&&pos| mask & (1 << (pos >> OFFSET_BITS)) != 0)
        .map(move |&pos| pos as usize & offset_mask)
}

// Large dictionaries are dominated by surfaces beginning with unified CJK
// ideographs. Direct addressing avoids hashing those characters for each
// validated record. Small dictionaries and other ranges stay sparse.
struct KanjiIndex {
    common: Vec<Vec<u32>>,
    sparse: HashMap<(char, bool), Vec<u32>>,
}

impl KanjiIndex {
    fn new(bytes: usize) -> Self {
        let count = if bytes >= 16 * 1024 * 1024 {
            0xa000 - 0x4e00
        } else {
            0
        };
        Self {
            common: vec![Vec::new(); count],
            sparse: HashMap::new(),
        }
    }
    fn insert(&mut self, first: char, leading: bool, offset: u32) {
        let i = (first as usize).wrapping_sub(0x4e00);
        let bucket = if leading && i < self.common.len() {
            &mut self.common[i]
        } else {
            self.sparse.entry((first, leading)).or_default()
        };
        if bucket.last() != Some(&offset) {
            bucket.push(offset);
        }
    }
    fn offsets(&self, first: char, leading: bool) -> &[u32] {
        let i = (first as usize).wrapping_sub(0x4e00);
        if leading && i < self.common.len() {
            &self.common[i]
        } else {
            self.sparse
                .get(&(first, leading))
                .map_or(&[], Vec::as_slice)
        }
    }
}

// UTF-8 key order agrees with scalar order. Give each of the first
// two hiragana a slot and keep all smaller/larger characters in the
// corresponding outer slots. Missing characters sort before any suffix.
const KANA: usize = 'ゖ' as usize - 'ぁ' as usize + 1;
const LAST_GROUP: usize = KANA * (KANA + 2) + 1;

fn reading_group(key: &str) -> (usize, bool) {
    let mut chars = key.chars();
    match chars.next() {
        Some(first @ 'ぁ'..='ゖ') => {
            let (next, minimum) = match chars.next() {
                None => (0, true),
                Some(c @ 'ぁ'..='ゖ') => {
                    (1 + (c as usize - 'ぁ' as usize), chars.as_str().is_empty())
                }
                Some(c) if c > 'ゖ' => (KANA + 1, false),
                _ => (0, false),
            };
            (
                1 + (first as usize - 'ぁ' as usize) * (KANA + 2) + next,
                minimum,
            )
        }
        Some(c) if c > 'ゖ' => (LAST_GROUP, false),
        _ => (0, key.is_empty()),
    }
}

pub(crate) struct Mapped {
    bytes: Mmap,
    rows: Vec<u32>,
    groups: Vec<u32>,
    // Separate mixed prefixes so a fallback scan for whole kanji terms
    // never needs to visit rows beginning with kana or Latin text.
    by_kanji: KanjiIndex,
    pages: Vec<OnceLock<Box<Page>>>,
}

fn invalid() -> io::Error {
    io::ErrorKind::InvalidData.into()
}
fn number(bytes: &[u8], i: usize) -> io::Result<u16> {
    Ok(u16::from_le_bytes(
        bytes.get(i..i + 2).ok_or_else(invalid)?.try_into().unwrap(),
    ))
}
fn field_bytes(bytes: &[u8], i: usize) -> io::Result<&[u8]> {
    let len = usize::from(number(bytes, i)?);
    if len == 0 {
        return Err(invalid());
    }
    bytes.get(i + 2..i + 2 + len).ok_or_else(invalid)
}
fn field(bytes: &[u8], i: usize) -> io::Result<&str> {
    std::str::from_utf8(field_bytes(bytes, i)?).map_err(|_| invalid())
}

impl Mapped {
    pub(crate) fn search_range(&self, key: &str) -> (usize, usize) {
        if self.groups.is_empty() {
            return (0, self.rows.len());
        }
        // One or two hiragana alone sort before every longer key in
        // their group. Its first row is already the insertion point.
        let (i, minimum) = reading_group(key);
        let first = self.groups[i] as usize;
        let end = if minimum {
            first
        } else {
            self.groups[i + 1] as usize
        };
        (first, end)
    }
    pub(crate) fn key_bytes(&self, i: usize) -> &[u8] {
        field_bytes(&self.bytes, self.rows[i] as usize + 9).expect("validated immutable key")
    }
    pub(crate) fn key(&self, i: usize) -> &str {
        field(&self.bytes, self.rows[i] as usize + 9).expect("validated immutable key")
    }
    pub(crate) fn len(&self) -> usize {
        self.rows.len()
    }
    pub(crate) fn kanji_records(
        &self,
        first: char,
        leading: bool,
        mask: u64,
    ) -> impl Iterator<Item = (&[u8], &[u8], i32, u16)> + '_ {
        matching_offsets(
            self.by_kanji.offsets(first, leading),
            self.bytes.len(),
            mask,
        )
        .map(move |pos| {
            let key = field_bytes(&self.bytes, pos + 9).unwrap();
            let value = field_bytes(&self.bytes, pos + 11 + key.len()).unwrap();
            (
                key,
                value,
                self.cost(pos),
                number(&self.bytes, pos + 1).unwrap(),
            )
        })
    }

    /// Find potential rows without decoding the full dictionary. Callers
    /// verify the whole surface, since the bytes may occur inside a key.
    pub(crate) fn matching_rows<'a>(&'a self, value: &'a str) -> impl Iterator<Item = usize> + 'a {
        memchr::memmem::find_iter(&self.bytes, value.as_bytes()).filter_map(|pos| {
            self.rows
                .partition_point(|&r| r as usize <= pos)
                .checked_sub(1)
        })
    }
    // Visiting a selected phrase must not initialize the decoded word cache
    // for every dictionary row. Share record boundaries with ordinary lookup.
    fn records(&self, i: usize) -> impl Iterator<Item = (usize, &[u8])> {
        let mut pos = self.rows[i] as usize;
        let end = self
            .rows
            .get(i + 1)
            .map_or(self.bytes.len() - 1, |&r| r as usize);
        let key_len = self.key_bytes(i).len();
        std::iter::from_fn(move || {
            if pos >= end {
                return None;
            }
            let start = pos;
            let surface =
                field_bytes(&self.bytes, pos + 11 + key_len).expect("validated immutable surface");
            pos += 13 + key_len + surface.len();
            Some((start, surface))
        })
    }
    fn cost(&self, pos: usize) -> i32 {
        i32::from_le_bytes(self.bytes[pos + 5..pos + 9].try_into().unwrap())
    }
    pub(crate) fn surfaces(&self, i: usize) -> impl Iterator<Item = (&[u8], i32, u16)> {
        self.records(i)
            .map(|(pos, value)| (value, self.cost(pos), number(&self.bytes, pos + 1).unwrap()))
    }
    pub(crate) fn words(&self, i: usize) -> &[Word] {
        let page = self.pages[i / PAGE_ROWS].get_or_init(Box::default);
        page[i % PAGE_ROWS].get_or_init(|| {
            self.records(i)
                .map(|(pos, surface)| Word {
                    left: number(&self.bytes, pos + 1).unwrap(),
                    right: number(&self.bytes, pos + 3).unwrap(),
                    cost: self.cost(pos),
                    surface: std::str::from_utf8(surface)
                        .expect("validated immutable surface")
                        .into(),
                })
                .collect()
        })
    }
}

impl Dictionary {
    /// Open a sorted TSGD v1 or v2 file produced by write_to. The mapping is
    /// anonymous so no caller is responsible for file lifetime or mutation.
    pub fn open(path: impl AsRef<Path>) -> io::Result<Self> {
        let src = File::open(path)?;
        let size = usize::try_from(src.metadata()?.len()).map_err(|_| invalid())?;
        if !(6..=512 * 1024 * 1024).contains(&size) {
            return Err(invalid());
        }
        // The dense matrix already owns its decoded costs. Stream it once
        // and keep only the remaining lexicon in the immutable snapshot.
        // Bound reads to the initial file length even if it is extended.
        let mut src = io::BufReader::with_capacity(128 * 1024, src).take(size as u64);
        let mut index = Index {
            matrix: crate::matrix::Matrix::read(&mut src)?,
            ..Index::default()
        };
        let remaining = src.limit() as usize;
        if remaining == 0 {
            return Err(invalid());
        }
        let mut map = MmapMut::map_anon(remaining)?;
        src.read_exact(&mut map)?;
        let bytes = map.make_read_only()?;
        let mut rows = Vec::new();
        let grouped = remaining >= 1024 * 1024;
        let mut groups = Vec::with_capacity(if grouped { LAST_GROUP + 2 } else { 0 });
        let mut by_kanji = KanjiIndex::new(remaining);
        let mut pos = 0;
        let mut last: &[u8] = &[];
        let mut last_cost = i32::MIN;
        while let Some(&tag) = bytes.get(pos) {
            if tag == 0 && pos + 1 == bytes.len() {
                if grouped {
                    groups.resize(LAST_GROUP + 2, rows.len() as u32);
                }
                // The index is immutable once validation completes.
                for positions in by_kanji
                    .common
                    .iter_mut()
                    .chain(by_kanji.sparse.values_mut())
                {
                    positions.shrink_to_fit();
                }
                let mut pages = Vec::new();
                pages.resize_with(rows.len().div_ceil(PAGE_ROWS), OnceLock::new);
                index.mapped = Some(Arc::new(Mapped {
                    bytes,
                    rows,
                    groups,
                    pages,
                    by_kanji,
                }));
                return Ok(Self(Arc::new(index)));
            }
            let left = number(&bytes, pos + 1)?;
            let right = number(&bytes, pos + 3)?;
            let cost = i32::from_le_bytes(
                bytes
                    .get(pos + 5..pos + 9)
                    .ok_or_else(invalid)?
                    .try_into()
                    .unwrap(),
            );
            match tag {
                1 if rows.is_empty() => {
                    Arc::make_mut(&mut index.edges).insert((left, right), cost);
                    pos += 9;
                }
                2 => {
                    let key = field_bytes(&bytes, pos + 9)?;
                    let value = field(&bytes, pos + 11 + key.len())?;
                    match key.cmp(last) {
                        std::cmp::Ordering::Less => return Err(invalid()),
                        std::cmp::Ordering::Equal if cost < last_cost => return Err(invalid()),
                        std::cmp::Ordering::Equal => (),
                        std::cmp::Ordering::Greater => {
                            // Byte-identical repeated keys share the first
                            // row's UTF-8 validation. Validate every surface.
                            let text = std::str::from_utf8(key).map_err(|_| invalid())?;
                            if grouped {
                                // Gaps share the next occupied group's insertion point.
                                groups.resize(reading_group(text).0 + 1, rows.len() as u32);
                            }
                            rows.push(pos as u32);
                            index.max_bytes = index.max_bytes.max(key.len());
                            last = key;
                        }
                    }
                    // Index this validated record directly, so looking up
                    // kanji does not scan unrelated homophones in its row.
                    if let Some((offset, first)) = value
                        .char_indices()
                        .find(|&(_, c)| crate::reconversion::kanji(c))
                    {
                        let tail = &value[offset + first.len_utf8()..];
                        by_kanji.insert(first, offset == 0, encoded_offset(remaining, pos, tail));
                    }
                    last_cost = cost;
                    pos += 13 + key.len() + value.len();
                }
                _ => return Err(invalid()),
            }
        }
        Err(invalid())
    }
}

#[cfg(test)]
mod tests {
    use super::{reading_group, KanjiIndex, LAST_GROUP};

    #[test]
    fn continuation_tags_leave_all_untagged_offset_bits_intact() {
        use super::{continuation_mask, encoded_offset, matching_offsets, TAGGED_LIMIT};
        let pos = TAGGED_LIMIT - 1;
        let tagged = [
            encoded_offset(TAGGED_LIMIT, 0, ""),
            encoded_offset(TAGGED_LIMIT, pos, "}"),
            encoded_offset(TAGGED_LIMIT, 1, "😀"),
        ];
        assert_eq!(
            matching_offsets(&tagged, TAGGED_LIMIT, 1).collect::<Vec<_>>(),
            [0]
        );
        assert_eq!(
            matching_offsets(&tagged, TAGGED_LIMIT, continuation_mask("}")).collect::<Vec<_>>(),
            [pos]
        );
        for bytes in [TAGGED_LIMIT + 1, 512 * 1024 * 1024] {
            let offset = encoded_offset(bytes, bytes - 1, "😀");
            assert_eq!(
                matching_offsets(&[offset], bytes, 1).next(),
                Some(bytes - 1)
            );
        }
    }

    #[test]
    fn dense_and_sparse_buckets_keep_the_same_order_and_prefixes() {
        for size in [0, 16 * 1024 * 1024] {
            let mut index = KanjiIndex::new(size);
            for first in ['々', '㐀', '一', '本', '鿿', '﨑', '𠮷'] {
                for offset in [2, 2, 8] {
                    index.insert(first, true, offset);
                }
                index.insert(first, false, 3);
                assert_eq!(index.offsets(first, true), &[2, 8]);
                assert_eq!(index.offsets(first, false), &[3]);
            }
            assert!(index.offsets('語', true).is_empty());
        }
    }

    #[test]
    fn direct_reading_offsets_never_skip_a_smaller_key() {
        let alphabet: Vec<_> = ['a', '\u{3040}']
            .into_iter()
            .chain('ぁ'..='ゖ')
            .chain(['\u{3097}', '語', '𠮷'])
            .collect();
        let mut previous = None;
        let mut check = |key: &str| {
            let (group, minimum) = reading_group(key);
            if let Some(last) = previous {
                assert!(group >= last && (!minimum || group > last), "{key:?}");
            }
            previous = Some(group);
        };
        check("");
        for &a in &alphabet {
            check(&a.to_string());
            for &b in &alphabet {
                check(&format!("{a}{b}"));
                check(&format!("{a}{b}あ"));
            }
        }
        assert_eq!(previous, Some(LAST_GROUP));
    }
}
