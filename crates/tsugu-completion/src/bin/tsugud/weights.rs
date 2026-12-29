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
    pressure_until: Option<Instant>,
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
        if state.pressure_until.is_some_and(|t| t > now) {
            return None;
        }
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
        self.release(idle, None);
    }
    pub fn release(&self, idle: Duration, pressure_until: Option<Instant>) {
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        if state.touched.is_some_and(|t| t.elapsed() < idle) {
            return;
        }
        state.revision = state.revision.wrapping_add(1);
        state.replay.clear();
        state.retry = None;
        state.pressure_until = state.pressure_until.max(pressure_until);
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
    prefix_len: usize,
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
        // Enrichment prepends generated comments. A change in that boundary
        // must not masquerade as characters accepted from the answer.
        if r.prefix.len().checked_sub(self.prefix_len)? != typed.len() || !r.prefix.ends_with(typed)
        {
            return None;
        }
        let rest = self.body.strip_prefix(typed)?;
        (!rest.is_empty()).then(|| rest.to_owned())
    }
}

#[derive(Default)]
struct Replay {
    // A new miss supersedes the previous cache writer, but only an explicit
    // reset or eviction revokes responses for other concurrent clients.
    epoch: u64,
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
        self.epoch = self.epoch.wrapping_add(1);
        self.invalidate_writer();
    }

    fn invalidate_writer(&mut self) {
        self.ticket = self.ticket.wrapping_add(1);
        self.answer = None;
    }

    fn exact(&self, r: &tsugu_completion::Request) -> Option<String> {
        let answer = self.answer.as_ref()?;
        // Matching raw bytes, language and symbols reproduce the same prompt
        // without reparsing the Rust document. Edits still require enrichment.
        if answer.prefix_len != r.prefix.len() || !answer.prompt.ends_with(&r.prefix) {
            return None;
        }
        answer.remaining(r, &answer.prompt)
    }

    fn begin(&mut self, r: &tsugu_completion::Request, prompt: &str) -> Lookup {
        if let Some(hit) = self.answer.as_ref().and_then(|a| a.remaining(r, prompt)) {
            return Lookup::Hit(hit);
        }
        self.invalidate_writer();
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
                prefix_len: r.prefix.len(),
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
        if cancel() {
            return String::new();
        }
        let (epoch, exact) = {
            let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
            let hit = state.replay.exact(r);
            if hit.is_some() {
                state.touched = Some(Instant::now());
            }
            (state.replay.epoch, hit)
        };
        // Never call client code with the state lock held. A reset can
        // arrive during parsing, a replay lookup, or the last decoder step.
        let deliver = |hit: String| {
            let stopped = cancel();
            let state = self.state.lock().unwrap_or_else(|e| e.into_inner());
            if stopped || state.replay.epoch != epoch {
                String::new()
            } else {
                hit
            }
        };
        if let Some(hit) = exact {
            return deliver(hit);
        }
        let Some(model) = self.get() else {
            return String::new();
        };
        let prompt = tsugu_completion::code::enrich(r);
        let lookup = {
            let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
            if state.replay.epoch != epoch {
                return String::new();
            }
            state.replay.begin(r, &prompt)
        };
        let ticket = match lookup {
            Lookup::Hit(hit) => return deliver(hit),
            Lookup::Miss(ticket) => ticket,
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
        // Preserve UTF-8-safe partial results from an interrupted stream.
        // A completed stream revoked at delivery is no longer eligible.
        if result.is_ok() && cancel() {
            return String::new();
        }
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        if state.replay.epoch != epoch {
            return String::new();
        }
        if result.is_ok() {
            state.replay.finish(ticket, r, prompt, &text);
        }
        text
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tsugu_completion::Request;
    #[test]
    fn pressure_revokes_replay_and_blocks_reloading_even_after_idle_eviction() {
        let weights = Weights {
            path: Some(PathBuf::from("unused")),
            state: Arc::default(),
        };
        let until = Instant::now() + Duration::from_secs(30);
        let request = Request::default();
        {
            let mut state = weights.state.lock().unwrap();
            let ticket = miss(&mut state.replay, &request, "abc");
            state.replay.finish(ticket, &request, "abc".into(), "done");
            assert!(state.replay.answer.is_some());
        }
        weights.release(Duration::ZERO, Some(until));
        weights.evict(Duration::ZERO);
        assert!(weights.get().is_none());
        let state = weights.state.lock().unwrap();
        assert!(!state.loading);
        assert_eq!(state.pressure_until, Some(until));
        assert!(state.replay.answer.is_none());
        assert_ne!(state.revision, 0);
    }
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
            prefix: "今日".into(),
            suffix: "。".into(),
            ..Default::default()
        };
        let ticket = miss(&mut replay, &req, "今日");
        replay.finish(ticket, &req, "今日".into(), "は晴れ");
        assert_eq!(replay.begin(&req, "今日"), Lookup::Hit("は晴れ".into()));
        let typed = Request {
            prefix: "今日は".into(),
            ..req.clone()
        };
        assert_eq!(replay.begin(&typed, "今日は"), Lookup::Hit("晴れ".into()));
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
                symbols: "new_name".into(),
                ..req.clone()
            },
            Request {
                context: "other".into(),
                ..req.clone()
            },
        ] {
            assert_eq!(replay.exact(&other), None);
            assert_eq!(
                replay.answer.as_ref().unwrap().remaining(&other, "今日"),
                None
            );
        }
        for prefix in ["今日は雨", "今日は晴れ"] {
            let changed = Request {
                prefix: prefix.into(),
                ..req.clone()
            };
            assert_eq!(
                replay.answer.as_ref().unwrap().remaining(&changed, prefix),
                None
            );
        }
        replay.answer.as_mut().unwrap().created -= Duration::from_secs(11);
        assert_eq!(replay.exact(&req), None);
        miss(&mut replay, &req, "今日");
    }

    #[test]
    fn exact_replay_checks_raw_prefix_and_revocation_after_lookup() {
        use std::cell::Cell;
        let weights = Weights {
            path: None,
            state: Arc::default(),
        };
        let req = Request {
            scope: "doc".into(),
            language: "rust".into(),
            prefix: "fn test() {".into(),
            symbols: "test".into(),
            ..Default::default()
        };
        let prompt = tsugu_completion::code::enrich(&req);
        {
            let mut state = weights.state.lock().unwrap();
            let ticket = miss(&mut state.replay, &req, &prompt);
            state.replay.finish(ticket, &req, prompt.clone(), " true }");
            let alias = Request {
                prefix: prompt.clone(),
                ..req.clone()
            };
            assert_eq!(state.replay.exact(&alias), None);
            assert_eq!(
                state
                    .replay
                    .answer
                    .as_ref()
                    .unwrap()
                    .remaining(&alias, &prompt),
                None
            );
        }
        assert_eq!(weights.complete(&req, &|| false), " true }");
        let checked = Cell::new(false);
        assert!(weights.complete(&req, &|| checked.replace(true)).is_empty());
        assert_eq!(weights.complete(&req, &|| false), " true }");
        checked.set(false);
        assert!(weights
            .complete(&req, &|| {
                if checked.replace(true) {
                    weights.reset_answers();
                }
                false
            })
            .is_empty());
        assert!(weights.state.lock().unwrap().replay.answer.is_none());
    }

    #[test]
    #[ignore = "requires TSUGU_MODEL pointing to the Qwen2.5-Coder 0.5B Instruct Q4_K_M fixture"]
    fn real_model_rejects_stale_replay_and_never_caches_partial_streams() {
        use std::cell::Cell;

        let weights = Weights::new("TSUGU_MODEL", PathBuf::new());
        let model = Model::load(weights.path.as_ref().expect("set TSUGU_MODEL")).unwrap();
        weights.state.lock().unwrap().ready = Some(Arc::new(model));
        let req = Request {
            scope: "fixture".into(),
            language: "rust".into(),
            prefix: "fn add(a: i32, b: i32) -> i32 {\n    ".into(),
            suffix: "\n}\n".into(),
            ..Default::default()
        };
        let typed = Request {
            prefix: format!("{}a", req.prefix),
            ..req.clone()
        };
        let body = weights.complete(&req, &|| false);
        assert_eq!(body.trim(), "a + b");

        // Permit the initial lookup but stop any model work. Even an identical
        // prediction from another document would otherwise look like a hit.
        let checked = Cell::new(0);
        let stop_on_decode = || {
            checked.set(checked.get() + 1);
            checked.get() > 2
        };
        assert_eq!(weights.complete(&typed, &stop_on_decode), &body[1..]);
        for stale in [
            Request {
                scope: "other".into(),
                ..typed.clone()
            },
            Request {
                suffix: "\n};".into(),
                ..typed.clone()
            },
            Request {
                context: "modified".into(),
                ..typed.clone()
            },
            Request {
                symbols: "new_name".into(),
                ..typed.clone()
            },
            Request {
                language: "cpp".into(),
                ..typed.clone()
            },
            Request {
                prefix: format!("{}b", req.prefix),
                ..typed.clone()
            },
        ] {
            assert_eq!(weights.complete(&req, &|| false), body);
            // Stop at the stream entry, before the previous KV lease changes.
            // A false replay hit would leave the old answer resident.
            checked.set(1);
            assert!(weights.complete(&stale, &stop_on_decode).is_empty());
            assert!(weights.state.lock().unwrap().replay.answer.is_none());
        }

        // The exact prompt is still in the KV cache. Advance a deterministic
        // cancellation budget until the first output, independent of CPU speed.
        for budget in 1..=64 {
            let remaining = Cell::new(budget);
            let partial = weights.complete(&req, &|| {
                remaining.set(remaining.get() - 1);
                remaining.get() < 0
            });
            assert!(weights.state.lock().unwrap().replay.answer.is_none());
            if !partial.is_empty() {
                assert!(body.starts_with(&partial) && partial.len() < body.len());
                assert_eq!(weights.complete(&req, &|| false), body);
                return;
            }
        }
        panic!("expected a cancellable partial completion");
    }

    #[test]
    fn in_flight_replay_distinguishes_writer_turnover_from_revocation() {
        use std::{cell::Cell, sync::mpsc::channel};

        enum Action {
            OtherClient,
            Reset,
            Unload,
        }
        for action in [Action::OtherClient, Action::Reset, Action::Unload] {
            let weights = Weights {
                path: None,
                state: Arc::default(),
            };
            let req = Request {
                scope: "original".into(),
                language: "text".into(),
                prefix: "今日は".into(),
                ..Default::default()
            };
            let publish = |request: &Request, body: &str| {
                let mut state = weights.state.lock().unwrap();
                let ticket = miss(&mut state.replay, request, &request.prefix);
                state
                    .replay
                    .finish(ticket, request, request.prefix.clone(), body);
            };
            publish(&req, "晴れ");
            let mut next = req.clone();
            thread::scope(|scope| {
                let (looked_up, paused) = channel();
                let (resume, resumed) = channel();
                let timeout = Duration::from_secs(5);
                let (cache, original) = (&weights, &req);
                let reader = scope.spawn(move || {
                    let entered = Cell::new(false);
                    cache.complete(original, &|| {
                        if entered.replace(true) {
                            // The answer has been copied, but delivery is pending.
                            looked_up.send(()).unwrap();
                            resumed.recv_timeout(timeout).unwrap();
                        }
                        false
                    })
                });
                paused.recv_timeout(timeout).unwrap();
                let expected = match action {
                    Action::OtherClient => {
                        next.scope = "other".into();
                        "晴れ"
                    }
                    Action::Reset => {
                        weights.reset_answers();
                        ""
                    }
                    Action::Unload => {
                        weights.evict(Duration::ZERO);
                        ""
                    }
                };
                // Reset and unload repopulate the exact same key before the
                // paused reader resumes. Comparing the key alone is insufficient.
                publish(&next, "雨");
                resume.send(()).unwrap();
                assert_eq!(reader.join().unwrap(), expected);
            });
            assert_eq!(weights.complete(&next, &|| false), "雨");
        }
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
