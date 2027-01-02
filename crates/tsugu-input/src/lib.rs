//! Local Japanese input with explicit, isolated per-client state.
#![forbid(unsafe_code)]
mod composer;
mod correction;
mod dictionary;
mod jisyo;
mod mapped;
mod matrix;
mod numeric;
mod reconversion;
mod skk;
pub use composer::*;
pub use dictionary::*;
use skk::Skk;
use unicode_segmentation::UnicodeSegmentation;

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum Mode {
    #[default]
    Hiragana,
    Katakana,
    Ascii,
}
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum Engine {
    #[default]
    Standard,
    Skk,
}
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Key {
    Char(char),
    Space,
    Enter,
    Escape,
    Backspace,
    Delete,
    Left,
    Right,
    Up,
    Down,
    Tab,
    Mode(Mode),
    Engine(Engine),
    Select(usize),
    Extend,
    Shrink,
    CommitSegment,
}

#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Output {
    pub handled: bool,
    pub preedit: String,
    pub cursor_utf16: usize,
    pub commit: String,
    pub candidates: Vec<String>,
    pub selected: usize,
}

#[derive(Default, PartialEq)]
enum Offer {
    #[default]
    Closed,
    Pending,
    Appended,
}

#[derive(Default)]
struct Choices {
    values: Vec<String>,
    index: usize,
    offer: Offer,
    // Preserve a predicted, reranked or manually selected path on focus.
    preserve_path: bool,
}
impl Choices {
    fn current(&self) -> Option<&str> {
        self.values.get(self.index).map(String::as_str)
    }
    fn select(&mut self, key: Key) -> bool {
        let n = self.values.len();
        if n == 0 {
            return false;
        }
        self.index = match key {
            Key::Space | Key::Down | Key::Tab => (self.index + 1) % n,
            Key::Up => (self.index + n - 1) % n,
            Key::Select(i) if i < n => i,
            _ => return false,
        };
        true
    }
    fn display(&self, out: &mut Output) {
        out.candidates = self.values.clone();
        out.selected = self.index;
    }
}
const CONVERSION_LIMIT: usize = 16;

#[derive(Default)]
struct Standard {
    skip_corrections: bool,
    cache: ConversionCache,
    composer: Composer,
    choices: Choices,
    before: Vec<Segment>,
    active: String,
    after: Vec<Segment>,
    // Keep just the last focused segment until the boundaries, dictionary
    // or composition change. A full conversion has different options.
    previous_focus: Option<(usize, Choices)>,
    focused: bool,
}
impl Standard {
    fn reset(&mut self) {
        self.composer.clear();
        self.cache = ConversionCache::default();
        self.cancel();
    }
    fn cancel(&mut self) {
        self.choices = Choices::default();
        self.before.clear();
        self.active.clear();
        self.after.clear();
        self.forget_focus();
    }
    fn forget_focus(&mut self) {
        self.previous_focus = None;
        self.focused = false;
    }
    fn text(&self, mode: Mode, flush: bool) -> (String, usize) {
        if let Some(value) = self.choices.current() {
            let mut text = self.prefix();
            text.push_str(value);
            let cursor = text.encode_utf16().count();
            for part in &self.after {
                text.push_str(&part.surface)
            }
            return (text, cursor);
        }
        self.composer.render(mode, flush)
    }
    fn prefix(&self) -> String {
        self.before.iter().map(|s| s.surface.as_str()).collect()
    }
    fn remaining(&self) -> String {
        self.after.iter().map(|s| s.reading.as_str()).collect()
    }
    fn focus(&mut self, d: &Dictionary, direction: Key) {
        let whole = self.before.is_empty() && self.after.is_empty();
        let previous = self.before.len();
        let mut parts = if whole {
            let selected = if self.choices.index != 0 || self.choices.preserve_path {
                self.choices.current()
            } else {
                None
            };
            d.segments_cached(&self.active, selected, &mut self.cache)
        } else {
            let mut parts = std::mem::take(&mut self.before);
            parts.push(Segment {
                reading: self.active.clone(),
                surface: self.choices.current().unwrap().into(),
            });
            parts.append(&mut self.after);
            parts
        };
        // With no other segment to focus, keep the user's candidate and ranking.
        if parts.len() <= 1 {
            return;
        }
        let idx = match (direction, whole) {
            (Key::Left, true) => parts.len() - 1,
            (Key::Left, false) => (previous + parts.len() - 1) % parts.len(),
            (_, true) => 0,
            (_, false) => (previous + 1) % parts.len(),
        };
        self.after = parts.split_off(idx + 1);
        let selected = parts.pop().unwrap();
        self.before = parts;
        self.active = selected.reading;
        let old = self.previous_focus.take();
        if self.focused {
            self.previous_focus = Some((previous, std::mem::take(&mut self.choices)));
        }
        self.focused = true;
        if let Some((_, choices)) = old.filter(|(position, _)| *position == idx) {
            self.choices = choices;
            return;
        }
        // Focusing a single segment should not evict the full lattice.
        // Escape followed by a mid-string edit can still reuse it.
        self.set_options(d.convert(&self.active, CONVERSION_LIMIT));
        if let Some(i) = self
            .choices
            .values
            .iter()
            .position(|s| *s == selected.surface)
        {
            self.choices.index = i;
        } else {
            self.choices.values.insert(0, selected.surface);
        }
    }
    fn resize(&mut self, d: &Dictionary, extend: bool) {
        // Rebuilding an unchanged boundary would discard selections in the tail.
        if extend && self.after.is_empty() {
            return;
        }
        let count = self.active.graphemes(true).count();
        if !extend && count <= 1 {
            return;
        }
        let size = if extend { count + 1 } else { count - 1 };
        let reading = format!("{}{}", self.active, self.remaining());
        let split = reading
            .grapheme_indices(true)
            .nth(size)
            .map_or(reading.len(), |(i, _)| i);
        let (head, tail) = reading.split_at(split);
        self.forget_focus();
        self.active = head.into();
        // Compare reading ranges from the end. A later manual split can
        // disappear without affecting the boundaries of an earlier choice.
        // Matching only the reading can copy it onto another occurrence.
        let mut rebuilt = d.segments(tail);
        let (mut old_bytes, mut new_bytes) = (0, 0);
        for new in rebuilt.iter_mut().rev() {
            new_bytes += new.reading.len();
            while old_bytes < new_bytes {
                let Some(previous) = self.after.pop() else {
                    break;
                };
                old_bytes += previous.reading.len();
                if old_bytes == new_bytes && previous.reading == new.reading {
                    new.surface = previous.surface;
                }
            }
        }
        self.after = rebuilt;
        self.options(d, false)
    }
    fn options(&mut self, d: &Dictionary, predict: bool) {
        let values = if predict {
            d.predict_phrase(&self.active)
        } else {
            d.convert_cached(&self.active, CONVERSION_LIMIT, &mut self.cache)
        };
        self.set_options(values);
        self.choices.preserve_path = predict;
    }
    // Use a speculative reading only when an independent forward lookup
    // reproduces the entire selection before any script options are added.
    fn recover_selection(&mut self, d: &Dictionary, key: String, selection: &str) -> bool {
        let mut cache = ConversionCache::default();
        let options = d.convert_cached(&key, CONVERSION_LIMIT, &mut cache);
        if options.first().is_none_or(|text| text != selection) {
            return false;
        }
        self.active = key;
        self.cache = cache;
        self.set_options(options);
        true
    }
    // An alternate segmentation may also make a loanword verifiable.
    fn recover_variant(&mut self, d: &Dictionary, key: String, selection: &str) -> bool {
        reconversion::kana_reading(&key)
            .is_some_and(|kana| self.recover_selection(d, kana, selection))
            || self.recover_selection(d, key, selection)
    }
    fn set_options(&mut self, mut values: Vec<String>) {
        let head = &self.active;
        for s in [head.to_owned(), katakana(head)] {
            if !values.contains(&s) {
                values.push(s)
            }
        }
        self.choices = Choices {
            values,
            ..Choices::default()
        };
    }
    fn handle(&mut self, key: Key, mode: Mode, d: &Dictionary, out: &mut Output) {
        let active = !self.composer.raw().is_empty();
        let choosing = self.choices.current().is_some();
        // A later key invalidates the initial selection even if it wraps to zero.
        if self.choices.offer == Offer::Pending {
            self.choices.offer = Offer::Closed;
        }
        out.handled = true;
        if self.choices.select(key) {
            // Returning to index zero is still an explicit selection.
            self.choices.preserve_path = true;
            if matches!(key, Key::Select(_)) {
                self.handle(Key::Enter, mode, d, out);
            }
            return;
        }
        match key {
            Key::Char(c) if !c.is_control() => {
                if choosing {
                    out.commit = self.text(mode, true).0;
                    self.reset();
                }
                if mode == Mode::Ascii {
                    out.commit.push(c)
                } else {
                    self.composer.insert_editable(c)
                }
            }
            _ if !active => out.handled = false,
            Key::Space | Key::Tab => {
                self.active = self.composer.render(Mode::Hiragana, true).0;
                self.options(d, key == Key::Tab);
                if key == Key::Space {
                    self.choices.offer = Offer::Pending;
                }
                if key == Key::Space && !self.skip_corrections && d.exact(&self.active).is_empty() {
                    // A complete path can mask a double tap or transposition.
                    // Keep its order and append only these narrow alternatives.
                    let split = !self.cache.has_literal_edge
                        && self.choices.current() != Some(self.active.as_str())
                        && !self.active.bytes().any(|b| b.is_ascii_alphabetic());
                    let proposals = self.composer.correction_trials(d, split);
                    let mut at = if split { self.choices.values.len() } else { 1 };
                    for candidate in proposals {
                        if !self.choices.values.contains(&candidate) {
                            self.choices.values.insert(at, candidate);
                            at += 1;
                        }
                    }
                }
            }
            Key::Enter => {
                out.commit = self.text(mode, true).0;
                self.reset();
            }
            // The marked segment can be far from the hidden composition
            // caret. Reveal that caret before either deletion key edits it.
            Key::Escape | Key::Backspace | Key::Delete if choosing => self.cancel(),
            Key::Escape => self.reset(),
            Key::CommitSegment if choosing => {
                out.commit = self.prefix();
                out.commit.push_str(self.choices.current().unwrap());
                let prefix_bytes = self.before.iter().map(|s| s.reading.len()).sum::<usize>();
                self.composer
                    .commit_prefix(prefix_bytes + self.active.len());
                self.cache = ConversionCache::default();
                self.cancel();
            }
            Key::Extend | Key::Shrink if choosing => self.resize(d, key == Key::Extend),
            Key::Left | Key::Right if choosing => self.focus(d, key),
            Key::Backspace => self.composer.backspace(),
            Key::Delete => self.composer.delete(),
            Key::Left => {
                self.cancel();
                self.composer.left();
            }
            Key::Right => {
                self.cancel();
                self.composer.right();
            }
            _ => out.handled = false,
        }
    }
}

#[derive(Default)]
pub struct Session {
    mode: Mode,
    engine: Engine,
    dictionary: Dictionary,
    standard: Standard,
    skk: Skk,
}
impl Session {
    pub fn new(engine: Engine, dictionary: Dictionary) -> Self {
        let mut standard = Standard::default();
        standard.composer.literals = dictionary.0.literals.clone();
        Self {
            engine,
            dictionary,
            mode: Mode::default(),
            standard,
            skk: Skk::default(),
        }
    }
    /// Return the active conversion range, or the whole reading while composing.
    pub fn reading(&self) -> String {
        if self.engine != Engine::Standard {
            return String::new();
        }
        if self.standard.choices.current().is_some() {
            return self.standard.active.clone();
        }
        self.standard.composer.render(Mode::Hiragana, true).0
    }
    /// Append one unselected suggestion to a fresh Space conversion. The caller
    /// must also check the session and request generation, since a reading can recur.
    pub fn offer_candidate(&mut self, reading: &str, text: &str) -> Option<Output> {
        let choices = &mut self.standard.choices;
        if self.engine != Engine::Standard
            || choices.offer != Offer::Pending
            || choices.index != 0
            || reading.is_empty()
            || self.standard.active != reading
            || text.len() > 256
            || text.trim().is_empty()
            || choices.values.iter().any(|value| value == text)
            || text.chars().any(|c| {
                c.is_control()
                    || matches!(c,
                    '\u{061c}' | '\u{200b}' | '\u{200e}' | '\u{200f}' |
                    '\u{2028}'..='\u{202e}' | '\u{2060}'..='\u{206f}' |
                    '\u{ee00}'..='\u{eeff}' | '\u{feff}')
            })
            || [
                "<|",
                "|>",
                "<fim_",
                "<s>",
                "</s>",
                "<tool_call>",
                "</tool_call>",
                "[PAD]",
                "[UNK]",
            ]
            .iter()
            .any(|tag| text.contains(tag))
        {
            return None;
        }
        choices.values.push(text.to_owned());
        choices.offer = Offer::Appended;
        Some(self.conversion_output())
    }

    /// Reorder only the candidates from an untouched Space conversion.
    /// Callers must validate the generation
    /// and session identity before applying asynchronous results.
    pub fn reorder_candidates(&mut self, preferred: &[String]) -> Option<Output> {
        if self.engine != Engine::Standard
            || self.standard.choices.current().is_none()
            || self.standard.choices.offer != Offer::Pending
        {
            return None;
        }
        self.standard
            .choices
            .values
            .sort_by_key(|s| preferred.iter().position(|p| p == s).unwrap_or(usize::MAX));
        self.standard.choices.index = 0;
        self.standard.choices.preserve_path = true;
        Some(self.conversion_output())
    }
    fn conversion_output(&self) -> Output {
        let (preedit, cursor_utf16) = self.standard.text(self.mode, false);
        let mut out = Output {
            handled: true,
            preedit,
            cursor_utf16,
            ..Output::default()
        };
        self.standard.choices.display(&mut out);
        out
    }
    pub fn mode(&self) -> Mode {
        self.mode
    }
    pub fn engine(&self) -> Engine {
        self.engine
    }
    /// Consume the latest SKK registration for local persistence.
    pub fn take_registration(&mut self) -> Option<(String, String)> {
        self.take_registration_with_okuri()
            .map(|(key, word, _)| (key, word))
    }
    /// Consume the same registration including its hiragana okuri.
    /// An ordinary registration has an empty third field.
    pub fn take_registration_with_okuri(&mut self) -> Option<(String, String, String)> {
        self.skk.registration.take()
    }
    pub fn dictionary(&self) -> &Dictionary {
        &self.dictionary
    }
    pub fn dictionary_mut(&mut self) -> &mut Dictionary {
        self.standard.forget_focus();
        &mut self.dictionary
    }
    pub fn set_rules(&mut self, rules: Rules) -> String {
        let text = self.flush();
        self.standard.composer.rules = rules.clone();
        self.skk.set_rules(rules);
        text
    }
    pub fn flush(&mut self) -> String {
        match self.engine {
            Engine::Standard => {
                let text = self.standard.text(self.mode, true).0;
                self.standard.reset();
                text
            }
            Engine::Skk => self.skk.flush(self.mode),
        }
    }
    pub fn set_typo_correction(&mut self, enabled: bool) {
        self.standard.skip_corrections = !enabled;
    }
    /// Restore a reading or recover dictionary readings from a selection.
    pub fn reconvert(&mut self, reading: &str) -> Output {
        let commit = self.flush();
        self.engine = Engine::Standard;
        self.mode = Mode::Hiragana;
        if reading.is_empty() {
            return Output {
                commit,
                ..Output::default()
            };
        }
        // Host text is already composed. Do not reinterpret punctuation or
        // lowercase identifiers as raw keys, or open a new ranking request.
        let (preferred, alternate, contextual) = if reading.chars().any(reconversion::kanji) {
            self.dictionary.selection_readings(reading)
        } else {
            (reading.to_owned(), None, None)
        };
        let recovered = contextual.is_some_and(|key| {
            self.standard
                .recover_variant(&self.dictionary, key, reading)
        }) || reconversion::kana_reading(&preferred).is_some_and(|key| {
            self.standard
                .recover_selection(&self.dictionary, key, reading)
        });
        if !recovered {
            self.standard.active = preferred;
            self.standard.options(&self.dictionary, false);
            // A connection cost is an estimate without surrounding POS.
            if let Some(key) =
                alternate.filter(|_| self.standard.choices.current() != Some(reading))
            {
                self.standard
                    .recover_variant(&self.dictionary, key, reading);
            }
        }
        // A known selection can be below the forward conversion cutoff.
        // Keep it reachable without displacing the default or promoting
        // unverified text from a partial reverse match.
        let candidates = &mut self.standard.choices.values;
        if !candidates.iter().any(|value| value == reading)
            && self
                .dictionary
                .exact(&self.standard.active)
                .iter()
                .any(|word| word.surface == reading)
        {
            candidates.insert(
                candidates.len().min(CONVERSION_LIMIT - 1),
                reading.to_owned(),
            );
        }
        self.standard
            .composer
            .replace_literal(&self.standard.active);
        let mut out = self.conversion_output();
        out.commit = commit;
        out
    }
    pub fn handle(&mut self, key: Key) -> Output {
        let mut out = Output::default();
        match key {
            Key::Mode(mode) => {
                out.commit = self.flush();
                self.mode = mode;
                out.handled = true;
            }
            Key::Engine(engine) => {
                out.commit = self.flush();
                self.engine = engine;
                out.handled = true;
            }
            _ => match self.engine {
                Engine::Standard => {
                    self.standard
                        .handle(key, self.mode, &self.dictionary, &mut out)
                }
                Engine::Skk => self
                    .skk
                    .handle(key, &mut self.mode, &mut self.dictionary, &mut out),
            },
        }
        match self.engine {
            Engine::Standard => {
                (out.preedit, out.cursor_utf16) = self.standard.text(self.mode, false);
                self.standard.choices.display(&mut out);
            }
            Engine::Skk => self.skk.display(self.mode, &mut out),
        }
        out
    }
}
