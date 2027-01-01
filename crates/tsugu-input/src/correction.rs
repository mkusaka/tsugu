use crate::{Composer, Dictionary, Word};

const MAX_PROBES: usize = 144;
const VOWELS: &str = "aiueo";

// Immediate left and right neighbors on an alphabetic QWERTY row, indexed by a..z.
const NEIGHBORS: [&str; 26] = [
    "s", "vn", "xv", "sf", "wr", "dg", "fh", "gj", "uo", "hk", "jl", "k", "n", "bm", "ip", "o",
    "w", "et", "ad", "ry", "yi", "cb", "qe", "zc", "tu", "x",
];

fn neighbors(byte: u8) -> &'static str {
    NEIGHBORS[usize::from(byte - b'a')]
}

impl Composer {
    /// Bounded single-edit lookup using this composer's actual input rules.
    /// Never replace the current composition. A user must accept a suggestion.
    pub fn corrections(&self, d: &Dictionary) -> Vec<String> {
        self.correction_trials(d, false)
    }

    pub(super) fn correction_trials(&self, d: &Dictionary, split: bool) -> Vec<String> {
        let raw = self.raw();
        if !(4..=20).contains(&raw.len())
            || !raw.bytes().all(|b| b.is_ascii_lowercase())
            || self.has_literal_keys()
        {
            return Vec::new();
        }
        let mut candidates: Vec<&Word> = Vec::new();
        let mut reading = String::with_capacity((raw.len() + 1) * 3);
        let mut count = 0;
        edits(raw, split, |trial| {
            if count >= MAX_PROBES {
                return false;
            }
            count += 1;
            self.rules.render_trial(trial, &mut reading);
            for word in d.exact(&reading).iter().take(2) {
                if !candidates.iter().any(|w| w.surface == word.surface) && candidates.len() < 3 {
                    candidates.push(word);
                }
            }
            candidates.len() < 3
        });
        if !split && count + VOWELS.len() <= MAX_PROBES {
            if let Some(i) = self.rules.vowel_gap(raw) {
                // Compare all five vowels before choosing. Keep the first
                // normal suggestion in case the error was a transposition.
                let mut trial = raw.to_owned();
                let original = candidates.len();
                for vowel in VOWELS.chars() {
                    trial.insert(i, vowel);
                    self.rules.render_trial(&trial, &mut reading);
                    candidates.extend(d.exact(&reading).iter().take(2));
                    trial.remove(i);
                }
                if candidates.len() > original {
                    candidates[original.min(1)..].sort_by_key(|w| w.cost);
                }
            }
        }
        let mut out = Vec::new();
        for word in candidates {
            if !out.contains(&word.surface) {
                out.push(word.surface.clone());
                if out.len() == 3 {
                    break;
                }
            }
        }
        out
    }
}

fn edits(raw: &str, split: bool, mut check: impl FnMut(&str) -> bool) {
    let mut trial = String::with_capacity(raw.len() + 1);
    for i in 0..raw.len() {
        trial.clear();
        trial.push_str(&raw[..i]);
        trial.push_str(&raw[i + 1..]);
        // Removing either copy of a repeat gives the same spelling.
        let repeat = raw.as_bytes().get(i + 1) == Some(&raw.as_bytes()[i]);
        if (!split || repeat)
            && (i == 0 || raw.as_bytes()[i] != raw.as_bytes()[i - 1])
            && !check(&trial)
        {
            return;
        }
        if i + 1 < raw.len() && raw.as_bytes()[i] != raw.as_bytes()[i + 1] {
            trial.insert(i + 1, raw.as_bytes()[i] as char);
            if !check(&trial) {
                return;
            }
        }
    }
    if split {
        return;
    }
    // Reserve room for nearby consonants even on long input.
    for (i, byte) in raw.bytes().enumerate() {
        for c in neighbors(byte).chars() {
            trial.clear();
            trial.push_str(&raw[..i]);
            trial.push(c);
            trial.push_str(&raw[i + 1..]);
            if !check(&trial) {
                return;
            }
        }
    }
    // Test missing and substituted vowels before common consonants.
    for c in "aiueonktshmr".chars() {
        for i in (0..=raw.len()).rev() {
            if raw.as_bytes().get(i) == Some(&(c as u8)) {
                // Inserting after this character already tried the same input.
                continue;
            }
            trial.clear();
            trial.push_str(&raw[..i]);
            trial.push(c);
            trial.push_str(&raw[i..]);
            if !check(&trial) {
                return;
            }
            if i < raw.len() && !neighbors(raw.as_bytes()[i]).contains(c) {
                trial.remove(i + 1);
                if !check(&trial) {
                    return;
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Mode;

    #[test]
    fn a_vowel_can_complete_a_cluster_at_either_edge_or_inside() {
        let mut c = Composer::default();
        for (raw, gap) in [
            ("shkudou", Some(2)),
            ("ashta", Some(3)),
            ("nihong", Some(6)),
            ("nihon", None),
            ("abcd", None),
        ] {
            assert_eq!(c.rules.vowel_gap(raw), gap, "{raw}");
        }
        c.rules.set("sht", "しゅ");
        assert_eq!(c.rules.vowel_gap("ashta"), None);
    }

    #[test]
    fn adjacent_keys_stay_within_a_keyboard_row() {
        for row in ["qwertyuiop", "asdfghjkl", "zxcvbnm"] {
            for (i, byte) in row.bytes().enumerate() {
                let expected: String = row
                    .chars()
                    .enumerate()
                    .filter_map(|(j, c)| (i.abs_diff(j) == 1).then_some(c))
                    .collect();
                assert_eq!(neighbors(byte), expected);
            }
        }
    }

    #[test]
    fn trial_matches_flushed_composition_after_rule_edits() {
        let mut c = Composer::default();
        let mut reading = String::new();
        for value in ["仮", "👩🏽‍💻", ""] {
            c.rules.set("xyz", value);
            for input in [
                "xyz",
                "xyzka",
                "nna",
                "nn",
                "nnn",
                "n",
                "tcha",
                "kka",
                "kyou",
                "nihogno",
                "abcdefghijklmnopqrstu",
            ] {
                c.replace(input);
                c.rules.render_trial(input, &mut reading);
                assert_eq!(reading, c.render(Mode::Hiragana, true).0, "{input}");
            }
        }
    }

    #[test]
    fn corrections_keep_deletion_then_swap_order_and_deduplicate() {
        let mut c = Composer::default();
        c.replace("abcd");
        let mut d = Dictionary::empty();
        for (key, text) in [
            ("bcd", "一"),
            ("bcd", "二"),
            ("bacd", "二"),
            ("bacd", "三"),
            ("acd", "四"),
        ] {
            d.insert(&crate::romanize(key), text, 0);
        }
        let result = c.corrections(&d);
        assert_eq!(result, ["一", "二", "三"]);
        assert_eq!(c.raw(), "abcd");
    }
}
