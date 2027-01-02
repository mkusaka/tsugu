#![forbid(unsafe_code)]
use std::{
    fs::{self, DirBuilder, File},
    io::{self, Write},
    os::unix::{
        fs::{DirBuilderExt, PermissionsExt},
        net::{UnixListener, UnixStream},
    },
    sync::{
        atomic::{AtomicUsize, Ordering},
        Arc, Mutex,
    },
    thread,
    time::{Duration, Instant},
};
use tsugu_completion::{memory::Memory, request_frame, state_dir, Request};
#[path = "tsugud/ranking.rs"]
mod ranking;
#[path = "tsugud/weights.rs"]
mod weights;
use tsugu_input::Dictionary;
use weights::Weights;

struct Server {
    memory: Mutex<Memory>,
    model: Weights,
    kana: Weights,
    ranking: ranking::Ranking,
    dict: Dictionary,
    conversions: AtomicUsize,
    generation: AtomicUsize,
    completion_ms: u64,
    quick_rank: bool,
}
impl Server {
    fn complete(&self, r: &Request, generation: usize, interrupted: &dyn Fn() -> bool) -> String {
        let revoked = || self.generation.load(Ordering::Acquire) != generation;
        let cancelled = || revoked() || interrupted();
        let mut text = self.model.complete(r, &cancelled);
        if text.is_empty() && !revoked() {
            text = tsugu_completion::code::repeat_for(r);
            if text.is_empty() && r.op == "complete" && self.model.peek().is_none() {
                text = tsugu_completion::code::fallback_name(r, &cancelled).unwrap_or_default();
            }
        }
        // A deadline may preserve useful partial output or a local repeat.
        // Reset and unload invalidate both, including a late follower reply.
        if revoked() {
            text.clear();
        }
        text
    }

    fn release_models(&self, defer: Option<Instant>) {
        self.generation.fetch_add(1, Ordering::AcqRel);
        self.ranking.interrupt();
        self.kana.release(Duration::ZERO, defer);
        self.model.release(Duration::ZERO, defer);
    }
}

#[cfg(any(test, all(target_os = "macos", target_arch = "aarch64")))]
mod pressure {
    use super::*;
    static OWNER: std::sync::OnceLock<std::sync::Weak<Server>> = std::sync::OnceLock::new();

    extern "C" fn on_pressure(_: *mut std::ffi::c_void) {
        let _ = std::panic::catch_unwind(|| {
            if let Some(s) = OWNER.get().and_then(std::sync::Weak::upgrade) {
                s.release_models(Some(Instant::now() + Duration::from_secs(30)));
            }
        });
    }

    pub(super) fn callback(server: &Arc<Server>) -> extern "C" fn(*mut std::ffi::c_void) {
        OWNER.get_or_init(|| Arc::downgrade(server));
        on_pressure
    }

    #[cfg(all(target_os = "macos", target_arch = "aarch64"))]
    pub fn monitor(server: &Arc<Server>) -> impl Drop {
        tsugu_apple::monitor_pressure(callback(server))
    }
}

fn answer(s: &Server, r: Request, stream: Option<&UnixStream>, started: Instant) -> Option<String> {
    let mut outcome = "other";
    answer_with_outcome(s, r, stream, started, &mut outcome)
}

fn answer_with_outcome(
    s: &Server,
    r: Request,
    stream: Option<&UnixStream>,
    started: Instant,
    outcome: &mut &'static str,
) -> Option<String> {
    if r.scope.is_empty()
        || r.language.is_empty()
        || r.scope.len() > 512
        || r.language.len() > 128
        || r.prefix.len() > 32768
        || r.suffix.len() > 16384
        || r.context.len() > 1024
        || r.symbols.len() > 4096
        || r.value.len() > 8192
    {
        return None;
    }
    let generation = s.generation.load(Ordering::Acquire);
    let revoked = || s.generation.load(Ordering::Acquire) != generation;
    if r.op == "unload" {
        s.release_models(None);
        return Some(String::new());
    }
    if r.op == "warm" {
        s.kana.get();
        s.model.get();
        return Some(String::new());
    }
    if r.op == "status" {
        return Some(serde_json::json!({"completion":s.model.peek().is_some(),"conversion":s.kana.peek().is_some()}).to_string());
    }
    let disconnected = |stream: Option<&UnixStream>| {
        let Some(mut stream) = stream else {
            return false;
        };
        let mut buf = [0; 1];
        !matches!(std::io::Read::read(&mut stream,&mut buf),Err(e) if e.kind()==io::ErrorKind::WouldBlock)
    };
    let interrupted = || {
        started.elapsed() > Duration::from_millis(s.completion_ms)
            || s.conversions.load(Ordering::Acquire) > 0
            || disconnected(stream)
    };
    let background = r.op == "offer_async";
    let offer = background || r.op == "offer";
    if offer || r.op == "convert" {
        if offer && r.language != "kana" {
            return None;
        }
        let encode = |order: Vec<String>, extra: Option<String>| {
            if offer {
                serde_json::to_string(&(order, extra)).ok()
            } else {
                serde_json::to_string(&order).ok()
            }
        };
        if r.value.is_empty() || r.value.len() > 1024 {
            return None;
        }
        // Late generation may only add an unselected item to a live panel.
        // Foreground ranking preempts it, and it never blocks code completion.
        let ticket = if background {
            Some(s.ranking.background())
        } else {
            s.ranking.interrupt();
            None
        };
        struct Priority<'a>(&'a AtomicUsize);
        impl Drop for Priority<'_> {
            fn drop(&mut self) {
                self.0.fetch_sub(1, Ordering::AcqRel);
            }
        }
        let _priority = (!background).then(|| {
            s.conversions.fetch_add(1, Ordering::AcqRel);
            Priority(&s.conversions)
        });
        const RANK_LIMIT: usize = 8;
        let mut candidates = s.dict.convert(&r.value, RANK_LIMIT);
        // Return an explicit personal choice before spending the interactive
        // deadline on inference. It must exist in the current lexicon.
        let preference = Request {
            op: "correct".into(),
            scope: r.scope.clone(),
            language: r.language.clone(),
            prefix: r.value.clone(),
            context: r.context.clone(),
            ..Default::default()
        };
        // Drop the history lock before a second dictionary lookup. The
        // standard IME presents up to 16 conversions, including choices
        // outside the smaller model ranking window.
        let learned = s.memory.lock().ok()?.apply(&preference).ok()?;
        let choice = match learned {
            Some(value) if !candidates.contains(&value) => {
                let current = s.dict.convert(&r.value, 16);
                if current.contains(&value) {
                    Some(value)
                } else {
                    // A removed winner must not mask other valid preferences.
                    s.memory
                        .lock()
                        .ok()?
                        .preferred_in(&preference, &current)
                        .ok()?
                }
            }
            other => other,
        };
        if let Some(value) = choice {
            if revoked() {
                return None;
            }
            if let Some(index) = candidates.iter().position(|s| s == &value) {
                candidates[..=index].rotate_right(1);
            } else {
                candidates.truncate(RANK_LIMIT - 1);
                candidates.insert(0, value);
            }
            *outcome = "learned";
            return encode(candidates, None);
        }
        // Quick conversion can only reorder existing entries. A singleton
        // needs neither a lazy model load nor a place on the ranking queue.
        // Offers and full conversion can still add a new surface.
        if s.quick_rank && !offer && candidates.len() == 1 {
            *outcome = "fixed";
            return encode(candidates, None);
        }
        // Leave transport and main-thread delivery time within the IMK's 50 ms budget.
        let deadline = started + Duration::from_millis(if background { 500 } else { 40 });
        let ranked = s
            .kana
            .get()
            .and_then(|model| {
                // Only the request thread may read this socket. Duplicated file
                // descriptors would share the reader's nonblocking mode.
                let stopped = Arc::new(std::sync::atomic::AtomicBool::new(false));
                let flag = stopped.clone();
                let work_ticket = ticket.clone();
                let mut options = candidates.clone();
                let quick_rank = s.quick_rank;
                s.ranking.wait(
                    ticket.as_ref(),
                    deadline,
                    || {
                        if revoked()
                            || ticket.as_ref().is_some_and(|t| t.cancelled())
                            || disconnected(stream)
                        {
                            stopped.store(true, Ordering::Release);
                            return true;
                        }
                        false
                    },
                    move || {
                        let cancelled = || {
                            Instant::now() >= deadline
                                || flag.load(Ordering::Acquire)
                                || work_ticket.as_ref().is_some_and(|t| t.cancelled())
                        };
                        if cancelled() {
                            return None;
                        }
                        let scoped = model.scoped(&r.scope, &r.language);
                        if offer {
                            let extra = scoped
                                .offer(&r.prefix, &r.value, &cancelled)
                                .filter(|text| !options.contains(text));
                            return Some((options, extra));
                        }
                        // Optional single-prefill policy. A confident first token
                        // can promote one existing candidate, never insert text.
                        if quick_rank {
                            if let Some(i) = scoped
                                .confident_candidate(&r.prefix, &r.value, &options, &cancelled)
                            {
                                options[..=i].rotate_right(1);
                            }
                            return Some((options, None));
                        }
                        if let Ok(v) = scoped
                            .convert_with_candidates(&r.prefix, &r.value, 24, &options, &cancelled)
                        {
                            if !v.is_empty()
                                && !v.chars().any(char::is_control)
                                && !options.contains(&v)
                            {
                                options.push(v)
                            }
                        }
                        scoped
                            .rerank(&r.prefix, &r.value, &options, &cancelled)
                            .ok()
                            .map(|order| (order, None))
                    },
                )
            })
            .filter(|_| !revoked());
        // A returned worker result can be an abstention. Count that separately
        // from the dictionary fallback when no result arrived before expiry.
        *outcome = if ranked.is_some() {
            "returned"
        } else {
            "fallback"
        };
        let ranked = ranked.unwrap_or((candidates, None));
        return encode(ranked.0, ranked.1);
    }
    let memory = s.memory.lock().ok()?;
    if r.op == "reset" {
        // Serialize the generation boundary with history removal. A worker
        // still tokenizing must observe revocation even if it obtains a new
        // model cache lease only after the old one has been cleared.
        s.generation.fetch_add(1, Ordering::AcqRel);
        s.ranking.interrupt();
        s.model.reset_answers();
        for m in [s.kana.peek(), s.model.peek()].into_iter().flatten() {
            m.scoped(&r.scope, &r.language).clear();
        }
    }
    let v = memory.apply(&r).ok()?;
    drop(memory);
    let completion = matches!(r.op.as_str(), "complete" | "preview");
    if completion && revoked() {
        return Some(String::new());
    }
    if let Some(mut v) = v {
        if completion {
            v.truncate(tsugu_completion::code::history_cut(&v, &r.suffix));
        }
        return Some(v);
    }
    match r.op.as_str() {
        "complete" | "preview" => Some(s.complete(&r, generation, &interrupted)),
        "correct" => Some(String::new()),
        _ => None,
    }
}
fn serve(s: &Server, mut client: UnixStream, started: Instant) -> io::Result<()> {
    let deadline = started + Duration::from_secs(2);
    client.set_write_timeout(Some(Duration::from_secs(1)))?;
    let request = serde_json::from_slice(&request_frame(&client, deadline)?)?;
    let result = answer(s, request, Some(&client), started);
    client.set_nonblocking(false)?;
    let mut bytes = serde_json::to_vec(&result)?;
    if bytes.len() > 65534 {
        bytes = b"null".to_vec()
    }
    bytes.push(b'\n');
    client.write_all(&bytes)
}
fn main() -> Result<(), Box<dyn std::error::Error>> {
    let dir = state_dir()?;
    if !dir.exists() {
        DirBuilder::new().mode(0o700).create(&dir)?
    }
    let meta = dir.symlink_metadata()?;
    if !meta.is_dir() || meta.permissions().mode() & 0o077 != 0 {
        return Err("Expected a private state directory".into());
    }
    for name in [
        "daemon.lock",
        "history.db",
        "history.db-journal",
        "history.db-wal",
        "history.db-shm",
    ] {
        if dir.join(name).is_symlink() {
            return Err("Unexpected state link".into());
        }
    }
    let lock = File::options()
        .append(true)
        .create(true)
        .open(dir.join("daemon.lock"))?;
    lock.try_lock()?;
    let path = dir.join("tsugu.sock");
    if path.exists() {
        use std::os::unix::fs::FileTypeExt;
        if !path.symlink_metadata()?.file_type().is_socket() {
            return Err("Unexpected socket file type".into());
        }
        fs::remove_file(&path)?;
    }
    let dict = Dictionary::from_profile(&dir)?;
    let s = Arc::new(Server {
        memory: Mutex::new(Memory::open(&dir.join("history.db"))?),
        model: Weights::new("TSUGU_MODEL", dir.join("model.gguf")),
        ranking: ranking::Ranking::new()?,
        kana: Weights::new("TSUGU_KANA_MODEL", dir.join("kana.gguf")),
        dict,
        conversions: AtomicUsize::new(0),
        generation: AtomicUsize::new(0),
        quick_rank: std::env::var("TSUGU_QUICK_RANK").as_deref() == Ok("1"),
        completion_ms: std::env::var("TSUGU_COMPLETION_MS")
            .ok()
            .and_then(|v| v.parse::<u64>().ok())
            .unwrap_or(800)
            .clamp(10, 10000),
    });
    #[cfg(all(target_os = "macos", target_arch = "aarch64"))]
    let _monitor = pressure::monitor(&s);
    if std::env::var("TSUGU_LAZY_MODELS").as_deref() != Ok("1") {
        s.model.get();
        s.kana.get();
    }
    if let Some(seconds) = std::env::var("TSUGU_IDLE_SECONDS")
        .ok()
        .and_then(|v| v.parse::<u64>().ok())
        .filter(|n| *n > 0)
    {
        let idle = Duration::from_secs(seconds);
        let weak = Arc::downgrade(&s);
        thread::spawn(move || loop {
            thread::sleep(idle.min(Duration::from_secs(60)));
            let Some(s) = weak.upgrade() else { break };
            s.model.evict(idle);
            s.kana.evict(idle);
        });
    }
    if std::env::args().nth(1).as_deref() == Some("--stdio") {
        use std::io::{BufRead, Read};
        let diagnostic = std::env::args().nth(2).as_deref() == Some("--rank-outcomes");
        let mut stdin = io::stdin().lock();
        let mut buf = Vec::new();
        loop {
            buf.clear();
            if stdin.by_ref().take(65536).read_until(b'\n', &mut buf)? == 0 {
                break;
            }
            if buf.pop() != Some(b'\n') {
                return Err("invalid frame".into());
            }
            let mut outcome = "other";
            let response = serde_json::from_slice(&buf)
                .ok()
                .and_then(|r| answer_with_outcome(&s, r, None, Instant::now(), &mut outcome));
            let mut out = io::stdout().lock();
            if diagnostic {
                serde_json::to_writer(&mut out, &(outcome, response))?;
            } else {
                serde_json::to_writer(&mut out, &response)?;
            }
            out.write_all(b"\n")?;
            out.flush()?;
        }
        return Ok(());
    }
    let listener = UnixListener::bind(path)?;
    // A bounded worker pool limits outstanding sockets and avoids spawning on every keystroke.
    let (tx, rx) = std::sync::mpsc::sync_channel::<(UnixStream, Instant)>(16);
    let rx = Arc::new(Mutex::new(rx));
    for _ in 0..6 {
        let (s, rx) = (s.clone(), rx.clone());
        thread::spawn(move || loop {
            let next = rx.lock().expect("queue").recv();
            let Ok((conn, started)) = next else { break };
            let _ = serve(&s, conn, started);
        });
    }
    for conn in listener.incoming() {
        let _ = tx.try_send((conn?, Instant::now()));
    }
    Ok(())
}
