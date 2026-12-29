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
        102 | 109 => Key::Mode(Mode::Ascii),
        104 | 97 => Key::Mode(Mode::Hiragana),
        98 => Key::Mode(Mode::Katakana),
        36 | 76 => Key::Enter,
        48 if !shift => Key::Tab,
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

#[derive(Debug, PartialEq, Eq, Clone)]
pub struct Context {
    pub scope: String,
    pub caret: usize,
    pub prefix: String,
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
        let (send, recv) = mpsc::sync_channel::<Job>(1);
        std::thread::spawn(move || {
            for (context, reply, ticket, deadline) in recv {
                if !ticket.active() || Instant::now() >= deadline {
                    continue;
                }
                let result = request(&context);
                if ticket.publish() {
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
    use std::io::Write;
    use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt, PermissionsExt};
    if [reading, surface]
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
    let mut file = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .mode(0o600)
        .open(path)?;
    if file.metadata()?.permissions().mode() & 0o077 != 0 {
        return Err(std::io::ErrorKind::PermissionDenied.into());
    }
    file.write_all(format!("{reading}\t0\t0\t0\t{surface}\n").as_bytes())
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
