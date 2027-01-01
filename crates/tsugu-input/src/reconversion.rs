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

impl Dictionary {
    pub(super) fn selection_reading<'a>(&'a self, text: &str) -> String {
        if let Some(reading) = self.reading_for(text) {
            return reading;
        }
        if text.encode_utf16().count() > 128 {
            return text.into();
        }
        let bounds: Vec<_> = text
            .grapheme_indices(true)
            .map(|(i, _)| i)
            .chain([text.len()])
            .collect();
        if bounds.len() <= 2 {
            return text.into();
        }
        let mut terms: HashMap<&[u8], Option<(i32, &str)>> = HashMap::new();
        for (i, &start) in bounds.iter().enumerate() {
            if text[start..].starts_with(kanji) {
                for &end in &bounds[i + 1..] {
                    terms.insert(&text.as_bytes()[start..end], None);
                }
            }
        }
        let mut consider = |key: &'a [u8], value: &[u8], cost: i32| {
            if value.len() < 3
                || value.len() > text.len()
                || key.last().is_some_and(u8::is_ascii_lowercase)
            {
                return;
            }
            if let Some(slot) = terms.get_mut(value) {
                if slot.is_none_or(|(best, _)| cost < best) {
                    *slot = Some((cost, std::str::from_utf8(key).unwrap()));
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
                consider(key.as_bytes(), word.surface.as_bytes(), word.cost);
            }
        }
        if let Some(mapped) = &index.mapped {
            let mut starts: Vec<_> = text.chars().filter(|&c| kanji(c)).collect();
            starts.sort_unstable();
            starts.dedup();
            for row in starts.into_iter().flat_map(|c| mapped.kanji_rows(c, true)) {
                let key = mapped.key_bytes(row);
                for (value, cost) in mapped.surfaces(row) {
                    consider(key, value, cost);
                }
            }
        }
        // Prefer fewer uncovered ideographs, then fewer words, then lower
        // lexical cost. A greedy longest match can strand a final ideograph.
        let n = bounds.len() - 1;
        let mut scores = vec![(0, 0, 0i64); n + 1];
        let mut steps = vec![(0, ""); n];
        for i in (0..n).rev() {
            let (unknown, count, cost) = scores[i + 1];
            // Literal kana already are a reading. Avoid breaking a compound
            // merely to absorb a trailing particle into the last word.
            let missed = usize::from(text[bounds[i]..].starts_with(kanji));
            scores[i] = (unknown + missed, count, cost);
            steps[i] = (i + 1, &text[bounds[i]..bounds[i + 1]]);
            for j in i + 1..=n {
                let surface = &text.as_bytes()[bounds[i]..bounds[j]];
                if let Some(&Some((price, key))) = terms.get(surface) {
                    let (unknown, count, cost) = scores[j];
                    let score = (unknown, count + 1, cost + i64::from(price));
                    if score < scores[i] {
                        scores[i] = score;
                        steps[i] = (j, key);
                    }
                }
            }
        }
        let mut result = String::new();
        let mut i = 0;
        while i < n {
            let (next, key) = steps[i];
            if result.len() + key.len() > 4096 {
                return text.into();
            }
            result.push_str(key);
            i = next;
        }
        result
    }
}
