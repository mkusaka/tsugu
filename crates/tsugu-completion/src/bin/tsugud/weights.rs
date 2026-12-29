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
    replay: Replay,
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
        state.replay.clear();
        state.retry = None;
        let released = state.ready.take();
        drop(state);
        drop(released);
    }
}

// One short-lived, fully generated answer. Never replay a partial stream.
struct Answer {
    symbols: String,
    scope: String,
    language: String,
    context: String,
    prompt: String,
    suffix: String,
    body: String,
    created: Instant,
}

impl Answer {
    fn remaining(&self, r: &tsugu_completion::Request, prompt: &str) -> Option<String> {
        if self.created.elapsed() >= Duration::from_secs(10)
            || self.symbols != r.symbols
            || self.scope != r.scope
            || self.language != r.language
            || self.context != r.context
            || self.suffix != r.suffix
        {
            return None;
        }
        let typed = prompt.strip_prefix(&self.prompt)?;
        let rest = self.body.strip_prefix(typed)?;
        (!rest.is_empty()).then(|| rest.to_owned())
    }
}

#[derive(Default)]
struct Replay {
    ticket: u64,
    answer: Option<Answer>,
}

#[derive(Debug, PartialEq)]
enum Lookup {
    Hit(String),
    Miss(u64),
}

impl Replay {
    fn clear(&mut self) {
        self.ticket = self.ticket.wrapping_add(1);
        self.answer = None;
    }

    fn begin(&mut self, r: &tsugu_completion::Request, prompt: &str) -> Lookup {
        if let Some(hit) = self.answer.as_ref().and_then(|a| a.remaining(r, prompt)) {
            return Lookup::Hit(hit);
        }
        self.clear();
        Lookup::Miss(self.ticket)
    }

    fn finish(&mut self, ticket: u64, r: &tsugu_completion::Request, prompt: String, body: &str) {
        if self.ticket == ticket && !body.is_empty() && body.len() <= 8192 {
            self.answer = Some(Answer {
                scope: r.scope.clone(),
                symbols: r.symbols.clone(),
                language: r.language.clone(),
                context: r.context.clone(),
                suffix: r.suffix.clone(),
                prompt,
                body: body.to_owned(),
                created: Instant::now(),
            });
        }
    }
}

impl Weights {
    pub fn reset_answers(&self) {
        self.state
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .replay
            .clear();
    }

    pub fn complete(&self, r: &tsugu_completion::Request, cancel: &dyn Fn() -> bool) -> String {
        if cancel() || self.get().is_none() {
            return String::new();
        }
        let prompt = tsugu_completion::code::enrich(r);
        let (model, ticket) = {
            let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
            let Some(model) = state.ready.clone() else {
                return String::new();
            };
            state.touched = Some(Instant::now());
            match state.replay.begin(r, &prompt) {
                Lookup::Hit(hit) => return hit,
                Lookup::Miss(ticket) => (model, ticket),
            }
        };
        let mut text = String::new();
        let result =
            model
                .scoped(&r.scope, &r.language)
                .stream(&prompt, &r.suffix, 64, cancel, |piece| text.push_str(piece));
        if let Err(error) = &result {
            if error != "cancelled" {
                return String::new();
            }
        }
        if !r.suffix.is_empty() {
            if let Some(i) = text.find(&r.suffix) {
                text.truncate(i)
            }
        }
        if result.is_ok() {
            self.state
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .replay
                .finish(ticket, r, prompt, &text);
        }
        text
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tsugu_completion::Request;
    fn miss(replay: &mut Replay, req: &Request, prompt: &str) -> u64 {
        let Lookup::Miss(ticket) = replay.begin(req, prompt) else {
            panic!("unexpected hit")
        };
        ticket
    }
    #[test]
    fn reuse_requires_the_same_document_and_unmodified_right_context() {
        let mut replay = Replay::default();
        let req = Request {
            scope: "doc".into(),
            language: "text".into(),
            suffix: "。".into(),
            ..Default::default()
        };
        let ticket = miss(&mut replay, &req, "今日");
        replay.finish(ticket, &req, "今日".into(), "は晴れ");
        assert_eq!(replay.begin(&req, "今日"), Lookup::Hit("は晴れ".into()));
        assert_eq!(replay.begin(&req, "今日は"), Lookup::Hit("晴れ".into()));
        let answer = replay.answer.as_mut().unwrap();
        for other in [
            Request {
                scope: "different".into(),
                ..req.clone()
            },
            Request {
                language: "rust".into(),
                ..req.clone()
            },
            Request {
                suffix: "！".into(),
                ..req.clone()
            },
            Request {
                context: "other".into(),
                ..req.clone()
            },
        ] {
            assert_eq!(answer.remaining(&other, "今日"), None);
        }
        assert_eq!(answer.remaining(&req, "今日は雨"), None);
        assert_eq!(answer.remaining(&req, "今日は晴れ"), None);
        answer.created -= Duration::from_secs(11);
        miss(&mut replay, &req, "今日");
    }

    #[test]
    fn stale_workers_cannot_repopulate_answers() {
        let req = Request::default();
        let mut replay = Replay::default();
        let old = miss(&mut replay, &req, "a");
        let new = miss(&mut replay, &req, "b");
        replay.finish(old, &req, "a".into(), "x");
        assert!(replay.answer.is_none());
        replay.clear();
        replay.finish(new, &req, "b".into(), "y");
        assert!(replay.answer.is_none());
    }
}
