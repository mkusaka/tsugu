//! Local Japanese input with explicit, isolated per-client state.
#![forbid(unsafe_code)]
mod composer;
mod dictionary;
mod skk;
pub use composer::*;
pub use dictionary::*;
use skk::Skk;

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

#[derive(Default)]
struct Choices {
    values: Vec<String>,
    index: usize,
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
#[derive(Default)]
struct Standard {
    composer: Composer,
    choices: Choices,
    tail: String,
}
impl Standard {
    fn reset(&mut self) {
        self.composer.clear();
        self.cancel();
    }
    fn cancel(&mut self) {
        self.choices = Choices::default();
        self.tail.clear();
    }
    fn text(&self, mode: Mode, flush: bool) -> (String, usize) {
        if let Some(value) = self.choices.current() {
            return (
                format!("{value}{}", self.tail),
                value.encode_utf16().count(),
            );
        }
        self.composer.render(mode, flush)
    }
    fn convert(&mut self, d: &Dictionary, size: usize, predict: bool) {
        let reading = self.composer.render(Mode::Hiragana, true).0;
        let split = reading
            .char_indices()
            .nth(size.max(1))
            .map_or(reading.len(), |(i, _)| i);
        let (head, tail) = reading.split_at(split);
        self.tail = tail.into();
        let mut values = if predict {
            d.predict(head, 16)
        } else {
            d.convert(head, 16)
        };
        for s in [head.to_owned(), katakana(head)] {
            if !values.contains(&s) {
                values.push(s)
            }
        }
        self.choices = Choices { values, index: 0 };
    }
    fn handle(&mut self, key: Key, mode: Mode, d: &Dictionary, out: &mut Output) {
        let active = !self.composer.raw().is_empty();
        let choosing = self.choices.current().is_some();
        out.handled = true;
        if self.choices.select(key) {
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
                    self.composer.insert(c)
                }
            }
            _ if !active => out.handled = false,
            Key::Space | Key::Tab => self.convert(d, usize::MAX, key == Key::Tab),
            Key::Enter => {
                out.commit = self.text(mode, true).0;
                self.reset();
            }
            Key::Escape | Key::Backspace if choosing => self.cancel(),
            Key::Escape => self.reset(),
            Key::CommitSegment if choosing => {
                out.commit = self.choices.current().unwrap().into();
                self.composer.replace(&self.tail);
                self.cancel();
            }
            Key::Extend | Key::Shrink if choosing => {
                let n = self.composer.render(Mode::Hiragana, true).0.chars().count()
                    - self.tail.chars().count();
                self.convert(
                    d,
                    if key == Key::Extend {
                        n + 1
                    } else {
                        n.saturating_sub(1)
                    },
                    false,
                );
            }
            Key::Backspace => self.composer.backspace(),
            Key::Delete => {
                self.cancel();
                self.composer.delete();
            }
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
        Self {
            engine,
            dictionary,
            mode: Mode::default(),
            standard: Standard::default(),
            skk: Skk::default(),
        }
    }
    pub fn mode(&self) -> Mode {
        self.mode
    }
    pub fn engine(&self) -> Engine {
        self.engine
    }
    /// Consume the latest SKK registration for local persistence.
    pub fn take_registration(&mut self) -> Option<(String, String)> {
        self.skk.registration.take()
    }
    pub fn dictionary(&self) -> &Dictionary {
        &self.dictionary
    }
    pub fn dictionary_mut(&mut self) -> &mut Dictionary {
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
    /// Restore a known reading supplied by the frontend.
    pub fn reconvert(&mut self, reading: &str) -> Output {
        let commit = self.flush();
        self.engine = Engine::Standard;
        self.mode = Mode::Hiragana;
        self.standard.composer.replace(reading);
        let mut out = self.handle(Key::Space);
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
