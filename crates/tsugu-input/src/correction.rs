use crate::{Composer, Dictionary, Mode};

impl Composer {
    /// Bounded single-edit lookup using this composer's actual input rules.
    /// Never replace the current composition. A user must accept a suggestion.
    pub fn corrections(&self, d: &Dictionary) -> Vec<String> {
        let raw = self.raw();
        if !(4..=20).contains(&raw.len()) || !raw.bytes().all(|b| b.is_ascii_lowercase()) {
            return Vec::new();
        }
        let mut candidates = Vec::new();
        let mut probe = self.clone();
        let mut count = 0;
        let mut check = |trial: &str| {
            if count >= 144 {
                return false;
            }
            count += 1;
            probe.replace(trial);
            let reading = probe.render(Mode::Hiragana, true).0;
            for word in d.exact(&reading).iter().take(2) {
                if !candidates.contains(&word.surface) && candidates.len() < 3 {
                    candidates.push(word.surface.clone());
                }
            }
            candidates.len() < 3
        };
        let mut trial = String::with_capacity(raw.len() + 1);
        for i in 0..raw.len() {
            trial.clear();
            trial.push_str(&raw[..i]);
            trial.push_str(&raw[i + 1..]);
            if !check(&trial) {
                return candidates;
            }
            if i + 1 < raw.len() {
                trial.insert(i + 1, raw.as_bytes()[i] as char);
                if !check(&trial) {
                    return candidates;
                }
            }
        }
        // Test missing and substituted vowels before common consonants.
        for c in "aiueonktshmr".chars() {
            for i in (0..=raw.len()).rev() {
                trial.clear();
                trial.push_str(&raw[..i]);
                trial.push(c);
                trial.push_str(&raw[i..]);
                if !check(&trial) {
                    return candidates;
                }
                if i < raw.len() && raw.as_bytes()[i] != c as u8 {
                    trial.remove(i + 1);
                    if !check(&trial) {
                        return candidates;
                    }
                }
            }
        }
        candidates
    }
}
