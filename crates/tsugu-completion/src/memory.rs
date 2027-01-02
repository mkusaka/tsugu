use crate::Request;
use rusqlite::{params, Connection, OptionalExtension, Result};
use std::path::Path;

const CONTEXT_MATCH: &str = "SELECT value FROM associations
    WHERE scope=? AND lang=? AND context=? AND key=? ORDER BY hits DESC,value LIMIT 1";

// Check each learned key once per signature, before loading any surface.
// Ties use signature order, then key order, then surface order.
const SPELLING_KEYS: &str = "SELECT key FROM spelling
    WHERE scope=? AND lang=? AND signature=? ORDER BY key";
const CORRECTION_CEILING: &str = "SELECT key,hits FROM memory INDEXED BY repeated_text
    WHERE scope=? AND lang='text' AND hits>1 ORDER BY hits DESC,key,value";
const PREFERRED: &str = "SELECT value,hits FROM memory
    WHERE scope=? AND lang=? AND key=? ORDER BY hits DESC,value LIMIT 1";

// Rule out keys sharing just the first letter without overlooking a
// learned single-character key. Each arm uses a short primary index probe.
const POSSIBLE_RESUME: &str = "SELECT 1 FROM memory
    WHERE scope=?1 AND lang='text' AND key>=substr(?2,1,2) AND key<=?2
    UNION ALL SELECT 1 FROM memory
    WHERE scope=?1 AND lang='text' AND key=substr(?2,1,1) LIMIT 1";

// Walk both sides of the learned key and the most frequent phrases.
// Limit each index walk before checking prefixes. Keep forward matches
// first, then resume through the longest matching key. Both directions
// prefer the caller's context via the complete association key. Include
// context-local windows too: a preferred value can be absent from both
// ends of the global window for a key with many alternatives. The reverse
// scan orders by spelling, so probe the top 32 contextual choices for each
// distinct matched key. Only rank values that extend the typed text. Apply
// the range outside the limit to keep even a total miss bounded. If
// none match, seek directly into that context's typed value range.
// Many unrelated keys can separate a learned key from its continuation.
// A hidden prefix is no longer than the shortest key in the full backward
// window. Every intervening key must itself start with that prefix.
// Within that bound, probe the last 96 and first 32 possible
// Unicode key lengths, longest first. This covers the entire prose window.
// Probe the same lengths independently in the caller's context. One
// longer key can fill the global window with another context's values.
// Each successful range probe contributes one key, regardless of how
// many matching continuations it has.
// The BINARY index sorts FF after every valid UTF-8 byte. This exclusive
// bound keeps unrelated values out of the 32 candidates even for one key.
const PREFIX_MATCH: &str = "WITH RECURSIVE popular AS (
    SELECT key,value,hits FROM memory INDEXED BY repeated_text
    WHERE scope=?1 AND lang='text' AND hits>1
    ORDER BY hits DESC,key,value LIMIT 32
), nearby AS (
    SELECT key,value,hits FROM memory
    WHERE scope=?1 AND lang='text' AND key>=?2
    ORDER BY key,value LIMIT 32
), prior AS (
    SELECT key,value,hits FROM memory
    WHERE scope=?1 AND lang='text' AND key>=substr(?2,1,1) AND key<?2
    ORDER BY key DESC,value DESC LIMIT 32
), lengths(n,step) AS (
    SELECT min(length(?2)-1,min(length(key))),1 FROM prior HAVING count(*)=32
    UNION ALL SELECT CASE WHEN step=96 THEN min(32,n-1) ELSE n-1 END,step+1
    FROM lengths WHERE n>1
), resumed AS (
    SELECT m.key,m.value,m.hits FROM lengths CROSS JOIN memory AS m
    WHERE m.scope=?1 AND m.lang='text' AND m.key=substr(?2,1,n)
      AND m.value>substr(?2,n+1) AND m.value<(substr(?2,n+1)||X'FF')
    LIMIT 32
), local_next AS (
    SELECT key,value FROM associations
    WHERE ?3<>'' AND scope=?1 AND lang='text' AND context=?3 AND key>=?2
    ORDER BY key,hits DESC,value LIMIT 32
), local_prior AS (
    SELECT key,value FROM associations
    WHERE ?3<>'' AND scope=?1 AND lang='text' AND context=?3
      AND key>=substr(?2,1,1) AND key<?2
    ORDER BY key DESC,value DESC LIMIT 32
), local_keys AS (
    SELECT key,substr(?2,length(key)+1) AS typed FROM local_prior WHERE instr(?2,key)=1
    UNION SELECT substr(?2,1,n),substr(?2,n+1) FROM lengths
    WHERE ?3<>'' AND EXISTS (
        SELECT 1 FROM associations AS hidden
        WHERE hidden.scope=?1 AND hidden.lang='text' AND hidden.context=?3
          AND hidden.key=substr(?2,1,n)
          AND hidden.value>substr(?2,n+1) AND hidden.value<(substr(?2,n+1)||X'FF')
    )
), local_best AS (
    SELECT k.key,coalesce(
        (SELECT value FROM (
            SELECT value FROM associations AS ranked
            WHERE ranked.scope=?1 AND ranked.lang='text' AND ranked.context=?3 AND ranked.key=k.key
            ORDER BY ranked.hits DESC,ranked.value LIMIT 32)
         WHERE value>k.typed AND value<(k.typed||X'FF') LIMIT 1),
        (SELECT value FROM associations AS matching
         WHERE matching.scope=?1 AND matching.lang='text' AND matching.context=?3 AND matching.key=k.key
           AND matching.value>k.typed AND matching.value<(k.typed||X'FF')
         ORDER BY matching.value LIMIT 1)
    ) AS value FROM local_keys AS k
), candidates AS (
    SELECT * FROM popular UNION ALL SELECT * FROM nearby UNION ALL SELECT * FROM prior
    UNION ALL SELECT * FROM resumed
    UNION ALL SELECT m.key,m.value,m.hits
    FROM (SELECT * FROM local_next UNION ALL SELECT * FROM local_prior UNION ALL SELECT * FROM local_best)
    CROSS JOIN memory AS m USING(key,value)
    WHERE m.scope=?1 AND m.lang='text'
)
SELECT p.key,p.value FROM candidates AS p
LEFT JOIN associations AS a ON a.scope=?1 AND a.lang='text'
    AND a.context=?3 AND a.key=p.key AND a.value=p.value
WHERE instr(?2,p.key)=1 OR instr(p.key,?2)=1
ORDER BY p.key<?2,a.hits DESC,CASE WHEN p.key<?2 THEN p.key END DESC,
         p.hits DESC,p.key,p.value";

pub struct Memory(Connection);
impl Memory {
    pub fn open(path: &Path) -> Result<Self> {
        Self::initialize(Connection::open(path)?)
    }
    fn initialize(db: Connection) -> Result<Self> {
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
        CREATE INDEX IF NOT EXISTS preferred ON memory(scope,lang,key,hits DESC,value);
        CREATE INDEX IF NOT EXISTS repeated_text
          ON memory(scope,hits DESC,key,value) WHERE lang='text' AND hits>1;
        CREATE INDEX IF NOT EXISTS context_preferred
          ON associations(scope,lang,context,key,hits DESC,value);",
        )?;
        Ok(Self(db))
    }
    pub fn apply(&self, r: &Request) -> Result<Option<String>> {
        let args = params![r.scope, r.language];
        match r.op.as_str() {
            "learn" if !r.value.is_empty() && !r.prefix.is_empty() => {
                let tx = self.0.unchecked_transaction()?;
                tx.prepare_cached(
                    "INSERT INTO memory VALUES (?,?,?,?,1) ON CONFLICT DO UPDATE SET hits=hits+1",
                )?
                .execute(params![r.scope, r.language, r.prefix, r.value])?;
                if !r.context.is_empty() {
                    tx.prepare_cached(
                        "INSERT INTO associations VALUES (?,?,?,?,?,1) ON CONFLICT DO UPDATE SET hits=hits+1",
                    )?.execute(params![r.scope,r.language,r.context,r.prefix,r.value])?;
                }
                let signs = signatures(&r.prefix);
                if !signs.is_empty() {
                    // Reuse one statement for up to 49 inserts. Relearning
                    // also repairs missing signatures in older histories.
                    let mut insert =
                        tx.prepare_cached("INSERT OR IGNORE INTO spelling VALUES (?,?,?,?)")?;
                    for sign in signs {
                        insert.execute(params![r.scope, r.language, sign, r.prefix])?;
                    }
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
            "complete" | "preview" | "correct" => {
                // Editor documents have fresh scopes and do not automatically
                // learn. One index probe avoids searching every word on a miss.
                if r.op != "correct"
                    && r.context.is_empty()
                    && !self
                        .0
                        .prepare_cached("SELECT 1 FROM memory WHERE scope=? AND lang=? LIMIT 1")?
                        .exists(args)?
                {
                    return Ok(None);
                }
                // Match a phrase before trying shorter word keys. An
                // accepted word can itself be a different learned key.
                if let Some(value) = self.lookup(r, &r.prefix, true)? {
                    return Ok(Some(value));
                }
                if r.op != "correct" {
                    for (tail, mode) in completion_tails(&r.prefix, r.language == "text") {
                        let candidate = match mode {
                            Probe::Exact => self.exact(r, tail)?,
                            Probe::Resume => self.lookup(r, tail, false)?,
                            Probe::Expand => self.lookup(r, tail, true)?,
                        };
                        if candidate.is_some() {
                            return Ok(candidate);
                        }
                    }
                    return Ok(None);
                }
                // Only ASCII keys of eligible length can have spelling
                // rows. After an exact miss a fresh scope needs one index
                // probe, even when the key has 49 possible signatures.
                if !can_correct(&r.prefix)
                    || !self
                        .0
                        .prepare_cached("SELECT 1 FROM spelling WHERE scope=? AND lang=? LIMIT 1")?
                        .exists(args)?
                {
                    return Ok(None);
                }
                let mut best = None;
                let mut find = self.0.prepare_cached(SPELLING_KEYS)?;
                let mut ranked = self.0.prepare_cached(PREFERRED)?;
                let mut ceiling = None;
                let mut probes = 0;
                let mut consider = |key: &str| -> Result<bool> {
                    probes += 1;
                    let candidate = ranked
                        .query_row(params![r.scope, r.language, key], |row| {
                            Ok((row.get::<_, i64>(1)?, row.get::<_, String>(0)?))
                        })
                        .optional()?;
                    if let Some((hits, value)) = candidate {
                        if best.as_ref().is_none_or(|(prior, _, _)| hits > *prior) {
                            let contextual_key = (!r.context.is_empty()).then(|| key.to_owned());
                            best = Some((hits, value, contextual_key));
                        }
                    }
                    let Some((hits, _, _)) = &best else {
                        return Ok(false);
                    };
                    if probes >= 8 && r.language == "text" && ceiling.is_none() {
                        ceiling = Some(self.correction_ceiling(r)?);
                    }
                    // Probes follow the tie-break order, so a later
                    // candidate must strictly exceed the current score.
                    Ok(ceiling.is_some_and(|limit| *hits >= limit))
                };
                'search: for sign in signatures(&r.prefix) {
                    let rows = find.query_map(params![r.scope, r.language, sign], |row| {
                        row.get::<_, String>(0)
                    })?;
                    for (i, row) in rows.enumerate() {
                        let key = row?;
                        // A hot deletion signature can join thousands of
                        // unrelated keys. Seek only possible edits instead.
                        // For the full signature every longer key is a match.
                        if i == 32 && sign.len() < r.prefix.len() {
                            for alternative in deletion_neighbors(&r.prefix, &sign) {
                                if alternative >= key && consider(&alternative)? {
                                    break 'search;
                                }
                            }
                            break;
                        }
                        if typo(&r.prefix, &key) && consider(&key)? {
                            break 'search;
                        }
                    }
                }
                // Keep the global spelling rank, then resolve the chosen
                // key just like an exact correction. Probe context once.
                match best {
                    Some((_, _, Some(key))) => self.exact(r, &key),
                    Some((_, value, None)) => Ok(Some(value)),
                    None => Ok(None),
                }
            }
            _ => Ok(None),
        }
    }

    // Bound the score of any remaining one-edit match. Stop at the
    // first viable spelling or the last inspected score, even when the
    // following row ties it. Only an exhausted index proves the remaining
    // keys have at most one hit.
    fn correction_ceiling(&self, r: &Request) -> Result<i64> {
        let mut popular = self.0.prepare_cached(CORRECTION_CEILING)?;
        let mut rows = popular.query([&r.scope])?;
        let mut upper = 1;
        for _ in 0..32 {
            let Some(row) = rows.next()? else {
                return Ok(1);
            };
            upper = row.get(1)?;
            if typo(&r.prefix, &row.get::<_, String>(0)?) {
                break;
            }
        }
        Ok(upper)
    }

    /// Resolve a stale conversion preference against the current IME list.
    /// Let the small candidate set drive primary-key lookups. Never scan
    /// the history of a heavily edited or removed dictionary.
    pub fn preferred_in(&self, r: &Request, choices: &[String]) -> Result<Option<String>> {
        if choices.is_empty() {
            return Ok(None);
        }
        let slots = vec!["(?)"; choices.len()].join(",");
        let query = format!(
            "WITH choices(value) AS (VALUES {slots})
             SELECT m.value FROM choices AS c
             CROSS JOIN memory AS m
             LEFT JOIN associations AS a
               ON a.scope=m.scope AND a.lang=m.lang AND a.context=?
               AND a.key=m.key AND a.value=m.value
             WHERE m.scope=? AND m.lang=? AND m.key=? AND m.value=c.value
             ORDER BY a.hits IS NOT NULL DESC,coalesce(a.hits,m.hits) DESC,m.value LIMIT 1"
        );
        let args = choices
            .iter()
            .chain([&r.context, &r.scope, &r.language, &r.prefix]);
        self.0
            .prepare_cached(&query)?
            .query_row(rusqlite::params_from_iter(args), |row| row.get(0))
            .optional()
    }

    fn exact(&self, r: &Request, key: &str) -> Result<Option<String>> {
        if !r.context.is_empty() {
            if let Some(value) = self
                .0
                .prepare_cached(CONTEXT_MATCH)?
                .query_row(params![r.scope, r.language, r.context, key], |row| {
                    row.get::<_, String>(0)
                })
                .optional()?
            {
                return Ok(Some(value));
            }
        }
        self.0
            .prepare_cached(PREFERRED)?
            .query_row(params![r.scope, r.language, key], |row| {
                row.get::<_, String>(0)
            })
            .optional()
    }

    fn lookup(&self, r: &Request, prefix: &str, expand: bool) -> Result<Option<String>> {
        // A middle-of-sentence key must be a complete prefix of this
        // tail. Skip the ranking query if the index contains no such key.
        if !expand
            && !self
                .0
                .prepare_cached(POSSIBLE_RESUME)?
                .exists(params![r.scope, prefix])?
        {
            return Ok(None);
        }
        if let Some(value) = self.exact(r, prefix)? {
            return Ok(Some(value));
        }
        if matches!(r.op.as_str(), "complete" | "preview")
            && r.language == "text"
            && prefix.chars().take(2).count() == 2
        {
            let mut find = self.0.prepare_cached(PREFIX_MATCH)?;
            let mut rows = find.query(params![r.scope, prefix, r.context])?;
            while let Some(row) = rows.next()? {
                let key: String = row.get(0)?;
                let value: String = row.get(1)?;
                if let Some(rest) = key.strip_prefix(prefix) {
                    if expand && rest.len() + value.len() <= 4096 {
                        return Ok(Some(format!("{rest}{value}")));
                    }
                } else if let Some(rest) = prefix
                    .strip_prefix(&key)
                    .and_then(|typed| value.strip_prefix(typed))
                    .filter(|rest| !rest.is_empty() && rest.len() <= 4096)
                {
                    return Ok(Some(rest.to_owned()));
                }
            }
        }
        Ok(None)
    }
}

#[derive(Clone, Copy, Eq, Ord, PartialEq, PartialOrd)]
enum Probe {
    Exact,
    Resume,
    Expand,
}

// A key in the middle of a sentence can continue across the next sentence
// boundary. Try the longest tail first, allowing expansion only at sentence
// starts. The same tail may follow both punctuation and whitespace.
fn completion_tails(prefix: &str, prose: bool) -> Vec<(&str, Probe)> {
    let sentences = if prose { 3 } else { 0 };
    let recent = if prose { 12 } else { 0 };
    // Up to three early word boundaries per anchor, plus its own tail.
    let mut tails = Vec::with_capacity(4 * (1 + sentences) + recent);
    // Indentation before the first word is equivalent to indentation
    // following a newline. Keep the original prefix for code.
    let first = if prose { prefix.trim_start() } else { prefix };
    for anchor in std::iter::once(first).chain(sentence_tails(prefix).take(sentences)) {
        if !anchor.is_empty() && anchor.len() != prefix.len() {
            tails.push((anchor, Probe::Expand));
        }
        let mut key = anchor;
        for _ in 0..3 {
            let Some((_, tail)) = key.split_once(char::is_whitespace) else {
                break;
            };
            key = tail.trim_start();
            if key.is_empty() {
                break;
            }
            tails.push((key, Probe::Exact));
        }
    }
    if prose {
        let words = prefix
            .rmatch_indices(char::is_whitespace)
            .filter_map(|(i, separator)| {
                let tail = &prefix[i + separator.len()..];
                (!tail.is_empty() && !tail.starts_with(char::is_whitespace))
                    .then_some((tail, Probe::Resume))
            });
        tails.extend(words.take(recent));
        tails.sort_unstable_by_key(|(tail, mode)| std::cmp::Reverse((tail.len(), *mode)));
        tails.dedup_by_key(|(tail, _)| tail.len());
    }
    tails
}

// The latest sentence break can be part of an accepted suggestion.
// Enumerate distinct, nonempty tails, newest first. Require whitespace
// after ASCII punctuation to avoid splitting filenames and domains.
fn sentence_tails(prefix: &str) -> impl Iterator<Item = &str> {
    // Track the nearest non-space while scanning backward. Punctuation in
    // a filename and runs of blank lines must not consume the tail budget.
    let mut next = None;
    let mut followed_by_space = false;
    // Remember the point beyond a contiguous run of closing marks.
    // Skip them only when they directly follow terminal punctuation.
    let mut closing = None;
    prefix.char_indices().rev().filter_map(move |(i, ch)| {
        let start = match ch {
            '」' | '』' | '）' | '】' | '］' | '｝' | '〉' | '》' | '”' | '’' | ')' | ']' | '}'
            | '"' | '\'' => {
                closing.get_or_insert((next, followed_by_space));
                None
            }
            '。' | '！' | '？' | '.' | '!' | '?' => {
                let (at, spaced) = closing.take().unwrap_or((next, followed_by_space));
                at.filter(|_| !ch.is_ascii() || spaced)
            }
            _ => {
                closing = None;
                if matches!(ch, '\r' | '\n') {
                    next.take()
                } else {
                    None
                }
            }
        };
        followed_by_space = ch.is_whitespace();
        if !followed_by_space {
            next = Some(i);
        }
        start.map(|at| &prefix[at..])
    })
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

// For a shorter signature the possible single edits are the deletion
// itself, a substitution at the removed byte, or an adjacent swap. Every
// position in a repeated run can produce the same signature (e.g. aaa).
fn deletion_neighbors(raw: &str, sign: &str) -> Vec<String> {
    debug_assert!(raw.is_ascii() && sign.is_ascii() && raw.len() == sign.len() + 1);
    let mut keys = Vec::new();
    if sign.len() >= 3 {
        keys.push(sign.to_owned());
    }
    for (i, original) in raw.bytes().enumerate() {
        if raw[..i] != sign[..i] || raw[i + 1..] != sign[i..] {
            continue;
        }
        for byte in 0..=127 {
            if byte != original {
                let mut key = String::with_capacity(raw.len());
                key.push_str(&sign[..i]);
                key.push(char::from(byte));
                key.push_str(&sign[i..]);
                keys.push(key);
            }
        }
        for j in [i.saturating_sub(1), i + 1] {
            if j <= sign.len() && j != i {
                let mut key = sign.to_owned();
                key.insert(j, char::from(original));
                if key != raw {
                    keys.push(key);
                }
            }
        }
    }
    keys.sort_unstable();
    keys.dedup();
    keys
}

fn can_correct(key: &str) -> bool {
    (3..=48).contains(&key.len()) && key.is_ascii()
}

// Deletion signatures keep the candidate search independent of the total history size.
fn signatures(key: &str) -> Vec<String> {
    if !can_correct(key) {
        return vec![];
    }
    let mut out = vec![key.to_owned()];
    for i in 0..key.len() {
        // Consecutive identical bytes produce the same deletion signature.
        if i > 0 && key.as_bytes()[i] == key.as_bytes()[i - 1] {
            continue;
        }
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

#[test]
fn history_plans_probe_signatures_before_scoped_preferences() {
    let memory = Memory::open(Path::new(":memory:")).unwrap();
    let plan = |query: &str| {
        let mut stmt = memory
            .0
            .prepare(&format!("EXPLAIN QUERY PLAN {query}"))
            .unwrap();
        let params = vec!["fixture"; stmt.parameter_count()];
        let rows = stmt
            .query_map(rusqlite::params_from_iter(params), |row| {
                row.get::<_, String>(3)
            })
            .unwrap();
        rows.collect::<Result<Vec<_>>>().unwrap()
    };
    let ceiling = plan(CORRECTION_CEILING);
    assert!(
        ceiling.iter().any(|s| s.contains("repeated_text")),
        "{ceiling:?}"
    );
    assert!(
        !ceiling.iter().any(|s| s.contains("TEMP B-TREE")),
        "{ceiling:?}"
    );
    let possible = plan(POSSIBLE_RESUME);
    assert_eq!(
        possible
            .iter()
            .filter(|s| s.contains("SEARCH memory ") && s.contains("key"))
            .count(),
        2,
        "{possible:?}"
    );
    let resume = plan(PREFIX_MATCH);
    assert!(
        resume.iter().any(|s| s.contains("repeated_text")),
        "{resume:?}"
    );
    assert!(
        resume
            .iter()
            .any(|s| s.contains("SEARCH memory ") && s.contains("key>? AND key<?")),
        "{resume:?}"
    );
    assert!(
        resume
            .iter()
            .any(|s| s.contains("SEARCH a ") && s.contains("value=?")),
        "{resume:?}"
    );
    assert!(
        resume
            .iter()
            .any(|s| s.contains("SEARCH m ") && s.contains("key=? AND value>? AND value<?")),
        "{resume:?}"
    );
    assert_eq!(
        resume
            .iter()
            .filter(|s| s.contains("SEARCH associations ") && s.contains("context=? AND key>"))
            .count(),
        2,
        "{resume:?}"
    );
    assert!(
        resume
            .iter()
            .any(|s| s.contains("SEARCH ranked ") && s.contains("context_preferred")),
        "{resume:?}"
    );
    assert!(
        resume
            .iter()
            .any(|s| s.contains("SEARCH matching ") && s.contains("key=? AND value>? AND value<?")),
        "{resume:?}"
    );
    assert!(
        resume
            .iter()
            .any(|s| s.contains("SEARCH hidden ") && s.contains("key=? AND value>? AND value<?")),
        "{resume:?}"
    );
    let spelling = plan(SPELLING_KEYS);
    assert!(
        spelling[0].contains("SEARCH spelling ") && spelling[0].contains("signature=?"),
        "{spelling:?}"
    );
    let ranked = plan(PREFERRED);
    assert!(
        ranked[0].contains("preferred") && ranked[0].contains("key=?"),
        "{ranked:?}"
    );
    assert!(
        !spelling
            .iter()
            .chain(&ranked)
            .any(|s| s.contains("TEMP B-TREE")),
        "{spelling:?} {ranked:?}"
    );
    let context = plan(CONTEXT_MATCH);
    assert!(
        context.iter().any(|s| s.contains("context_preferred")),
        "{context:?}"
    );
    assert!(
        !context.iter().any(|s| s.contains("TEMP B-TREE")),
        "{context:?}"
    );
}

#[test]
fn context_index_upgrade_preserves_ranking_and_scope() {
    let old = Memory::open(Path::new(":memory:")).unwrap();
    old.0.execute_batch("DROP INDEX context_preferred").unwrap();
    let mut r = Request {
        scope: "one".into(),
        language: "text".into(),
        op: "learn".into(),
        prefix: "letter".into(),
        ..Default::default()
    };
    for (context, value) in [("work", "B"), ("work", "A"), ("home", "C"), ("home", "C")] {
        r.context = context.into();
        r.value = value.into();
        old.apply(&r).unwrap();
    }
    let memory = Memory::initialize(Memory::initialize(old.0).unwrap().0).unwrap();
    r.op = "complete".into();
    r.context = "work".into();
    assert_eq!(memory.apply(&r).unwrap().as_deref(), Some("A"));
    r.context.clear();
    assert_eq!(memory.apply(&r).unwrap().as_deref(), Some("C"));
    r.op = "correct".into();
    r.prefix = "leter".into();
    assert_eq!(memory.apply(&r).unwrap().as_deref(), Some("C"));
    r.context = "work".into();
    for key in ["letter", "leter", "leztter", "letetr", "letteq"] {
        r.prefix = key.into();
        assert_eq!(memory.apply(&r).unwrap().as_deref(), Some("A"), "{key}");
    }
    r.context = "unseen".into();
    assert_eq!(memory.apply(&r).unwrap().as_deref(), Some("C"));
    r.context = "work".into();
    r.scope = "two".into();
    assert_eq!(memory.apply(&r).unwrap(), None);
    assert_eq!(signatures("aaa"), ["aaa", "aa"]);
}

#[test]
fn repeated_text_outside_lexical_window_survives_upgrade_and_reset() {
    let old = Memory::open(Path::new(":memory:")).unwrap();
    old.0.execute_batch("DROP INDEX repeated_text").unwrap();
    let mut r = Request {
        scope: "one".into(),
        language: "text".into(),
        op: "learn".into(),
        value: "です".into(),
        ..Default::default()
    };
    for i in 0..48 {
        r.prefix = format!("予定{i:02}");
        old.apply(&r).unwrap();
    }
    old.apply(&r).unwrap();
    let memory = Memory::initialize(old.0).unwrap();
    r.prefix = "予定".into();
    r.op = "preview".into();
    assert_eq!(memory.apply(&r).unwrap().as_deref(), Some("47です"));
    r.scope = "two".into();
    assert_eq!(memory.apply(&r).unwrap(), None);
    r.scope = "one".into();
    r.op = "reset".into();
    memory.apply(&r).unwrap();
    r.op = "complete".into();
    assert_eq!(memory.apply(&r).unwrap(), None);
}

#[test]
fn resume_learned_text_after_the_key() {
    let memory = Memory::open(Path::new(":memory:")).unwrap();
    let mut r = Request {
        scope: "editor".into(),
        language: "text".into(),
        op: "learn".into(),
        prefix: "本日のPR".into(),
        ..Default::default()
    };
    for (ctx, text) in [
        ("work", "を確認しました。"),
        ("other", "をcloseします。"),
        ("other", "をcloseします。"),
    ] {
        r.context = ctx.into();
        r.value = text.into();
        memory.apply(&r).unwrap();
    }
    r.op = "preview".into();
    r.context = "work".into();
    r.prefix = "本日".into();
    assert_eq!(
        memory.apply(&r).unwrap().as_deref(),
        Some("のPRを確認しました。")
    );
    r.prefix = "本日のPRを".into();
    assert_eq!(memory.apply(&r).unwrap().as_deref(), Some("確認しました。"));
    r.context.clear();
    assert_eq!(memory.apply(&r).unwrap().as_deref(), Some("closeします。"));
    r.op = "complete".into();
    r.prefix.push_str("確認し");
    assert_eq!(memory.apply(&r).unwrap().as_deref(), Some("ました。"));
    for tail in ["ました。", "ます"] {
        r.prefix = format!("本日のPRを確認し{tail}");
        assert_eq!(memory.apply(&r).unwrap(), None);
    }
    r.prefix = "本日のPRを".into();
    r.scope = "other".into();
    assert_eq!(memory.apply(&r).unwrap(), None);
    r.scope = "editor".into();
    r.language = "kana".into();
    assert_eq!(memory.apply(&r).unwrap(), None);
    r.language = "text".into();
    r.op = "reset".into();
    memory.apply(&r).unwrap();
    r.op = "preview".into();
    assert_eq!(memory.apply(&r).unwrap(), None);
}

#[test]
fn resume_after_sentence_and_paragraph_boundaries() {
    let memory = Memory::open(Path::new(":memory:")).unwrap();
    let mut r = Request {
        scope: "mail".into(),
        language: "text".into(),
        op: "learn".into(),
        ..Request::default()
    };
    for (prefix, value) in [
        ("本日のPR", "を確認しました。"),
        ("Thanks", " for your help."),
        ("前文。本日のPR", "は延期です。"),
    ] {
        r.prefix = prefix.into();
        r.value = value.into();
        memory.apply(&r).unwrap();
    }
    for (prefix, expected) in [
        ("前文。本日のPR", Some("は延期です。")),
        ("初めまして。本日", Some("のPRを確認しました。")),
        ("　 本日", Some("のPRを確認しました。")),
        ("\tTha", Some("nks for your help.")),
        ("「受領しました。」本日", Some("のPRを確認しました。")),
        ("『返信は「はい？」』本日のPRを", Some("確認しました。")),
        ("確認（完了！）本日", Some("のPRを確認しました。")),
        ("“Done.” Tha", Some("nks for your help.")),
        ("He said \"Yes.\" Tha", Some("nks for your help.")),
        ("“Done.”Tha", None),
        ("「引用」本日", None),
        ("引用。 「本日", None),
        ("前文 本日", None),
        ("　 \t", None),
        ("初めまして。本日のPRを", Some("確認しました。")),
        ("返信済み！　Thanks for", Some(" your help.")),
        ("One two three four five. Thanks for", Some(" your help.")),
        (
            "One two three four five\r\n  Tha",
            Some("nks for your help."),
        ),
        ("返信済み！", None),
        ("not.Thanks for", None),
        ("prefix本日のPR", None),
    ] {
        r.prefix = prefix.into();
        r.op = "preview".into();
        assert_eq!(memory.apply(&r).unwrap().as_deref(), expected, "{prefix}");
        r.op = "complete".into();
        assert_eq!(memory.apply(&r).unwrap().as_deref(), expected, "{prefix}");
    }
    r.op = "learn".into();
    r.context = "work".into();
    r.prefix = "Thanks".into();
    r.value = " for reviewing.".into();
    memory.apply(&r).unwrap();
    r.op = "preview".into();
    r.prefix = "Done. Thanks".into();
    assert_eq!(
        memory.apply(&r).unwrap().as_deref(),
        Some(" for reviewing.")
    );
    r.scope = "other".into();
    assert_eq!(memory.apply(&r).unwrap(), None);
}

#[test]
fn resume_popular_phrase_beyond_the_backward_window() {
    let memory = Memory::open(Path::new(":memory:")).unwrap();
    let mut r = Request {
        scope: "mail".into(),
        language: "text".into(),
        op: "learn".into(),
        prefix: "予定".into(),
        value: "来週です".into(),
        ..Request::default()
    };
    for _ in 0..2 {
        memory.apply(&r).unwrap();
    }
    for i in 0..48 {
        r.prefix = format!("予定{i}");
        memory.apply(&r).unwrap();
    }
    r.prefix = "予定来".into();
    r.op = "complete".into();
    assert_eq!(memory.apply(&r).unwrap().as_deref(), Some("週です"));
}

#[test]
fn resume_across_sentence_breaks_in_the_learned_value() {
    let memory = Memory::open(Path::new(":memory:")).unwrap();
    let mut r = Request {
        scope: "mail".into(),
        language: "text".into(),
        ..Request::default()
    };
    for (before, key, value) in [
        (
            "前文です。",
            "PRを確認",
            "しました。テストが完了したのでmergeできます。",
        ),
        ("前文です。", "本日の定例", "は午後です。資料を共有します。"),
        (
            "前文です。",
            "確認対象",
            "v1.2.3.4.5.6.7.8.9を検証済みです。",
        ),
        (
            "前文です。",
            "連絡",
            "は共有済みです。\r\n\r\n\r\n\r\n\r\n次回も宜しく。",
        ),
        (
            "This belongs to the preceding sentence. ",
            "Thanks",
            " for the example. I will test the sample and reply.",
        ),
    ] {
        r.op = "learn".into();
        r.prefix = key.into();
        r.value = value.into();
        memory.apply(&r).unwrap();
        for prior in ["", before] {
            for (i, _) in value.char_indices() {
                r.prefix = format!("{prior}{key}{}", &value[..i]);
                for op in ["preview", "complete"] {
                    r.op = op.into();
                    assert_eq!(
                        memory.apply(&r).unwrap().as_deref(),
                        Some(&value[i..]),
                        "{key} at {i}"
                    );
                }
            }
        }
    }
}

#[test]
fn a_shorter_learned_key_does_not_interrupt_an_active_phrase() {
    let memory = Memory::open(Path::new(":memory:")).unwrap();
    let mut r = Request {
        scope: "test".into(),
        language: "text".into(),
        ..Request::default()
    };
    for (key, continuation, word, other) in [
        ("Thanks", " for the review.", "for", " example"),
        ("The build", " is green.", "is", " available"),
        ("進捗", " は良好です。", "は", "確認中です。"),
    ] {
        r.op = "learn".into();
        for (prefix, value) in [(key, continuation), (word, other)] {
            r.prefix = prefix.into();
            r.value = value.into();
            memory.apply(&r).unwrap();
        }
        for op in ["preview", "complete"] {
            r.op = op.into();
            for prior in ["", "Done. "] {
                r.prefix = format!("{prior}{key} {word}");
                let expected = &continuation[1 + word.len()..];
                assert_eq!(memory.apply(&r).unwrap().as_deref(), Some(expected));
            }
            r.prefix = format!("unrelated {word}");
            assert_eq!(memory.apply(&r).unwrap().as_deref(), Some(other));
        }
    }
}

#[test]
fn a_new_sentence_cannot_steal_a_matching_learned_continuation() {
    let memory = Memory::open(Path::new(":memory:")).unwrap();
    let mut r = Request {
        scope: "mail".into(),
        language: "text".into(),
        ..Request::default()
    };
    for (prior, key, continuation, competing, other) in [
        (
            "前文。",
            "確認済み",
            "です。次のPRを見ます。",
            "次のPR",
            "は保留です。",
        ),
        (
            "Other. ",
            "Thanks",
            " for the review. I will merge it.",
            "I will",
            " call later.",
        ),
        (
            "Please note this ",
            "Thanks",
            " for the review. I will merge it.",
            "I will",
            " call later.",
        ),
        (
            "Other. ",
            "Details",
            " below.\n\nStatus pending.",
            "Status",
            " complete.",
        ),
    ] {
        r.op = "learn".into();
        for (prefix, value) in [(key, continuation), (competing, other)] {
            r.prefix = prefix.into();
            r.value = value.into();
            memory.apply(&r).unwrap();
        }
        let (before, after) = continuation.split_once(competing).unwrap();
        for op in ["preview", "complete"] {
            r.op = op.into();
            for i in competing
                .char_indices()
                .map(|(i, _)| i)
                .chain([competing.len()])
            {
                r.prefix = format!("{prior}{key}{before}{}", &competing[..i]);
                assert_eq!(
                    memory.apply(&r).unwrap(),
                    Some(format!("{}{after}", &competing[i..])),
                    "{:?}",
                    r.prefix
                );
            }
            r.prefix = format!("{prior}{competing}");
            assert_eq!(memory.apply(&r).unwrap().as_deref(), Some(other));
        }
    }
}

#[test]
fn late_phrase_keys_survive_long_preambles_and_partial_acceptance() {
    let memory = Memory::open(Path::new(":memory:")).unwrap();
    let mut r = Request {
        scope: "mail".into(),
        language: "text".into(),
        ..Request::default()
    };
    for (before, key, value) in [
        (
            "Please remember to check the latest ",
            "PR link",
            " before sending it to the whole team.",
        ),
        (
            "Please make sure to check today’s　",
            "PR状況",
            "は進行中です。",
        ),
        ("最初の段落に置く ", "次", "の議題に移ります。"),
        (
            "Another draft needs your signoff\t ",
            "Thanks",
            " for reviewing.",
        ),
    ] {
        r.op = "learn".into();
        r.prefix = key.into();
        r.value = value.into();
        memory.apply(&r).unwrap();
        for op in ["preview", "complete"] {
            r.op = op.into();
            for (i, _) in value.char_indices() {
                r.prefix = format!("{before}{key}{}", &value[..i]);
                assert_eq!(
                    memory.apply(&r).unwrap().as_deref(),
                    Some(&value[i..]),
                    "{}",
                    r.prefix
                );
            }
            r.prefix = format!("{before}{key}{value}");
            assert_eq!(memory.apply(&r).unwrap(), None);
            r.prefix = format!("{before}{key}");
            r.scope = "other".into();
            assert_eq!(memory.apply(&r).unwrap(), None);
            r.scope = "mail".into();
        }
    }
}

#[test]
fn resume_once_learned_text_hidden_by_unrelated_neighbors() {
    let memory = Memory::open(Path::new(":memory:")).unwrap();
    let mut r = Request {
        scope: "mail".into(),
        language: "text".into(),
        ..Default::default()
    };
    for (key, typed, rest) in [("予定", "来", "週です"), ("send", " s", "tatus")] {
        r.op = "learn".into();
        r.prefix = key.into();
        r.value = format!("{typed}{rest}");
        memory.apply(&r).unwrap();
        for i in 0..64 {
            r.prefix = format!("{key} {i:02}");
            r.value = "unrelated".into();
            memory.apply(&r).unwrap();
        }
        r.prefix = format!("{key}{typed}");
        for op in ["preview", "complete"] {
            r.op = op.into();
            assert_eq!(memory.apply(&r).unwrap().as_deref(), Some(rest));
        }
    }
}

#[test]
fn unrelated_values_of_a_longer_key_cannot_hide_a_learned_phrase() {
    let memory = Memory::open(Path::new(":memory:")).unwrap();
    let mut r = Request {
        scope: "mail".into(),
        language: "text".into(),
        ..Default::default()
    };
    for key in ["進捗".to_owned(), "朝".repeat(40), "z".repeat(512)] {
        r.op = "learn".into();
        r.prefix = key.clone();
        r.value = "報告です".into();
        memory.apply(&r).unwrap();
        r.prefix.push('報');
        for i in 0..64 {
            r.value = format!("完了{i}");
            memory.apply(&r).unwrap();
        }
        r.prefix.push('告');
        r.op = "preview".into();
        assert_eq!(memory.apply(&r).unwrap().as_deref(), Some("です"));
    }
}

#[test]
fn resume_long_key_after_many_accepted_characters() {
    let memory = Memory::open(Path::new(":memory:")).unwrap();
    let key = "request ".repeat(6);
    let typed = "set ".repeat(36);
    let mut r = Request {
        op: "learn".into(),
        scope: "mail".into(),
        language: "text".into(),
        prefix: key.clone(),
        value: format!("{typed}finished"),
        ..Default::default()
    };
    memory.apply(&r).unwrap();
    for i in 0..48 {
        r.prefix = format!("{key}{i}");
        r.value = "another value".to_owned();
        memory.apply(&r).unwrap();
    }
    r.prefix = format!("{key}{typed}");
    r.op = "complete".into();
    assert_eq!(memory.apply(&r).unwrap().as_deref(), Some("finished"));
}

#[test]
fn partial_acceptance_keeps_context_among_many_alternative_values() {
    let memory = Memory::open(Path::new(":memory:")).unwrap();
    let mut r = Request {
        scope: "mail".into(),
        language: "text".into(),
        op: "learn".into(),
        prefix: "Thanks".into(),
        ..Default::default()
    };
    for i in 0..100 {
        r.context = if i == 49 { "target" } else { "other" }.into();
        r.value = format!(" for report {i:03}.");
        memory.apply(&r).unwrap();
    }
    r.context = "target".into();
    let phrase = "Thanks for report 049.";
    for op in ["preview", "complete"] {
        r.op = op.into();
        for i in 2..phrase.len() {
            r.prefix = phrase[..i].into();
            assert_eq!(memory.apply(&r).unwrap().as_deref(), Some(&phrase[i..]));
        }
    }
    r.context.clear();
    r.prefix = "Thanks for".into();
    assert_eq!(memory.apply(&r).unwrap().as_deref(), Some(" report 000."));

    // Unrelated values dominate both ends of the context's lexical
    // window and all of its most frequent choices.
    r.context = "target".into();
    r.op = "learn".into();
    r.prefix = "Thanks".into();
    for i in 0..40 {
        for word in ["elsewhere", "outside"] {
            r.value = format!(" {word} {i:03}.");
            memory.apply(&r).unwrap();
            memory.apply(&r).unwrap();
        }
    }
    for op in ["preview", "complete"] {
        r.op = op.into();
        r.prefix = "Thanks for".into();
        assert_eq!(memory.apply(&r).unwrap().as_deref(), Some(" report 049."));
        r.prefix = "Thanks nowhere".into();
        assert_eq!(memory.apply(&r).unwrap(), None);
    }
}

#[test]
fn partial_acceptance_keeps_frequent_choice_within_a_dense_context() {
    let memory = Memory::open(Path::new(":memory:")).unwrap();
    let mut r = Request {
        scope: "mail".into(),
        language: "text".into(),
        op: "learn".into(),
        context: "target".into(),
        prefix: "Thanks".into(),
        ..Default::default()
    };
    for i in 0..100 {
        r.value = format!(" for report {i:03}.");
        memory.apply(&r).unwrap();
    }
    r.value = " for report 049.".into();
    memory.apply(&r).unwrap();

    // Fill the global popularity window in another context.
    r.context = "unrelated".into();
    r.value = " other".into();
    for i in 0..40 {
        r.prefix = format!("Other{i}");
        for _ in 0..3 {
            memory.apply(&r).unwrap();
        }
    }
    r.context = "target".into();
    r.op = "preview".into();
    r.prefix = "Thanks for".into();
    assert_eq!(memory.apply(&r).unwrap().as_deref(), Some(" report 049."));

    // Push the learned key out of both backward windows. The first
    // 32 matching values in lexical order omit the preferred one.
    r.op = "learn".into();
    for i in 0..40 {
        r.prefix = format!("Thanks a{i:02}");
        r.value = " unrelated".into();
        memory.apply(&r).unwrap();
    }
    r.prefix = "Thanks for".into();
    for op in ["preview", "complete"] {
        r.op = op.into();
        assert_eq!(memory.apply(&r).unwrap().as_deref(), Some(" report 049."));
    }

    // A longer key from another context can consume the entire
    // global value window before it reaches the shorter work phrase.
    r.context = "other".into();
    r.op = "learn".into();
    r.prefix = "Thanks f".into();
    for i in 0..40 {
        r.value = format!("or task {i:02}.");
        memory.apply(&r).unwrap();
    }
    r.prefix = "Thanks for".into();
    for op in ["preview", "complete"] {
        r.op = op.into();
        r.context.clear();
        assert_eq!(memory.apply(&r).unwrap().as_deref(), Some(" task 00."));
        r.context = "target".into();
        assert_eq!(memory.apply(&r).unwrap().as_deref(), Some(" report 049."));
    }

    // A more popular phrase cannot continue the already typed " for".
    r.op = "learn".into();
    r.prefix = "Thanks".into();
    r.value = " again.".into();
    for _ in 0..3 {
        memory.apply(&r).unwrap();
    }
    for op in ["complete", "preview"] {
        r.op = op.into();
        r.prefix = "Thanks".into();
        assert_eq!(memory.apply(&r).unwrap().as_deref(), Some(" again."));
        r.prefix = "Thanks for".into();
        assert_eq!(memory.apply(&r).unwrap().as_deref(), Some(" report 049."));
    }
}

#[test]
fn spelling_window_counts_learned_keys_across_restarts() {
    let path = std::env::temp_dir().join(format!("tsugu-spelling-{}.sqlite", std::process::id()));
    let mut r = Request {
        scope: "one".into(),
        language: "text".into(),
        ..Default::default()
    };
    let probe = |db: &Memory, r: &mut Request| {
        r.op = "correct".into();
        r.prefix = "abcd".into();
        db.apply(r).unwrap()
    };
    {
        let db = Memory::open(&path).unwrap();
        r.op = "learn".into();
        r.prefix = "azcd".into();
        r.value = "target".into();
        db.apply(&r).unwrap();
        // All three keys share the deletion signature "acd". Only azcd
        // is one edit away. Distinct values for acdx must not crowd it out.
        r.prefix = "acdx".into();
        for n in 0..31 {
            r.value = format!("other-{n}");
            db.apply(&r).unwrap();
        }
        assert_eq!(probe(&db, &mut r).as_deref(), Some("target"));
        r.op = "learn".into();
        r.prefix = "acdx".into();
        r.value = "other-31".into();
        db.apply(&r).unwrap();
    }
    let db = Memory::open(&path).unwrap();
    let restored = probe(&db, &mut r);
    // More than 32 different nonmatching keys can also share the signature.
    r.op = "learn".into();
    for ch in ('a'..='z').chain('0'..='9') {
        r.prefix = format!("acd{ch}");
        db.apply(&r).unwrap();
    }
    assert_eq!(probe(&db, &mut r).as_deref(), Some("target"));
    r.scope = "other".into();
    assert_eq!(probe(&db, &mut r), None);
    r.scope = "one".into();
    r.op = "reset".into();
    db.apply(&r).unwrap();
    assert_eq!(probe(&db, &mut r), None);
    drop(db);
    std::fs::remove_file(path).unwrap();
    assert_eq!(restored.as_deref(), Some("target"));
}

#[test]
fn correction_ties_keep_signature_then_key_then_value_order() {
    let db = Memory::open(Path::new(":memory:")).unwrap();
    let request = Request {
        scope: "one".into(),
        language: "text".into(),
        op: "correct".into(),
        prefix: "abcd".into(),
        ..Default::default()
    };
    let learn = |key: &str, value: &str| {
        db.apply(&Request {
            op: "learn".into(),
            prefix: key.into(),
            value: value.into(),
            ..request.clone()
        })
        .unwrap();
    };
    for (key, value) in [
        ("aacd", "earlier key"),
        ("zbcd", "Z"),
        ("ybcd", "B"),
        ("ybcd", "A"),
    ] {
        learn(key, value);
    }
    assert_eq!(db.apply(&request).unwrap().as_deref(), Some("A"));
    for ch in ('a'..='z').chain('0'..='9') {
        learn(&format!("bcd{ch}"), "unrelated");
    }
    assert_eq!(db.apply(&request).unwrap().as_deref(), Some("A"));
    learn("zabcd", "insertion");
    assert_eq!(db.apply(&request).unwrap().as_deref(), Some("insertion"));
    learn("aacd", "earlier key");
    assert_eq!(db.apply(&request).unwrap().as_deref(), Some("earlier key"));
}

#[test]
fn dense_deletion_probes_cover_runs_and_adjacent_swaps() {
    assert!(!deletion_neighbors("abc", "bc").iter().any(|s| s == "bc"));
    for raw in ["abba", "abca", "aaaa", "abcd"] {
        for sign in signatures(raw).into_iter().skip(1) {
            let actual = deletion_neighbors(raw, &sign);
            assert!(actual.windows(2).all(|pair| pair[0] < pair[1]));
            assert!(actual.iter().all(|k| typo(raw, k)));
            assert!(actual.contains(&sign));
            for i in 0..=sign.len() {
                for c in 'a'..='z' {
                    let mut key = sign.clone();
                    key.insert(i, c);
                    assert_eq!(actual.contains(&key), typo(raw, &key), "{raw} {sign} {key}");
                }
            }
        }
    }
}

#[test]
fn dense_correction_matches_exhaustive_search_across_the_score_boundary() {
    let db = Memory::open(Path::new(":memory:")).unwrap();
    let req = Request {
        op: "correct".into(),
        prefix: "abcd".into(),
        scope: "fixture".into(),
        language: "text".into(),
        ..Default::default()
    };
    let learn = |key: &str, hits: i32| {
        let r = Request {
            op: "learn".into(),
            prefix: key.into(),
            value: key.into(),
            ..req.clone()
        };
        for _ in 0..hits {
            db.apply(&r).unwrap();
        }
    };
    // All eligible spellings here share the full signature, so exhaustive
    // ranking only needs descending hits then ascending key.
    let check = || {
        let mut all =
            db.0.prepare("SELECT key FROM memory ORDER BY hits DESC,key")
                .unwrap();
        let expected = all
            .query_map([], |row| row.get::<_, String>(0))
            .unwrap()
            .map(Result::unwrap)
            .find(|key| typo(&req.prefix, key));
        assert_eq!(db.apply(&req).unwrap(), expected);
    };
    for byte in b'a'..=b'y' {
        learn(&format!("{}abcd", char::from(byte)), 1);
    }
    check();
    for i in 0..31 {
        learn(&format!("other{i:02}"), 3);
    }
    check();
    learn("zabcd", 3); // viable key at row 32
    check();
    learn("other31", 3); // row 33 ties all previous rows
    check();
    learn("other32", 4); // row 34 below the first score
    check();
    learn("xabcd", 2); // lexical winner among equal scores
    check();
}

#[test]
fn repeated_learning_repairs_missing_signatures_and_rolls_back_on_failure() {
    let db = Memory::open(Path::new(":memory:")).unwrap();
    let req = Request {
        op: "learn".into(),
        prefix: "abcd".into(),
        value: "term".into(),
        context: "work".into(),
        scope: "fixture".into(),
        language: "text".into(),
        ..Default::default()
    };
    db.apply(&req).unwrap();
    db.0.execute_batch(
        "DELETE FROM spelling WHERE signature IN ('abcd','bcd');
         CREATE TRIGGER interrupt BEFORE INSERT ON spelling WHEN NEW.signature='bcd'
         BEGIN SELECT RAISE(ABORT, 'interrupted'); END;",
    )
    .unwrap();
    let state = || {
        db.0.query_row(
            "SELECT (SELECT hits FROM memory), (SELECT hits FROM associations),
                    (SELECT count(*) FROM spelling)",
            [],
            |row| {
                Ok((
                    row.get::<_, i64>(0)?,
                    row.get::<_, i64>(1)?,
                    row.get::<_, i64>(2)?,
                ))
            },
        )
        .unwrap()
    };
    assert!(db.apply(&req).is_err());
    assert_eq!(state(), (1, 1, 3));
    db.0.execute_batch("DROP TRIGGER interrupt").unwrap();
    db.apply(&req).unwrap();
    assert_eq!(state(), (2, 2, 5));
    let typo = Request {
        op: "correct".into(),
        prefix: "bcd".into(),
        ..req
    };
    assert_eq!(db.apply(&typo).unwrap().as_deref(), Some("term"));
}
