use crate::Dictionary;
use std::{
    io::{self, Read, Write},
    sync::Arc,
};

pub(crate) struct Matrix {
    n: usize,
    costs: Vec<i32>,
}

fn invalid() -> io::Error {
    io::ErrorKind::InvalidData.into()
}
fn dimension(n: usize) -> io::Result<usize> {
    if (1..=4096).contains(&n) {
        Ok(n)
    } else {
        Err(invalid())
    }
}

impl Matrix {
    pub(crate) fn get(&self, previous: u16, next: u16) -> Option<i32> {
        let (i, j) = (usize::from(previous), usize::from(next));
        (i < self.n && j < self.n).then(|| self.costs[i * self.n + j])
    }
    pub(crate) fn read(src: &mut impl Read) -> io::Result<Option<Arc<Self>>> {
        let mut header = [0; 5];
        src.read_exact(&mut header)?;
        if &header == b"TSGD\x01" {
            return Ok(None);
        }
        if &header != b"TSGD\x02" {
            return Err(invalid());
        }
        let mut dim = [0; 2];
        src.read_exact(&mut dim)?;
        let n = dimension(usize::from(u16::from_le_bytes(dim)))?;
        let mut costs = Vec::new();
        let mut buf = [0; 8192];
        while costs.len() < n * n {
            let take = buf.len().min((n * n - costs.len()) * 4);
            src.read_exact(&mut buf[..take])?;
            costs.extend(
                buf[..take]
                    .as_chunks::<4>()
                    .0
                    .iter()
                    .map(|b| i32::from_le_bytes(*b)),
            );
        }
        Ok(Some(Arc::new(Self { n, costs })))
    }
    pub(crate) fn write(&self, dst: &mut impl Write) -> io::Result<()> {
        dst.write_all(b"TSGD\x02")?;
        dst.write_all(&(self.n as u16).to_le_bytes())?;
        let mut buf = Vec::with_capacity(8192);
        for chunk in self.costs.chunks(2048) {
            buf.clear();
            buf.extend(chunk.iter().flat_map(|v| v.to_le_bytes()));
            dst.write_all(&buf)?;
        }
        Ok(())
    }
}

impl Dictionary {
    /// Mozc connection_single_column.txt: row is previous right ID, column
    /// is next left ID. Reject incomplete updates before replacing state.
    pub fn import_mozc_connections(&mut self, text: &str) -> io::Result<usize> {
        let mut values = text
            .lines()
            .map(str::trim)
            .filter(|s| !s.is_empty() && !s.starts_with('#'));
        let n = dimension(
            values
                .next()
                .ok_or_else(invalid)?
                .parse()
                .map_err(|_| invalid())?,
        )?;
        let mut costs = Vec::with_capacity(n * n);
        for _ in 0..n * n {
            let value = values
                .next()
                .ok_or_else(invalid)?
                .parse()
                .map_err(|_| invalid())?;
            costs.push(value);
        }
        if values.next().is_some() {
            return Err(invalid());
        }
        costs[0] = 0;
        Arc::make_mut(&mut self.0).matrix = Some(Arc::new(Matrix { n, costs }));
        Ok(n)
    }
}
