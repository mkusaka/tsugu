//! Reverse lookup for short selections. Keep the ordinary exact lookup cheap
//! and borrow encoded records for mapped dictionary lookups.
use crate::Dictionary;
use std::collections::HashMap;
use unicode_segmentation::UnicodeSegmentation;

pub(super) fn kanji(c: char) -> bool {
    // An uncovered iteration mark or compatibility ideograph must not
    // make a cheaper partial match (時 in 時々, 山 in 山﨑) look complete.
    matches!(c, '々' | '\u{f900}'..='\u{faff}' | '㐀'..='䶿' | '一'..='鿿' | '𠀀'..='𲎯')
}

pub(super) fn kana_reading(text: &str) -> Option<String> {
    let katakana = |c: char| ('ァ'..='ヶ').contains(&c);
    if !text.contains(katakana) || text.encode_utf16().count() > 128 {
        return None;
    }
    Some(
        text.chars()
            .map(|c| {
                if katakana(c) {
                    char::from_u32(c as u32 - 0x60).unwrap()
                } else {
                    c
                }
            })
            .collect(),
    )
}

struct Term<'a> {
    prefix: usize,
    // Entry-aware and lexical minima share a single reverse-index visit.
    best: [Option<(i64, &'a str, bool)>; 2],
}

impl Dictionary {
    pub(super) fn selection_readings<'a>(
        &'a self,
        text: &str,
    ) -> (String, Option<String>, Option<String>) {
        if let Some(reading) = self.reading_for(text) {
            return (reading, None, None);
        }
        if text.encode_utf16().count() > 128 {
            return (text.into(), None, None);
        }
        let bounds: Vec<_> = text
            .grapheme_indices(true)
            .map(|(i, _)| i)
            .chain([text.len()])
            .collect();
        if bounds.len() <= 2 {
            return (text.into(), None, None);
        }
        // The third UTF-8 byte of any supported kanji or kana is
        // a continuation byte. Its low six bits narrow the search.
        // Check every full surface before recording a term.
        let bucket = |bytes: &[u8]| usize::from(bytes[2] & 63);
        let mut suffixes: [Vec<_>; 64] = std::array::from_fn(|_| Vec::new());
        let mut terms = HashMap::new();
        let mut starts = Vec::new();
        for &start in &bounds {
            let suffix = &text[start..];
            let rest = suffix.trim_start_matches(hiragana);
            if let Some(first) = rest.chars().next().filter(|&c| kanji(c)) {
                let prefix = suffix.len() - rest.len();
                // Both a bare kanji and a longer matching prefix can win.
                let mask = 1 | crate::mapped::continuation_mask(&rest[first.len_utf8()..]);
                starts.push(((first, prefix == 0), mask));
                suffixes[bucket(suffix.as_bytes())].push((suffix.as_bytes(), prefix));
            }
        }
        starts.sort_unstable();
        starts.dedup_by(|next, prev| {
            if prev.0 != next.0 {
                return false;
            }
            prev.1 |= next.1;
            true
        });
        // Preserve the original row traversal order on equal costs. A
        // homophone can cause a row to be visited under an earlier kanji.
        // Only such ties need to inspect the other surfaces in a row.
        let priority = |key: &str| {
            let row = self.0.lower_bound(key);
            self.0
                .mapped
                .as_ref()
                .unwrap()
                .surfaces(row)
                .filter_map(|(bytes, _, _)| {
                    let (offset, first) = std::str::from_utf8(bytes)
                        .unwrap()
                        .char_indices()
                        .find(|&(_, c)| kanji(c))?;
                    starts
                        .binary_search_by_key(&(first, offset == 0), |s| s.0)
                        .ok()
                })
                .min()
        };
        let mut has_entry_cost = false;
        let mut consider = |key: &'a [u8], value: &'a [u8], cost: i32, left: u16, mapped: bool| {
            if value.len() < 3
                || value.len() > text.len()
                || key.last().is_some_and(u8::is_ascii_lowercase)
            {
                return;
            }
            let Some(&(_, prefix)) = suffixes[bucket(value)]
                .iter()
                .find(|(suffix, prefix)| value.len() > *prefix && suffix.starts_with(value))
            else {
                return;
            };
            if !key.starts_with(&value[..prefix]) {
                return;
            }
            let slot = terms.entry(value).or_insert(Term {
                prefix,
                best: [None; 2],
            });
            // The fallback looks up independent terms without a preceding
            // POS. Include their entry cost so a cheap dependent suffix
            // (e.g. じ for 次) does not displace a standalone reading.
            let entry = self.edge(0, left);
            has_entry_cost |= entry != 0;
            let price = i64::from(cost);
            let key = std::str::from_utf8(key).unwrap();
            for (best, score) in slot.best.iter_mut().zip([price + entry, price]) {
                if best.is_none_or(|(old, old_key, old_mapped)| {
                    if score != old || key == old_key {
                        return score < old;
                    }
                    let preferred = self
                        .0
                        .preferred_reading(std::str::from_utf8(value).unwrap());
                    preferred == Some(key)
                        || (preferred != Some(old_key)
                            && old_mapped
                            && mapped
                            && priority(key) < priority(old_key))
                }) {
                    *best = Some((score, key, mapped));
                }
            }
        };
        let index = &self.0;
        for (key, words) in index
            .entries
            .iter()
            .chain(index.base.iter().map(|(k, v)| (k, v)))
        {
            for word in words {
                consider(
                    key.as_bytes(),
                    word.surface.as_bytes(),
                    word.cost,
                    word.left,
                    false,
                );
            }
        }
        if let Some(mapped) = &index.mapped {
            for (key, value, cost, left) in starts
                .iter()
                .flat_map(|&((c, leading), mask)| mapped.kanji_records(c, leading, mask))
            {
                consider(key, value, cost, left, true);
            }
        }
        let Some((preferred, contextual)) = recover(self, text, &bounds, &terms, 0) else {
            return (text.to_owned(), None, None);
        };
        let alternate = if has_entry_cost
            || terms
                .keys()
                .any(|value| std::str::from_utf8(value).unwrap().ends_with(hiragana))
        {
            recover(self, text, &bounds, &terms, 1)
                .map(|(reading, _)| reading)
                .filter(|s| s != &preferred && Some(s) != contextual.as_ref())
        } else {
            None
        };
        (preferred, alternate, contextual)
    }
    // A bare noun can duplicate the start of an inflection (足 + します
    // or 選 + んだ). Require both dictionary forms of the verb.
    fn repeated_kana_verb(
        &self,
        word: &str,
        key: &str,
        rest: &str,
        terms: &HashMap<&[u8], Term<'_>>,
    ) -> Option<String> {
        let ending = rest.chars().next()?;
        let suffix = rest.strip_prefix(ending)?;
        let nasal = ending == 'ん' && suffix.starts_with(['だ', 'で']);
        if !key.ends_with(ending)
            || !(nasal
                || ["ます", "ました", "ません"]
                    .iter()
                    .any(|t| suffix.starts_with(t)))
            || !word.chars().all(kanji)
            || self.0.preferred_reading(word).is_some()
        {
            return None;
        }
        let value = format!("{word}{ending}");
        let alt = terms.get(value.as_bytes())?.best[1]?
            .1
            .strip_suffix(ending)?;
        if alt == key
            || alt.len() + ending.len_utf8() > 4096
            || !alt.chars().all(hiragana)
            || self.0.preferred_reading(&value).is_some()
        {
            return None;
        }
        let supported = |plain: char| {
            self.exact(&format!("{alt}{plain}"))
                .iter()
                .any(|w| w.surface.strip_suffix(plain) == Some(word))
        };
        let valid = if nasal {
            ['ぬ', 'ぶ', 'む'].into_iter().any(supported)
        } else {
            supported(plain_form(ending)?)
        };
        valid.then(|| alt.to_owned())
    }
    // A subject and a verb can form a compound (雨降り). Use it to
    // disambiguate 降り in 雨が降りそう, but only when both the plain
    // verb and its continuative form independently support that reading.
    fn subject_verb(
        &self,
        subject: (&str, &str),
        word: &str,
        key: &str,
        terms: &HashMap<&[u8], Term<'_>>,
    ) -> Option<String> {
        let (noun, reading) = subject;
        if !noun.chars().all(kanji)
            || !reading.chars().all(hiragana)
            || self.0.preferred_reading(word).is_some()
        {
            return None;
        }
        let stem = word.trim_end_matches(hiragana);
        let tail = &word[stem.len()..];
        let ending = tail.chars().next()?;
        let plain = plain_form(ending)?;
        let alt = terms.get(stem.as_bytes())?.best[1]?.1;
        if alt.len() + tail.len() > 4096
            || !alt.chars().all(hiragana)
            || key.strip_suffix(tail)? == alt
        {
            return None;
        }
        if ![ending, plain].into_iter().all(|last| {
            self.exact(&format!("{alt}{last}"))
                .iter()
                .any(|w| w.surface.strip_suffix(last) == Some(stem))
        }) {
            return None;
        }
        let compound = self.exact(&format!("{reading}{alt}{ending}")).first()?;
        (compound.surface.strip_prefix(noun)?.strip_suffix(ending) == Some(stem))
            .then(|| format!("{alt}{tail}"))
    }
}

fn plain_form(ending: char) -> Option<char> {
    "いきぎしちにびみり"
        .chars()
        .zip("うくぐすつぬぶむる".chars())
        .find_map(|(e, p)| (e == ending).then_some(p))
}

fn hiragana(c: char) -> bool {
    ('ぁ'..='ゖ').contains(&c)
}

// For equal coverage and word count, prefer a known leading
// hiragana sequence (ご飯 over ご + 飯) before comparing costs.
// Only the independently verified alternate can use a shared ending
// (書く over 書 + く), and never at the expense of a whole compound.
fn recover(
    dictionary: &Dictionary,
    text: &str,
    bounds: &[usize],
    terms: &HashMap<&[u8], Term<'_>>,
    policy: usize,
) -> Option<(String, Option<String>)> {
    let max_bytes = terms.keys().map(|s| s.len()).max().unwrap_or(0);
    let n = bounds.len() - 1;
    let mut scores = vec![(0, 0, 0isize, 0isize, 0i64); n + 1];
    let mut steps = vec![(0, ""); n];
    for i in (0..n).rev() {
        let (unknown, count, prefix_score, ending_score, cost) = scores[i + 1];
        // Literal kana already are a reading. Avoid breaking a compound
        // merely to absorb a trailing particle into the last word.
        let missed = usize::from(text[bounds[i]..].starts_with(kanji));
        scores[i] = (unknown + missed, count, prefix_score, ending_score, cost);
        steps[i] = (i + 1, &text[bounds[i]..bounds[i + 1]]);
        for j in i + 1..=n {
            let surface = &text.as_bytes()[bounds[i]..bounds[j]];
            if surface.len() > max_bytes {
                break;
            }
            if let Some(term) = terms.get(surface) {
                let Some((price, key, _)) = term.best[policy] else {
                    continue;
                };
                let (unknown, count, prefix_score, ending_score, cost) = scores[j];
                let mut ending = ending_score;
                if policy == 1 {
                    let word = &text[bounds[i]..bounds[j]];
                    let kana = &word[word.trim_end_matches(hiragana).len()..];
                    if !kana.is_empty() && key.ends_with(kana) {
                        ending -= 1;
                    }
                }
                let score = (
                    unknown,
                    count + 1,
                    prefix_score - term.prefix as isize,
                    ending,
                    cost + price,
                );
                if score < scores[i] {
                    scores[i] = score;
                    steps[i] = (j, key);
                }
            }
        }
    }
    let mut result = String::new();
    let mut contextual: Option<String> = None;
    let mut subject = None;
    let mut i = 0;
    while i < n {
        let (next, key) = steps[i];
        if result.len() + key.len() > 4096 {
            return None;
        }
        let word = &text[bounds[i]..bounds[next]];
        let alternative = subject
            .filter(|(start, _)| *start == i)
            .and_then(|(_, noun)| dictionary.subject_verb(noun, word, key, terms))
            .or_else(|| {
                if policy == 0
                    && next < n
                    && steps[next] == (next + 1, &text[bounds[next]..bounds[next + 1]])
                {
                    dictionary.repeated_kana_verb(word, key, &text[bounds[next]..], terms)
                } else {
                    None
                }
            });
        if policy == 0
            && next + 1 < n
            && &text[bounds[next]..bounds[next + 1]] == "が"
            && steps[next] == (next + 1, "が")
        {
            subject = Some((next + 1, (word, key)));
        }
        if let Some(alt) = alternative {
            contextual
                .get_or_insert_with(|| result.clone())
                .push_str(&alt);
        } else if let Some(variant) = &mut contextual {
            variant.push_str(key);
        }
        result.push_str(key);
        i = next;
    }
    Some((result, contextual.filter(|s| s.len() <= 4096)))
}
