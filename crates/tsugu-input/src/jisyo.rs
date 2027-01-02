//! SKK text interchange. Never evaluate dictionary code.
use crate::Dictionary;
use std::{
    borrow::Cow,
    collections::{BTreeMap, HashSet},
    sync::Arc,
};

#[derive(Clone, Default)]
pub(crate) struct Notes {
    annotations: BTreeMap<String, String>,
    groups: Vec<Group>,
}

#[derive(Clone, PartialEq)]
struct Group {
    suffix: String,
    entries: Vec<(String, Option<String>)>,
}

// Only accept the single quoted literal emitted by skk-quote-char.
// Reject nested forms, multiple arguments and unknown escapes.
fn literal(field: &str) -> Option<Cow<'_, str>> {
    if !field.starts_with('(') {
        return Some(Cow::Borrowed(field));
    }
    let body = field.strip_prefix("(concat \"")?.strip_suffix("\")")?;
    let mut chars = body.chars();
    let mut out = String::new();
    while let Some(c) = chars.next() {
        match c {
            '"' => return None,
            '\\' => out.push(match chars.next()? {
                '0' => match (chars.next()?, chars.next()?) {
                    ('5', '7') => '/',
                    ('7', '3') => ';',
                    _ => return None,
                },
                'n' => '\n',
                'r' => '\r',
                c @ ('"' | '\\') => c,
                _ => return None,
            }),
            _ => out.push(c),
        }
    }
    Some(Cow::Owned(out))
}

fn field(out: &mut String, value: &str) {
    if !value.starts_with(['[', '(', ']']) && !value.contains([';', '/', '\r', '\n']) {
        out.push_str(value);
        return;
    }
    out.push_str("(concat \"");
    for c in value.chars() {
        match c {
            '/' => out.push_str("\\057"),
            ';' => out.push_str("\\073"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            _ => out.push(c),
        }
    }
    out.push_str("\")");
}

fn entry(out: &mut String, surface: &str, annotation: Option<&String>) {
    field(out, surface);
    if let Some(note) = annotation {
        out.push(';');
        field(out, note);
    }
    out.push('/');
}

impl Notes {
    pub(crate) fn write(&self, out: &mut String, surface: &str) {
        entry(out, surface, self.annotations.get(surface));
    }

    pub(crate) fn write_groups(
        &self,
        out: &mut String,
        preferred: Option<&BTreeMap<String, String>>,
    ) {
        // Lookup gives explicit registrations priority over imported groups.
        // Encode them first so a fresh SKK dictionary sees the same order.
        if let Some(preferred) = preferred {
            for (suffix, stem) in preferred {
                out.push('[');
                field(out, suffix);
                out.push('/');
                entry(out, stem, None);
                out.push_str("]/");
            }
        }
        for group in &self.groups {
            // A previously exported preference may now also be in the overlay.
            if let [(word, None)] = group.entries.as_slice() {
                if preferred.and_then(|p| p.get(&group.suffix)) == Some(word) {
                    continue;
                }
            }
            out.push('[');
            field(out, &group.suffix);
            out.push('/');
            for (surface, note) in &group.entries {
                entry(out, surface, note.as_ref());
            }
            out.push_str("]/");
        }
    }
}

impl Dictionary {
    /// Import UTF-8 SKK-JISYO. Annotations are metadata, never part of a commit.
    pub fn import_skk(&mut self, text: &str) -> usize {
        let mut count = 0;
        for line in text.lines() {
            let Some((key, values)) = line.split_once(char::is_whitespace) else {
                continue;
            };
            let Some(values) = values.trim().strip_prefix('/') else {
                continue;
            };
            if key.is_empty() || key.starts_with(';') {
                continue;
            }
            let mut group: Option<Group> = None;
            let mut annotations = Vec::new();
            let mut groups = Vec::new();
            for (i, part) in values.split('/').enumerate() {
                if let Some(suffix) = part.strip_prefix('[') {
                    group = Some(Group {
                        suffix: literal(suffix)
                            .unwrap_or(Cow::Borrowed(suffix))
                            .into_owned(),
                        entries: Vec::new(),
                    });
                    continue;
                }
                if part == "]" && group.is_some() {
                    let done = group.take().unwrap();
                    if !done.suffix.is_empty() && !done.entries.is_empty() {
                        groups.push(done);
                    }
                    continue;
                }
                let (word, note) = part
                    .split_once(';')
                    .map_or((part, None), |(w, n)| (w, Some(n)));
                let Some(surface) = literal(word).filter(|s| !s.is_empty()) else {
                    continue;
                };
                let note = note.map(|n| literal(n).unwrap_or(Cow::Borrowed(n)).into_owned());
                if let Some(g) = &mut group {
                    g.entries.push((surface.into_owned(), note));
                } else {
                    self.insert(key, &surface, 1000 + i.min(999) as i32);
                    count += 1;
                    if let Some(note) = note {
                        annotations.push((surface.into_owned(), note));
                    }
                }
            }
            if !annotations.is_empty() || !groups.is_empty() {
                let index = Arc::make_mut(&mut self.0);
                let meta = Arc::make_mut(&mut index.jisyo)
                    .entry(key.into())
                    .or_default();
                meta.annotations.extend(annotations);
                // Overlay replay must not append the same conditional
                // group again. Keep distinct groups for the same suffix.
                for group in groups {
                    if !meta.groups.contains(&group) {
                        meta.groups.push(group);
                    }
                }
            }
        }
        count
    }

    // Keep explicit preferences separate from a potentially large shared
    // annotation table. Only the matching okuri overrides dictionary order.
    pub(crate) fn prefer_okuri(&mut self, key: &str, suffix: &str, word: &str) {
        let index = Arc::make_mut(&mut self.0);
        Arc::make_mut(&mut index.okuri)
            .entry(key.into())
            .or_default()
            .insert(suffix.into(), word.into());
    }

    pub(crate) fn skk_candidates(&self, key: &str, suffix: &str) -> Vec<String> {
        let mut candidates = Vec::new();
        let mut seen = HashSet::new();
        if let Some(preferred) = self.0.okuri.get(key).and_then(|group| group.get(suffix)) {
            seen.insert(preferred.as_str());
            candidates.push(preferred.clone());
        }
        if let Some(notes) = self.0.jisyo.get(key) {
            for group in &notes.groups {
                if group.suffix == suffix {
                    for (word, _) in &group.entries {
                        if seen.insert(word.as_str()) {
                            candidates.push(word.clone());
                        }
                    }
                }
            }
        }
        for word in self.exact(key) {
            if seen.insert(word.surface.as_str()) {
                candidates.push(word.surface.clone());
            }
        }
        candidates
    }
}
