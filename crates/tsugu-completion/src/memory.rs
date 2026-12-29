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
        CREATE TABLE IF NOT EXISTS associations(
          scope TEXT, lang TEXT, context TEXT, key TEXT, value TEXT, hits INTEGER NOT NULL,
          PRIMARY KEY(scope,lang,context,key,value)) WITHOUT ROWID;
        CREATE TABLE IF NOT EXISTS spelling(
          scope TEXT, lang TEXT, signature TEXT, key TEXT,
          PRIMARY KEY(scope,lang,signature,key)) WITHOUT ROWID;
        CREATE INDEX IF NOT EXISTS preferred ON memory(scope,lang,key,hits DESC,value);",
        )?;
        Ok(Self(db))
    }
    pub fn apply(&self, r: &Request) -> Result<Option<String>> {
        let args = params![r.scope, r.language];
        match r.op.as_str() {
            "learn" if !r.value.is_empty() && !r.prefix.is_empty() => {
                let tx = self.0.unchecked_transaction()?;
                tx.execute(
                    "INSERT INTO memory VALUES (?,?,?,?,1) ON CONFLICT DO UPDATE SET hits=hits+1",
                    params![r.scope, r.language, r.prefix, r.value],
                )?;
                if !r.context.is_empty() {
                    tx.execute("INSERT INTO associations VALUES (?,?,?,?,?,1) ON CONFLICT DO UPDATE SET hits=hits+1",
                       params![r.scope,r.language,r.context,r.prefix,r.value])?;
                }
                for sign in signatures(&r.prefix) {
                    tx.execute(
                        "INSERT OR IGNORE INTO spelling VALUES (?,?,?,?)",
                        params![r.scope, r.language, sign, r.prefix],
                    )?;
                }
                tx.commit()?;
                Ok(Some(String::new()))
            }
            "reset" => {
                let tx = self.0.unchecked_transaction()?;
                tx.execute("DELETE FROM memory WHERE scope=? AND lang=?", args)?;
                tx.execute("DELETE FROM associations WHERE scope=? AND lang=?", args)?;
                tx.execute("DELETE FROM spelling WHERE scope=? AND lang=?", args)?;
                tx.commit()?;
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
            "export_context" => {
                let mut q=self.0.prepare("SELECT context,key,value,hits FROM associations WHERE scope=? AND lang=? ORDER BY context,key,value")?;
                let mut result = Vec::new();
                for row in q.query_map(args, |row| {
                    Ok((
                        row.get::<_, String>(0)?,
                        row.get::<_, String>(1)?,
                        row.get::<_, String>(2)?,
                        row.get::<_, i64>(3)?,
                    ))
                })? {
                    result.push(row?);
                }
                Ok(serde_json::to_string(&result).ok())
            }
            "complete" | "correct" => {
                if !r.context.is_empty() {
                    if let Some(v)=self.0.query_row("SELECT value FROM associations WHERE scope=? AND lang=? AND context=? AND key=? ORDER BY hits DESC,value LIMIT 1",
                        params![r.scope,r.language,r.context,r.prefix],|row|row.get::<_,String>(0)).optional()?{return Ok(Some(v))}
                }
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
                if r.op == "complete"
                    && r.language == "text"
                    && r.prefix.chars().take(2).count() == 2
                {
                    // Read a bounded range from the primary index. Only offer untyped text.
                    let mut find=self.0.prepare_cached(
                        "SELECT key,value,hits FROM memory WHERE scope=? AND lang=? AND key>=? ORDER BY key LIMIT 32")?;
                    let mut best = None;
                    let mut hits = 0;
                    for row in find.query_map(params![r.scope, r.language, r.prefix], |row| {
                        Ok((
                            row.get::<_, String>(0)?,
                            row.get::<_, String>(1)?,
                            row.get::<_, i64>(2)?,
                        ))
                    })? {
                        let (key, value, n) = row?;
                        let Some(rest) = key.strip_prefix(&r.prefix) else {
                            break;
                        };
                        if n > hits && rest.len() + value.len() <= 4096 {
                            best = Some(format!("{rest}{value}"));
                            hits = n;
                        }
                    }
                    return Ok(best);
                }
                if r.op == "correct" {
                    let mut best = None;
                    let mut find = self.0.prepare_cached(
                        "SELECT m.hits,m.key,m.value FROM spelling AS s
                         JOIN memory AS m USING(scope,lang,key)
                         WHERE s.scope=? AND s.lang=? AND s.signature=?
                         ORDER BY m.hits DESC,m.key,m.value LIMIT 32",
                    )?;
                    for sign in signatures(&r.prefix) {
                        let rows = find.query_map(params![r.scope, r.language, sign], |row| {
                            Ok((
                                row.get::<_, i64>(0)?,
                                row.get::<_, String>(1)?,
                                row.get::<_, String>(2)?,
                            ))
                        })?;
                        for row in rows {
                            let (hits, k, v) = row?;
                            if typo(&r.prefix, &k)
                                && best.as_ref().is_none_or(|(prior, _)| hits > *prior)
                            {
                                best = Some((hits, v));
                            }
                        }
                    }
                    return Ok(best.map(|(_, value)| value));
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

// Deletion signatures keep the candidate search independent of the total history size.
fn signatures(key: &str) -> Vec<String> {
    if !key.is_ascii() || !(3..=48).contains(&key.len()) {
        return vec![];
    }
    let mut out = vec![key.to_owned()];
    for i in 0..key.len() {
        let mut k = key.to_owned();
        k.remove(i);
        out.push(k);
    }
    out
}

#[test]
fn scoped_corrections() {
    let memory = Memory::open(Path::new(":memory:")).unwrap();
    let mut r = Request {
        scope: "one".into(),
        language: "text".into(),
        op: "learn".into(),
        prefix: "nihongo".into(),
        value: "日本語".into(),
        ..Default::default()
    };
    memory.apply(&r).unwrap();
    r.op = "correct".into();
    for k in ["nihongo", "nihogno", "nihong", "niihongo", "nihongu"] {
        r.prefix = k.into();
        assert_eq!(memory.apply(&r).unwrap().as_deref(), Some("日本語"));
    }
    r.prefix = "nikonga".into();
    assert_eq!(memory.apply(&r).unwrap(), None);
    r.prefix = "nihogo".into();
    r.scope = "two".into();
    assert_eq!(memory.apply(&r).unwrap(), None);
    r.scope = "one".into();
    r.op = "reset".into();
    memory.apply(&r).unwrap();
    r.op = "correct".into();
    assert_eq!(memory.apply(&r).unwrap(), None);
}
