//! Background loading. Active decoders retain their own reference during eviction.
use std::{
    path::PathBuf,
    sync::{Arc, Mutex},
    thread,
    time::{Duration, Instant},
};
use tsugu_inference::Model;

#[derive(Default)]
struct State {
    ready: Option<Arc<Model>>,
    loading: bool,
    revision: u64,
    touched: Option<Instant>,
    retry: Option<Instant>,
}
pub(super) struct Weights {
    path: Option<PathBuf>,
    state: Arc<Mutex<State>>,
}
impl Weights {
    pub fn new(key: &str, default: PathBuf) -> Self {
        let path = std::env::var_os(key)
            .map(PathBuf::from)
            .or_else(|| default.is_file().then_some(default));
        Self {
            path,
            state: Arc::default(),
        }
    }
    pub fn peek(&self) -> Option<Arc<Model>> {
        self.state.lock().ok()?.ready.clone()
    }
    pub fn get(&self) -> Option<Arc<Model>> {
        let path = self.path.as_ref()?;
        let mut state = self.state.lock().ok()?;
        let now = Instant::now();
        state.touched = Some(now);
        if state.ready.is_some() || state.loading || state.retry.is_some_and(|t| t > now) {
            return state.ready.clone();
        }
        state.loading = true;
        let revision = state.revision;
        let path = path.clone();
        let slot = self.state.clone();
        thread::spawn(move || {
            let loaded = Model::load(path);
            let mut state = slot.lock().unwrap_or_else(|e| e.into_inner());
            state.loading = false;
            if revision != state.revision {
                return;
            }
            match loaded {
                Ok(model) => {
                    state.ready = Some(Arc::new(model));
                    state.retry = None;
                }
                Err(_) => {
                    state.retry = Some(Instant::now() + Duration::from_secs(60));
                    eprintln!("Model unavailable, continuing with local fallback");
                }
            }
        });
        None
    }
    pub fn evict(&self, idle: Duration) {
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        if state.touched.is_some_and(|t| t.elapsed() < idle) {
            return;
        }
        state.revision = state.revision.wrapping_add(1);
        state.retry = None;
        let released = state.ready.take();
        drop(state);
        drop(released);
    }
}
