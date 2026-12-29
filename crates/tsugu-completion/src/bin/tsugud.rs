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
        Arc, Mutex, OnceLock,
    },
    thread,
    time::{Duration, Instant},
};
use tsugu_completion::{frame, memory::Memory, state_dir, Request};
use tsugu_inference::Model;
use tsugu_input::Dictionary;

struct Server {
    memory: Mutex<Memory>,
    model: OnceLock<Model>,
    kana: OnceLock<Model>,
    dict: Dictionary,
    active: AtomicUsize,
}
fn answer(s: &Server, r: Request, stream: &UnixStream) -> Option<String> {
    if r.scope.is_empty()
        || r.language.is_empty()
        || r.scope.len() > 512
        || r.language.len() > 128
        || r.prefix.len() > 32768
        || r.suffix.len() > 16384
        || r.value.len() > 8192
    {
        return None;
    }
    let started = Instant::now();
    let cancelled = || {
        if started.elapsed() > Duration::from_millis(if r.op == "convert" { 50 } else { 800 }) {
            return true;
        }
        let mut buf = [0; 1];
        !matches!(std::io::Read::read(&mut &*stream,&mut buf),Err(e) if e.kind()==io::ErrorKind::WouldBlock)
    };
    if r.op == "convert" {
        let candidates = s.dict.convert(&r.value, 8);
        let ranked = s
            .kana
            .get()
            .and_then(|m| m.rerank(&r.prefix, &r.value, &candidates, &cancelled).ok())
            .unwrap_or(candidates);
        return serde_json::to_string(&ranked).ok();
    }
    let v = s.memory.lock().ok()?.apply(&r).ok()?;
    if v.is_some() {
        return v;
    }
    match r.op.as_str() {
        "complete" => {
            let mut text = s
                .model
                .get()
                .and_then(|m| m.complete(&r.prefix, &r.suffix, 64, &cancelled).ok())
                .unwrap_or_default();
            if !r.suffix.is_empty() {
                if let Some(i) = text.find(&r.suffix) {
                    text.truncate(i)
                }
            }
            Some(text)
        }
        "correct" => Some(String::new()),
        _ => None,
    }
}
fn serve(s: &Server, mut client: UnixStream) -> io::Result<()> {
    client.set_read_timeout(Some(Duration::from_secs(2)))?;
    client.set_write_timeout(Some(Duration::from_secs(1)))?;
    let request = serde_json::from_slice(&frame(&client)?)?;
    client.set_nonblocking(true)?;
    let result = answer(s, request, &client);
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
    let lock = File::create(dir.join("daemon.lock"))?;
    lock.try_lock()?;
    let path = dir.join("tsugu.sock");
    if path.exists() {
        use std::os::unix::fs::FileTypeExt;
        if !path.symlink_metadata()?.file_type().is_socket() {
            return Err("Unexpected socket file type".into());
        }
        fs::remove_file(&path)?;
    }
    let mut dict = Dictionary::default();
    if dir.join("dictionary.bin").exists() {
        dict = Dictionary::read_from(File::open(dir.join("dictionary.bin"))?)?
    }
    let s = Arc::new(Server {
        memory: Mutex::new(Memory::open(&dir.join("history.db"))?),
        model: OnceLock::new(),
        kana: OnceLock::new(),
        dict,
        active: AtomicUsize::new(0),
    });
    for key in ["TSUGU_MODEL", "TSUGU_KANA_MODEL"] {
        if let Some(path) = std::env::var_os(key) {
            let s = s.clone();
            thread::spawn(move || match Model::load(path) {
                Ok(m) => {
                    let _ = if key == "TSUGU_MODEL" {
                        &s.model
                    } else {
                        &s.kana
                    }
                    .set(m);
                }
                Err(_) => eprintln!("Model unavailable, continuing with local fallback"),
            });
        }
    }
    let listener = UnixListener::bind(path)?;
    for conn in listener.incoming().flatten() {
        if s.active.fetch_add(1, Ordering::Relaxed) >= 8 {
            s.active.fetch_sub(1, Ordering::Relaxed);
            continue;
        }
        let s = s.clone();
        thread::spawn(move || {
            struct Guard<'a>(&'a AtomicUsize);
            impl Drop for Guard<'_> {
                fn drop(&mut self) {
                    self.0.fetch_sub(1, Ordering::Relaxed);
                }
            }
            let _guard = Guard(&s.active);
            let _ = serve(&s, conn);
        });
    }
    Ok(())
}
