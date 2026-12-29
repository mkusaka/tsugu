use crate::Request;
use rusqlite::{params, Connection, OptionalExtension, Result};
use std::path::Path;

pub struct Memory(Connection);
impl Memory {
    pub fn open(path: &Path) -> Result<Self> {
        let db = Connection::open(path)?;
        db.execute_batch(
            "PRAGMA secure_delete=ON;
        CREATE TABLE IF NOT EXISTS memory(
          scope TEXT, lang TEXT, key TEXT, value TEXT, hits INTEGER NOT NULL,
          PRIMARY KEY(scope,lang,key,value)) WITHOUT ROWID;
        CREATE INDEX IF NOT EXISTS preferred ON memory(scope,lang,key,hits DESC,value);",
        )?;
        Ok(Self(db))
    }
    pub fn apply(&self, r: &Request) -> Result<Option<String>> {
        let args = params![r.scope, r.language];
        match r.op.as_str() {
            "learn" if !r.value.is_empty() && !r.prefix.is_empty() => {
                self.0.execute(
                    "INSERT INTO memory VALUES (?,?,?,?,1) ON CONFLICT DO UPDATE SET hits=hits+1",
                    params![r.scope, r.language, r.prefix, r.value],
                )?;
                Ok(Some(String::new()))
            }
            "reset" => {
                self.0
                    .execute("DELETE FROM memory WHERE scope=? AND lang=?", args)?;
                Ok(Some(String::new()))
            }
            "export" => {
                let mut q = self.0.prepare(
                    "SELECT key,value,hits FROM memory WHERE scope=? AND lang=? ORDER BY key,value",
                )?;
                let mut result = Vec::new();
                for row in q.query_map(args, |row| {
                    Ok((
                        row.get::<_, String>(0)?,
                        row.get::<_, String>(1)?,
                        row.get::<_, i64>(2)?,
                    ))
                })? {
                    result.push(row?);
                }
                Ok(serde_json::to_string(&result).ok())
            }
            "complete" | "correct" => {
                let mut q=self.0.prepare_cached("SELECT value FROM memory WHERE scope=? AND lang=? AND key=? ORDER BY hits DESC,value LIMIT 1")?;
                let mut key = r.prefix.as_str();
                for _ in 0..4 {
                    if let Some(v) = q
                        .query_row(params![r.scope, r.language, key], |row| {
                            row.get::<_, String>(0)
                        })
                        .optional()?
                    {
                        return Ok(Some(v));
                    }
                    if r.op == "correct" {
                        break;
                    }
                    if let Some((_, tail)) = key.split_once(char::is_whitespace) {
                        key = tail.trim_start()
                    } else {
                        break;
                    }
                }
                Ok(None)
            }
            _ => Ok(None),
        }
    }
}

/// Find a single deletion, insertion, substitution or adjacent transposition.
pub fn typo(a: &str, b: &str) -> bool {
    if !a.is_ascii() || !b.is_ascii() || a.len().abs_diff(b.len()) > 1 {
        return false;
    }
    let (a, b) = if a.len() > b.len() {
        (b.as_bytes(), a.as_bytes())
    } else {
        (a.as_bytes(), b.as_bytes())
    };
    let i = a.iter().zip(b).take_while(|(x, y)| x == y).count();
    if a.len() < b.len() {
        return a[i..] == b[i + 1..];
    }
    i < a.len()
        && (a[i + 1..] == b[i + 1..]
            || (i + 1 < a.len()
                && a[i] == b[i + 1]
                && a[i + 1] == b[i]
                && a[i + 2..] == b[i + 2..]))
}
