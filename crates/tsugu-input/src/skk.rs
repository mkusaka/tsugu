use super::*;

#[derive(Default, PartialEq)]
enum State {
    #[default]
    Direct,
    Reading,
    Okuri,
    Choosing,
    Register,
}

#[derive(Default)]
pub(super) struct Skk {
    pub(super) registration: Option<(String, String, String)>,
    state: State,
    stem: Composer,
    ending: Composer,
    entry: Composer,
    choices: Choices,
    lookup: String,
}

impl Dictionary {
    /// Apply one explicit SKK registration to this dictionary snapshot.
    /// The optional okuri preference changes only its matching ending.
    pub fn register_skk(&mut self, reading: &str, surface: &str, suffix: &str) {
        self.register(reading, surface);
        if !suffix.is_empty() && !reading.is_empty() && !surface.is_empty() {
            self.prefer_okuri(reading, suffix, surface);
        }
    }
}

impl Skk {
    pub(super) fn set_rules(&mut self, rules: Rules) {
        self.stem.rules = rules.clone();
        self.ending.rules = rules.clone();
        self.entry.rules = rules;
    }
    fn reset(&mut self) {
        self.state = State::Direct;
        self.stem.clear();
        self.ending.clear();
        self.entry.clear();
        self.choices = Choices::default();
        self.lookup.clear();
    }
    fn text(&self, mode: Mode, flush: bool) -> String {
        let stem = self
            .stem
            .render(mode, flush || self.state == State::Okuri)
            .0;
        let ending = self.ending.render(mode, flush).0;
        match self.state {
            State::Choosing => format!("{}{ending}", self.choices.current().unwrap_or_default()),
            State::Register if !self.entry.raw().is_empty() => {
                format!("{}{ending}", self.entry.render(mode, flush).0)
            }
            _ => format!("{stem}{ending}"),
        }
    }
    pub(super) fn flush(&mut self, mode: Mode) -> String {
        let value = self.text(mode, true);
        self.reset();
        value
    }
    pub(super) fn display(&self, mode: Mode, out: &mut Output) {
        out.preedit = match self.state {
            State::Reading => {
                let (reading, cursor) = self.stem.render(mode, false);
                out.preedit = format!("▽{reading}");
                out.cursor_utf16 = 1 + cursor;
                return;
            }
            State::Okuri => format!("▽{}", self.text(mode, false)),
            State::Choosing => format!("▼{}", self.text(mode, false)),
            State::Register => {
                let (entry, cursor) = self.entry.render(mode, false);
                out.preedit = format!("[{}]{entry}", self.lookup);
                out.cursor_utf16 = self.lookup.encode_utf16().count() + 2 + cursor;
                return;
            }
            State::Direct => self.text(mode, false),
        };
        out.cursor_utf16 = out.preedit.encode_utf16().count();
        self.choices.display(out);
    }
    fn search(&mut self, d: &Dictionary) {
        self.lookup = self.stem.render(Mode::Hiragana, true).0;
        if let Some(first) = self.ending.raw().chars().next() {
            self.lookup.push(first)
        }
        let suffix = self.ending.render(Mode::Hiragana, true).0;
        let candidates = |key: &str| {
            let mut values = d.skk_candidates(key, &suffix);
            crate::numeric::append(d, key, &suffix, &mut values);
            values
        };
        self.choices.values = candidates(&self.lookup);
        if self.choices.values.is_empty() && !suffix.is_empty() {
            // Try an equivalent spelling (e.g. chi / ti) only on a miss.
            // Keep the typed key for subsequent explicit registration.
            for initial in self.ending.rules.okuri_initials(self.ending.raw(), &suffix) {
                let mut alias = self.lookup.clone();
                alias.pop();
                alias.push(initial);
                self.choices.values = candidates(&alias);
                if !self.choices.values.is_empty() {
                    break;
                }
            }
        }
        self.choices.index = 0;
        self.state = if self.choices.values.is_empty() {
            State::Register
        } else {
            State::Choosing
        }
    }
    fn cancel(&mut self) {
        self.choices = Choices::default();
        self.entry.clear();
        if !self.ending.raw().is_empty() {
            self.stem.restore_okuri(self.ending.raw());
            self.ending.clear();
        }
        self.state = State::Reading;
    }
    pub(super) fn handle(
        &mut self,
        key: Key,
        mode: &mut Mode,
        d: &mut Dictionary,
        out: &mut Output,
    ) {
        // Commands use dedicated Key variants. Passing an unrelated control
        // through to the host must never commit or clear the marked text.
        if matches!(key, Key::Char(c) if c.is_control()) {
            return;
        }
        out.handled = true;
        if *mode == Mode::Ascii {
            if let Key::Char(c) = key {
                out.commit.push(c)
            } else {
                out.handled = false
            }
            return;
        }
        if self.state == State::Choosing {
            if key == Key::Space && self.choices.index + 1 == self.choices.values.len() {
                self.choices = Choices::default();
                self.state = State::Register;
                return;
            }
            let action = if key == Key::Char('x') { Key::Up } else { key };
            if self.choices.select(action) {
                if matches!(action, Key::Select(_)) {
                    out.commit = self.flush(*mode)
                }
                return;
            }
            if matches!(key, Key::Escape | Key::Backspace | Key::Delete) {
                self.cancel();
                return;
            }
            if matches!(key, Key::Char(_)) {
                out.commit = self.flush(*mode)
            }
        }
        if self.state == State::Register {
            match key {
                Key::Char(c) => self.entry.insert_editable(c),
                Key::Space => self.entry.insert(' '),
                Key::Left => self.entry.left(),
                Key::Right => self.entry.right(),
                Key::Delete => self.entry.delete(),
                Key::Backspace if !self.entry.raw().is_empty() => self.entry.backspace(),
                Key::Enter if !self.entry.raw().is_empty() => {
                    let surface = self.entry.render(*mode, true).0;
                    let suffix = self.ending.render(Mode::Hiragana, true).0;
                    d.register_skk(&self.lookup, &surface, &suffix);
                    self.registration = Some((self.lookup.clone(), surface, suffix));
                    out.commit = self.flush(*mode);
                }
                // Empty registration consumes Enter. Passing it through can
                // insert a newline or submit a form in the host application.
                Key::Escape | Key::Backspace | Key::Enter => self.cancel(),
                _ => out.handled = false,
            }
            return;
        }
        match key {
            Key::Char('q') if self.state == State::Direct => {
                out.commit.push_str(&self.flush(*mode));
                *mode = if *mode == Mode::Hiragana {
                    Mode::Katakana
                } else {
                    Mode::Hiragana
                };
            }
            Key::Char('l') if self.state == State::Direct => {
                out.commit.push_str(&self.flush(*mode));
                *mode = Mode::Ascii;
            }
            Key::Char('/') if self.state == State::Direct => {
                out.commit.push_str(&self.flush(*mode));
                self.state = State::Reading;
            }
            Key::Char(c) => {
                if c.is_ascii_uppercase() {
                    let boundary = self.stem.continued_unit(c.to_ascii_lowercase());
                    match self.state {
                        State::Direct => {
                            if boundary != Some(0) {
                                out.commit.push_str(&self.flush(*mode));
                            }
                            self.state = State::Reading;
                        }
                        State::Reading
                            if self.stem.at_end()
                                && !self.stem.raw().is_empty()
                                && boundary != Some(0) =>
                        {
                            if let Some(position) = boundary {
                                self.stem.split_off(position, &mut self.ending);
                            }
                            self.state = State::Okuri;
                        }
                        _ => {}
                    }
                }
                let c = c.to_ascii_lowercase();
                if self.state == State::Okuri {
                    self.ending.insert(c);
                    if !self.ending.pending() {
                        self.search(d)
                    }
                } else if self.state == State::Reading {
                    self.stem.insert_editable(c);
                } else {
                    self.stem.insert(c);
                    out.commit.push_str(&self.stem.drain_ready(*mode))
                }
            }
            // Passing Space to the host while retaining a partial syllable
            // lets the next vowel combine with keys from before the space.
            Key::Space if self.state == State::Direct && !self.stem.raw().is_empty() => {
                out.commit = self.flush(*mode);
                out.commit.push(' ');
            }
            Key::Space if self.state == State::Okuri && self.ending.raw() == "n" => {
                // Space resolves the nasal like a second n. Keep n as the
                // lookup marker while displaying and matching the suffix ん.
                self.ending.insert('n');
                self.search(d)
            }
            Key::Space if self.state == State::Reading && !self.stem.raw().is_empty() => {
                self.search(d)
            }
            _ if self.state == State::Direct && self.stem.raw().is_empty() => out.handled = false,
            Key::Enter => out.commit = self.flush(*mode),
            // Before lookup, only the incomplete ending is cancelled.
            // After lookup, cancel() instead retains the resolved suffix.
            Key::Escape if self.state == State::Okuri => {
                self.ending.clear();
                self.state = State::Reading;
            }
            Key::Escape => self.reset(),
            Key::Left if self.state == State::Reading => self.stem.left(),
            Key::Right if self.state == State::Reading => self.stem.right(),
            Key::Delete if self.state == State::Reading => {
                self.stem.delete();
                if self.stem.raw().is_empty() {
                    self.reset()
                }
            }
            // A pending direct syllable or okuri has its caret at the
            // end. Forward Delete must not erase the next host character.
            Key::Delete => {}
            Key::Backspace if self.state == State::Okuri => {
                self.ending.backspace();
                if self.ending.raw().is_empty() {
                    self.state = State::Reading
                }
            }
            Key::Backspace => {
                self.stem.backspace();
                if self.stem.raw().is_empty() {
                    self.reset()
                }
            }
            _ => out.handled = false,
        }
    }
}
