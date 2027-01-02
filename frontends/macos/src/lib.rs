//! Portable part of the InputMethodKit adapter. No document or key logging.
#![forbid(unsafe_code)]

mod ticket;
use std::sync::mpsc::{self, Receiver, SyncSender, TryRecvError};
use std::sync::Arc;
use std::time::{Duration, Instant};
use ticket::Ticket;
use tsugu_input::{Engine, Key, Mode};

pub const SHIFT: usize = 1 << 17;
pub const CONTROL: usize = 1 << 18;
pub const OPTION: usize = 1 << 19;
pub const COMMAND: usize = 1 << 20;

/// Ignore device-specific bits and the Caps Lock state when matching
/// shortcuts. The actual text still comes from the event unchanged.
pub fn shortcut_modifiers(flags: usize) -> usize {
    const CAPS_LOCK: usize = 1 << 16;
    (flags & 0xffff_0000) & !CAPS_LOCK
}

/// Only consume known shortcuts. Do not truncate multi-character input.
pub fn translate(code: u16, flags: usize, characters: &str) -> Option<Key> {
    if flags & (COMMAND | OPTION) != 0 {
        return None;
    }
    let shift = flags & SHIFT != 0;
    if flags & CONTROL != 0 {
        return match (code, shift) {
            (38, true) => Some(Key::Engine(Engine::Standard)),
            (1, true) => Some(Key::Engine(Engine::Skk)),
            (36, false) => Some(Key::CommitSegment),
            _ => None,
        };
    }
    Some(match code {
        // Shift+Return and Shift+F10 are application shortcuts, not a
        // request to commit the selected candidate. Keep shifted cycling
        // keys out of conversion and selection replacement as well.
        36 | 76 | 48 | 49 | 97 | 98 | 102 | 104 | 109 | 125 | 126 if shift => return None,
        102 | 109 => Key::Mode(Mode::Ascii),
        104 | 97 => Key::Mode(Mode::Hiragana),
        98 => Key::Mode(Mode::Katakana),
        36 | 76 => Key::Enter,
        48 => Key::Tab,
        49 => Key::Space,
        51 => Key::Backspace,
        53 => Key::Escape,
        117 => Key::Delete,
        123 if shift => Key::Shrink,
        124 if shift => Key::Extend,
        123 => Key::Left,
        124 => Key::Right,
        125 => Key::Down,
        126 => Key::Up,
        _ => {
            let mut chars = characters.chars();
            let c = chars.next()?;
            if c.is_control() || ('\u{f700}'..='\u{f8ff}').contains(&c) || chars.next().is_some() {
                return None;
            }
            Key::Char(c)
        }
    })
}

/// Unassigned navigation must not move the host caret or switch fields
/// behind an active composition. Also keep a bare, unassigned Space from
/// inserting host text inside a pending SKK ending or empty reading.
pub fn keep_marked_navigation(
    key: Key,
    flags: usize,
    marked: bool,
    output: &tsugu_input::Output,
) -> bool {
    marked
        && !output.handled
        && !output.preedit.is_empty()
        && output.commit.is_empty()
        && flags & (COMMAND | OPTION | CONTROL | SHIFT) == 0
        && matches!(
            key,
            Key::Left | Key::Right | Key::Up | Key::Down | Key::Tab | Key::Space
        )
}

#[derive(Debug, PartialEq, Eq, Clone)]
pub struct Context {
    pub scope: String,
    pub caret: usize,
    pub prefix: String,
    pub suffix: String,
}

/// Split a bounded IMK reply only at an observed grapheme boundary.
/// A replacement character may be a surrogate cut by the host. Decline
/// the preview without requesting a wider range or normalizing the text.
pub fn split_context(mut text: String, left: usize, right: usize) -> Option<(String, String)> {
    use unicode_segmentation::UnicodeSegmentation;
    if !(1..=128).contains(&left)
        || right > 64
        || text.len() > (left + right) * 3
        || text.contains('\u{fffd}')
    {
        return None;
    }
    let boundary = tsugu_input::utf16_to_byte(&text, left)?;
    if text[boundary..].encode_utf16().count() != right
        || (right != 0 && !text.grapheme_indices(true).any(|(i, _)| i == boundary))
    {
        return None;
    }
    let suffix = text.split_off(boundary);
    Some((text, suffix))
}

impl Context {
    /// Reject a new client or moved caret before requesting any document text.
    pub fn same_anchor(&self, scope: &str, caret: usize) -> bool {
        self.scope == scope && self.caret == caret && caret != 0
    }

    /// Keep both joins at grapheme boundaries. For example, inserting a
    /// standalone CR before a host LF would place the caret inside CRLF.
    /// Check the actual acceptance length against the already bounded text.
    pub fn allows_insertion(&self, insertion: &str) -> bool {
        use unicode_segmentation::UnicodeSegmentation;
        if insertion.is_empty() {
            return false;
        }
        let joined = format!("{}{insertion}{}", self.prefix, self.suffix);
        let left = self.prefix.len();
        let right = left + insertion.len();
        let mut boundaries = joined.grapheme_indices(true).map(|(i, _)| i);
        boundaries.find(|&i| i >= left) == Some(left)
            && (self.suffix.is_empty() || boundaries.find(|&i| i >= right) == Some(right))
    }

    /// A delayed main-thread timer cannot extend the acceptance window.
    pub fn preview_valid(&self, current: Option<&Self>, elapsed: Duration) -> bool {
        self.caret != 0 && elapsed < Duration::from_secs(5) && current == Some(self)
    }
}

type Job = (Context, mpsc::Sender<String>, Arc<Ticket>, Instant);

/// A bounded queue, shared by all sessions. The IME thread never waits on IPC.
#[derive(Clone)]
pub struct Worker(SyncSender<Job>);

pub struct Pending {
    context: Context,
    deadline: Instant,
    reply: Receiver<String>,
    ticket: Arc<Ticket>,
}

impl Worker {
    pub fn new(request: impl Fn(&Context) -> String + Send + 'static) -> Self {
        Self::cancellable(move |context, _| request(context))
    }

    /// Poll the supplied predicate during long operations. Dropping a pending
    /// request releases the worker for the next client. The timeout includes
    /// queueing, even if the client never calls `Pending::poll`.
    ///
    /// ```
    /// use std::{sync::mpsc, thread, time::Duration};
    /// use tsugu_ime::{Context, Worker};
    /// let (events, received) = mpsc::channel();
    /// let worker = Worker::cancellable(move |ctx, cancelled| {
    ///     events.send(ctx.prefix.clone()).unwrap();
    ///     if ctx.prefix != "next" {
    ///         while !cancelled() { thread::sleep(Duration::from_millis(1)); }
    ///     }
    ///     "reply".into()
    /// });
    /// let context = |prefix: &str| Context {
    ///     prefix: prefix.into(), scope: "test".into(), suffix: String::new(), caret: 1,
    /// };
    /// let wait = || received.recv_timeout(Duration::from_secs(3)).unwrap();
    /// let pending = worker.submit_for(context("drop"), Duration::from_secs(30)).unwrap();
    /// assert_eq!(wait(), "drop");
    /// drop(pending);
    /// let expired = worker.submit_for(context("expire"), Duration::from_millis(250)).unwrap();
    /// assert_eq!(wait(), "expire");
    /// let next = worker.submit_for(context("next"), Duration::from_secs(5)).unwrap();
    /// assert_eq!(wait(), "next");
    /// assert!(matches!(expired.poll(), tsugu_ime::Poll::Cancelled));
    /// ```
    pub fn cancellable(
        request: impl Fn(&Context, &dyn Fn() -> bool) -> String + Send + 'static,
    ) -> Self {
        let (send, recv) = mpsc::sync_channel::<Job>(1);
        std::thread::spawn(move || {
            for (context, reply, ticket, deadline) in recv {
                let cancelled = || !ticket.active() || Instant::now() >= deadline;
                if cancelled() {
                    continue;
                }
                let result = request(&context, &cancelled);
                if !cancelled() && ticket.publish() {
                    let _ = reply.send(result);
                }
            }
        });
        Self(send)
    }

    pub fn submit(&self, context: Context) -> Option<Pending> {
        self.submit_for(context, Duration::from_millis(300))
    }

    pub fn submit_for(&self, context: Context, timeout: Duration) -> Option<Pending> {
        if context.scope.is_empty() || context.prefix.trim().is_empty() {
            return None;
        }
        let (send, reply) = mpsc::channel();
        let ticket = Arc::new(Ticket::default());
        let deadline = Instant::now().checked_add(timeout)?;
        self.0
            .try_send((context.clone(), send, ticket.clone(), deadline))
            .ok()?;
        Some(Pending {
            context,
            reply,
            ticket,
            deadline,
        })
    }
}

pub enum Poll {
    Wait,
    Ready(Context, String),
    Cancelled,
}

impl Drop for Pending {
    fn drop(&mut self) {
        self.ticket.cancel()
    }
}

impl Pending {
    pub fn poll(&self) -> Poll {
        if Instant::now() >= self.deadline {
            self.ticket.cancel();
            return Poll::Cancelled;
        }
        match self.reply.try_recv() {
            Err(TryRecvError::Empty) => Poll::Wait,
            Ok(s)
                if self.ticket.consume()
                    && !s.trim().is_empty()
                    && s.len() <= 4096
                    && !s.contains('\0') =>
            {
                Poll::Ready(self.context.clone(), s)
            }
            _ => Poll::Cancelled,
        }
    }
}

/// Store only explicit SKK registrations. No raw keystrokes or document context.
pub fn persist_registration(
    base: &std::path::Path,
    reading: &str,
    surface: &str,
) -> std::io::Result<()> {
    persist_registration_with_okuri(base, reading, surface, "")
}

/// Keep the ordinary registration last so older appends can still
/// recognize an immediate repeat using only the final five-field row.
pub fn persist_registration_with_okuri(
    base: &std::path::Path,
    reading: &str,
    surface: &str,
    suffix: &str,
) -> std::io::Result<()> {
    use std::io::Write;
    use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt, PermissionsExt};
    if suffix.contains(char::is_control)
        || (!suffix.is_empty() && !reading.ends_with(|c: char| c.is_ascii_lowercase()))
        || [reading, surface]
            .into_iter()
            .any(|s| s.is_empty() || s.contains(char::is_control))
    {
        return Err(std::io::ErrorKind::InvalidInput.into());
    }
    if !base.exists() {
        std::fs::DirBuilder::new()
            .mode(0o700)
            .recursive(true)
            .create(base)?;
    }
    if base.is_symlink() || base.metadata()?.permissions().mode() & 0o077 != 0 {
        return Err(std::io::ErrorKind::PermissionDenied.into());
    }
    let path = base.join("registered.tsv");
    if path.is_symlink() {
        return Err(std::io::ErrorKind::PermissionDenied.into());
    }
    use std::os::unix::fs::FileExt;
    let mut file = std::fs::OpenOptions::new()
        .create(true)
        .read(true)
        .append(true)
        .mode(0o600)
        .open(path)?;
    let metadata = file.metadata()?;
    if !metadata.is_file() || metadata.permissions().mode() & 0o077 != 0 {
        return Err(std::io::ErrorKind::PermissionDenied.into());
    }
    let mut row = if suffix.is_empty() {
        format!("{reading}\t0\t0\t0\t{surface}\n")
    } else {
        format!("#okuri-v1\t{reading}\t{suffix}\t{surface}\n{reading}\t0\t0\t0\t{surface}\n")
    };
    // Read at most one record plus its delimiter. An immediately repeated
    // registration is already the newest, even across process restarts.
    let size = metadata.len().min(row.len() as u64 + 1);
    if size != 0 {
        let mut tail = vec![0; size as usize];
        file.read_exact_at(&mut tail, metadata.len() - size)?;
        if tail.strip_prefix(b"\n").unwrap_or(&tail) == row.as_bytes() {
            return Ok(());
        }
        // Preserve interrupted data and isolate the next complete row.
        if !tail.ends_with(b"\n") {
            row.insert(0, '\n');
        }
    }
    file.write_all(row.as_bytes())
}

/// No wildcard scopes. An absent bundle ID, selection or secure field cancels completion.
pub fn can_read_context(
    secure: bool,
    allow: &[String],
    scope: &str,
    caret: usize,
    selection: usize,
) -> bool {
    !secure
        && !scope.is_empty()
        && allow.iter().any(|id| id == scope)
        && selection == 0
        && (1..isize::MAX as usize).contains(&caret)
}

/// Refuse untrusted or stale clients. IMK and Workspace IDs must agree.
pub fn allowed(secure: bool, allow: &[String], client: &str, frontmost: Option<&str>) -> bool {
    !secure
        && !client.is_empty()
        && client != "*"
        && Some(client) == frontmost
        && allow.iter().any(|id| id == client)
}

/// AppKit treats Unicode line and paragraph separators as hard breaks
/// even though neither code point is a control character.
pub fn single_line_preview(text: &str) -> bool {
    text.len() <= 512
        && !text
            .chars()
            .any(|c| c.is_control() || matches!(c, '\u{2028}' | '\u{2029}'))
}

/// Use a panel only if the entire suggestion fits on the same visible screen.
/// The normal candidate window handles multiline or off-screen results.
pub fn fits_screen(frame: [f64; 4], screen: [f64; 4]) -> bool {
    let [x, y, w, h] = frame;
    let [left, bottom, width, height] = screen;
    frame.iter().chain(&screen).all(|a| a.is_finite())
        && w > 0.0
        && (8.0..=100.0).contains(&h)
        && x >= left
        && y >= bottom
        && x + w <= left + width
        && y + h <= bottom + height
}

pub fn deadline_ms(input: Option<&str>) -> u64 {
    input
        .and_then(|s| s.parse::<u64>().ok())
        .unwrap_or(300)
        .clamp(10, 10000)
}

fn read_policy(base: &std::path::Path, file: &str) -> String {
    use std::os::unix::fs::PermissionsExt;
    let Ok(dir) = base.symlink_metadata() else {
        return String::new();
    };
    let path = base.join(file);
    let Ok(meta) = path.symlink_metadata() else {
        return String::new();
    };
    if !dir.is_dir()
        || dir.permissions().mode() & 0o077 != 0
        || !meta.is_file()
        || meta.len() > 65536
        || meta.permissions().mode() & 0o022 != 0
    {
        return String::new();
    }
    std::fs::read_to_string(path).unwrap_or_default()
}

pub fn read_allowlist(base: &std::path::Path, file: &str) -> Vec<String> {
    read_policy(base, file)
        .lines()
        .map(str::trim)
        .filter(|s| {
            !s.is_empty()
                && s.bytes()
                    .all(|c| c.is_ascii_alphanumeric() || c == b'.' || c == b'-')
        })
        .map(str::to_owned)
        .collect()
}

/// Startup-only preferences. They never grant document or learning access.
#[derive(Default)]
pub struct InputProfiles(std::collections::BTreeMap<String, (Engine, Mode)>);

impl InputProfiles {
    pub fn load(base: &std::path::Path) -> Self {
        Self::parse(&read_policy(base, "input-profiles.tsv")).unwrap_or_default()
    }

    fn parse(data: &str) -> Option<Self> {
        let mut profiles = Self::default();
        for row in data.lines() {
            if row.is_empty() || row.starts_with('#') {
                continue;
            }
            let mut fields = row.split('\t');
            let id = fields.next()?;
            if id.len() > 255
                || !id.contains('.')
                || !id.split('.').all(|part| {
                    !part.is_empty() && part.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'-')
                })
            {
                return None;
            }
            let engine = match fields.next()? {
                "standard" => Engine::Standard,
                "skk" => Engine::Skk,
                _ => return None,
            };
            let mode = match fields.next()? {
                "hiragana" => Mode::Hiragana,
                "katakana" => Mode::Katakana,
                "ascii" => Mode::Ascii,
                _ => return None,
            };
            if fields.next().is_some() || profiles.0.insert(id.into(), (engine, mode)).is_some() {
                return None;
            }
        }
        Some(profiles)
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// Build a fresh session so no previous preedit, pending selection or
    /// conversion cache can follow the profile into another client.
    pub fn start(
        &self,
        scope: &str,
        foreground: Option<&str>,
        secure: bool,
        dictionary: &tsugu_input::Dictionary,
    ) -> Option<tsugu_input::Session> {
        if secure || foreground != Some(scope) {
            return None;
        }
        let &(engine, mode) = self.0.get(scope)?;
        let mut session = tsugu_input::Session::new(engine, dictionary.clone());
        session.handle(Key::Mode(mode));
        Some(session)
    }
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Selection {
    pub scope: String,
    pub start: usize,
    pub text: String,
}

pub fn valid_selection(start: usize, len: usize, doc: isize) -> bool {
    (1..=128).contains(&len)
        && (1..isize::MAX).contains(&doc)
        && start
            .checked_add(len)
            .is_some_and(|end| end <= doc as usize)
}

/// Keep the selected range untouched until explicit acceptance.
pub struct Reconversion {
    original: Selection,
    session: tsugu_input::Session,
}

impl Reconversion {
    /// Consume cancellation before forwarding keys to the host. Both
    /// deletion keys would otherwise erase the still-selected original.
    pub fn is_cancel(key: Key) -> bool {
        matches!(key, Key::Escape | Key::Backspace | Key::Delete)
    }

    /// Refuse a changed selection before asking IMK for the selected text.
    pub fn same_range(&self, scope: &str, location: usize, length: usize) -> bool {
        self.original.scope == scope
            && self.original.start == location
            && self.original.text.encode_utf16().count() == length
    }

    pub fn begin(
        selection: Selection,
        dictionary: tsugu_input::Dictionary,
    ) -> Option<(Self, tsugu_input::Output)> {
        if selection.scope.is_empty()
            || selection.text.trim().is_empty()
            || selection.text.contains(char::is_control)
            || selection
                .text
                .contains(['\u{2028}', '\u{2029}', '\u{fffd}'])
            || selection.text.encode_utf16().count() > 128
        {
            return None;
        }
        let mut session = tsugu_input::Session::new(Engine::Standard, dictionary);
        let out = session.reconvert(&selection.text);
        if out.candidates.is_empty() {
            return None;
        }
        Some((
            Self {
                original: selection,
                session,
            },
            out,
        ))
    }
    pub fn handle(&mut self, selection: &Selection, key: Key) -> Option<tsugu_input::Output> {
        if selection != &self.original
            || !matches!(
                key,
                Key::Up | Key::Down | Key::Space | Key::Enter | Key::Select(_)
            )
        {
            return None;
        }
        let out = self.session.handle(key);
        out.handled.then_some(out)
    }
}

/// Partial acceptance consumes one extended grapheme from a suggestion.
pub fn accepted_text(text: &str, partial: bool) -> &str {
    use unicode_segmentation::UnicodeSegmentation;
    if partial {
        text.graphemes(true).next().unwrap_or_default()
    } else {
        text
    }
}
