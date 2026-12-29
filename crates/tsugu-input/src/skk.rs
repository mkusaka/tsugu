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
    pub(super) registration: Option<(String, String)>,
    state: State,
    stem: Composer,
    ending: Composer,
    entry: Composer,
    choices: Choices,
    lookup: String,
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
            State::Reading | State::Okuri => format!("▽{}", self.text(mode, false)),
            State::Choosing => format!("▼{}", self.text(mode, false)),
            State::Register => format!("[{}]{}", self.lookup, self.entry.render(mode, false).0),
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
        self.choices.values = d
            .exact(&self.lookup)
            .iter()
            .map(|w| w.surface.clone())
            .collect();
        if !self.lookup.is_empty() && self.lookup.chars().all(|c| c.is_ascii_digit()) {
            for alphabet in ["０１２３４５６７８９", "〇一二三四五六七八九"] {
                self.choices.values.push(
                    self.lookup
                        .bytes()
                        .map(|b| alphabet.chars().nth((b - b'0') as usize).unwrap())
                        .collect(),
                )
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
            let suffix = self.ending.render(Mode::Hiragana, false).0;
            let mut stem = self.stem.render(Mode::Hiragana, true).0;
            stem.push_str(&suffix);
            self.stem.replace(&stem);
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
            if matches!(key, Key::Escape | Key::Backspace) {
                self.cancel();
                return;
            }
            if matches!(key, Key::Char(_)) {
                out.commit = self.flush(*mode)
            }
        }
        if self.state == State::Register {
            match key {
                Key::Char(c) if !c.is_control() => self.entry.insert(c),
                Key::Space => self.entry.insert(' '),
                Key::Backspace if !self.entry.raw().is_empty() => self.entry.backspace(),
                Key::Escape | Key::Backspace => self.cancel(),
                Key::Enter if !self.entry.raw().is_empty() => {
                    let surface = self.entry.render(*mode, true).0;
                    d.insert(&self.lookup, &surface, 0);
                    self.registration = Some((self.lookup.clone(), surface));
                    out.commit = self.flush(*mode);
                }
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
            Key::Char(c) if !c.is_control() => {
                if c.is_ascii_uppercase() {
                    match self.state {
                        State::Direct => {
                            out.commit.push_str(&self.flush(*mode));
                            self.state = State::Reading;
                        }
                        State::Reading if !self.stem.raw().is_empty() => self.state = State::Okuri,
                        _ => {}
                    }
                }
                let c = c.to_ascii_lowercase();
                if self.state == State::Okuri {
                    self.ending.insert(c);
                    if !self.ending.pending() {
                        self.search(d)
                    }
                } else {
                    self.stem.insert(c);
                    if self.state == State::Direct {
                        out.commit.push_str(&self.stem.drain_ready(*mode))
                    }
                }
            }
            Key::Space if self.state == State::Reading && !self.stem.raw().is_empty() => {
                self.search(d)
            }
            _ if self.state == State::Direct && self.stem.raw().is_empty() => out.handled = false,
            Key::Enter => out.commit = self.flush(*mode),
            Key::Escape => self.reset(),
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
