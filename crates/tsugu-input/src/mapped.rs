//! A private, read-only mmap snapshot. External file replacement, truncation
//! and edits cannot invalidate slices observed by the conversion engine.
use crate::{dictionary::Index, Dictionary, Word};
use memmap2::{Mmap, MmapMut};
use std::{
    fs::File,
    io::{self, Read},
    path::Path,
    sync::{Arc, OnceLock},
};

#[derive(Default)]
struct Row {
    start: u32,
    values: OnceLock<Box<[Word]>>,
}

pub(crate) struct Mapped {
    bytes: Mmap,
    rows: Vec<Row>,
}

fn invalid() -> io::Error {
    io::ErrorKind::InvalidData.into()
}
fn number(bytes: &[u8], i: usize) -> io::Result<u16> {
    Ok(u16::from_le_bytes(
        bytes.get(i..i + 2).ok_or_else(invalid)?.try_into().unwrap(),
    ))
}
fn field(bytes: &[u8], i: usize) -> io::Result<&str> {
    let len = usize::from(number(bytes, i)?);
    if len == 0 {
        return Err(invalid());
    }
    std::str::from_utf8(bytes.get(i + 2..i + 2 + len).ok_or_else(invalid)?).map_err(|_| invalid())
}

impl Mapped {
    pub(crate) fn key(&self, i: usize) -> &str {
        field(&self.bytes, self.rows[i].start as usize + 9).expect("validated immutable key")
    }
    pub(crate) fn len(&self) -> usize {
        self.rows.len()
    }
    /// Find potential rows without decoding the full dictionary. Callers
    /// verify the whole surface, since the bytes may occur inside a key.
    pub(crate) fn matching_rows<'a>(&'a self, value: &'a str) -> impl Iterator<Item = usize> + 'a {
        memchr::memmem::find_iter(&self.bytes, value.as_bytes()).filter_map(|pos| {
            self.rows
                .partition_point(|r| r.start as usize <= pos)
                .checked_sub(1)
        })
    }
    pub(crate) fn words(&self, i: usize) -> &[Word] {
        let row = &self.rows[i];
        row.values.get_or_init(|| {
            let mut pos = row.start as usize;
            let end = self
                .rows
                .get(i + 1)
                .map_or(self.bytes.len() - 1, |r| r.start as usize);
            let mut words = Vec::new();
            let key_len = self.key(i).len();
            while pos < end {
                let surface =
                    field(&self.bytes, pos + 11 + key_len).expect("validated immutable surface");
                words.push(Word {
                    left: number(&self.bytes, pos + 1).unwrap(),
                    right: number(&self.bytes, pos + 3).unwrap(),
                    cost: i32::from_le_bytes(self.bytes[pos + 5..pos + 9].try_into().unwrap()),
                    surface: surface.into(),
                });
                pos += 13 + key_len + surface.len();
            }
            words.into_boxed_slice()
        })
    }
}

impl Dictionary {
    /// Open a sorted TSGD v1 file produced by write_to. The mapping is
    /// anonymous so no caller is responsible for file lifetime or mutation.
    pub fn open(path: impl AsRef<Path>) -> io::Result<Self> {
        let mut src = File::open(path)?;
        let size = usize::try_from(src.metadata()?.len()).map_err(|_| invalid())?;
        if !(6..=512 * 1024 * 1024).contains(&size) {
            return Err(invalid());
        }
        let mut map = MmapMut::map_anon(size)?;
        src.read_exact(&mut map)?;
        Self::from_mapping(map.make_read_only()?)
    }

    fn from_mapping(bytes: Mmap) -> io::Result<Self> {
        let mut remaining = &bytes[..];
        let mut index = Index {
            matrix: crate::matrix::Matrix::read(&mut remaining)?,
            ..Index::default()
        };
        let mut rows = Vec::new();
        let mut pos = bytes.len() - remaining.len();
        let mut last = "";
        let mut last_cost = i32::MIN;
        while let Some(&tag) = bytes.get(pos) {
            if tag == 0 && pos + 1 == bytes.len() {
                index.mapped = Some(Arc::new(Mapped { bytes, rows }));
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
                    let key = field(&bytes, pos + 9)?;
                    let value = field(&bytes, pos + 11 + key.len())?;
                    if key < last || (key == last && cost < last_cost) {
                        return Err(invalid());
                    }
                    if key != last {
                        rows.push(Row {
                            start: pos as u32,
                            values: OnceLock::new(),
                        });
                        index.max_bytes = index.max_bytes.max(key.len());
                        last = key;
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
