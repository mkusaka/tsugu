//! Portable part of the InputMethodKit adapter. No document or key logging.
#![forbid(unsafe_code)]

use std::sync::mpsc::{self, Receiver, SyncSender, TryRecvError};
use std::time::{Duration, Instant};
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

type Job = (Context, mpsc::Sender<String>);

/// A bounded queue, shared by all sessions. The IME thread never waits on IPC.
#[derive(Clone)]
pub struct Worker(SyncSender<Job>);

pub struct Pending {
    context: Context,
    deadline: Instant,
    reply: Receiver<String>,
}

impl Worker {
    pub fn new(request: impl Fn(&Context) -> String + Send + 'static) -> Self {
        let (send, recv) = mpsc::sync_channel::<Job>(1);
        std::thread::spawn(move || {
            for (context, reply) in recv {
                let _ = reply.send(request(&context));
            }
        });
        Self(send)
    }

    pub fn submit(&self, context: Context) -> Option<Pending> {
        if context.scope.is_empty() || context.prefix.trim().is_empty() {
            return None;
        }
        let (send, reply) = mpsc::channel();
        self.0.try_send((context.clone(), send)).ok()?;
        Some(Pending {
            context,
            reply,
            deadline: Instant::now() + Duration::from_millis(300),
        })
    }
}

pub enum Poll {
    Wait,
    Ready(Context, String),
    Cancelled,
}

impl Pending {
    pub fn poll(&self) -> Poll {
        if Instant::now() >= self.deadline {
            return Poll::Cancelled;
        }
        match self.reply.try_recv() {
            Err(TryRecvError::Empty) => Poll::Wait,
            Ok(s) if !s.trim().is_empty() && s.len() <= 4096 && !s.contains('\0') => {
                Poll::Ready(self.context.clone(), s)
            }
            _ => Poll::Cancelled,
        }
    }
}
