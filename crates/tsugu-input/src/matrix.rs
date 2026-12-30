use crate::Dictionary;
use std::{
    io::{self, Read, Write},
    sync::Arc,
};

pub(crate) struct Matrix {
    n: usize,
    costs: Costs,
}

// On disk every connection costs four bytes. The public matrix fits in
// signed 16 bits, but custom dictionaries can use the full signed range.
enum Costs {
    Compact(Vec<i16>),
    Wide(Vec<i32>),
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
        (i < self.n && j < self.n).then(|| self.cost(i * self.n + j))
    }
    fn cost(&self, index: usize) -> i32 {
        match &self.costs {
            Costs::Compact(c) => i32::from(c[index]),
            Costs::Wide(c) => c[index],
        }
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
        let mut costs = Costs::Compact(Vec::with_capacity(n * n));
        let mut buf = [0; 8192];
        for start in (0..n * n).step_by(buf.len() / 4) {
            let take = buf.len().min((n * n - start) * 4);
            src.read_exact(&mut buf[..take])?;
            let values = buf[..take]
                .as_chunks::<4>()
                .0
                .iter()
                .map(|b| i32::from_le_bytes(*b));
            if let Costs::Compact(small) = &mut costs {
                if values.clone().all(|v| i16::try_from(v).is_ok()) {
                    small.extend(values.map(|v| v as i16));
                    continue;
                }
                let mut wide = Vec::with_capacity(n * n);
                wide.extend(small.iter().copied().map(i32::from));
                costs = Costs::Wide(wide);
            }
            if let Costs::Wide(wide) = &mut costs {
                wide.extend(values);
            }
        }
        Ok(Some(Arc::new(Self { n, costs })))
    }
    pub(crate) fn write(&self, dst: &mut impl Write) -> io::Result<()> {
        dst.write_all(b"TSGD\x02")?;
        dst.write_all(&(self.n as u16).to_le_bytes())?;
        let mut buf = Vec::with_capacity(8192);
        for start in (0..self.n * self.n).step_by(2048) {
            buf.clear();
            buf.extend(
                (start..(start + 2048).min(self.n * self.n))
                    .flat_map(|i| self.cost(i).to_le_bytes()),
            );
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
        Arc::make_mut(&mut self.0).matrix = Some(Arc::new(Matrix {
            n,
            costs: Costs::Wide(costs),
        }));
        Ok(n)
    }
}
