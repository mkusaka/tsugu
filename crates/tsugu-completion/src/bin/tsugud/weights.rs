//! Background loading. Active decoders retain their own reference during eviction.
use std::{
    path::PathBuf,
    sync::{Arc, Condvar, Mutex, Weak},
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
        self.get_with(Model::load)
    }
    fn get_with(
        &self,
        load: impl FnOnce(PathBuf) -> Result<Model, String> + Send + 'static,
    ) -> Option<Arc<Model>> {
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
            let loaded = load(path);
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
    validated_len: usize,
    suffix: String,
    body: String,
    created: Instant,
}

impl Answer {
    fn remaining(&self, r: &tsugu_completion::Request, prompt: &str) -> Option<String> {
        let typed = prompt.strip_prefix(&self.prompt)?;
        // Enrichment prepends generated comments. A change in that boundary
        // must not masquerade as characters accepted from the answer.
        if r.prefix.len().checked_sub(self.prefix_len)? != typed.len() || !r.prefix.ends_with(typed)
        {
            return None;
        }
        self.after(r, typed).map(str::to_owned)
    }

    // A match alone does not authorize replay. New edits must still
    // validate the generated prompt before accepting these bytes.
    fn raw_remainder(&self, r: &tsugu_completion::Request) -> Option<&str> {
        let (original, typed) = r.prefix.split_at_checked(self.prefix_len)?;
        if !self.prompt.ends_with(original) {
            return None;
        }
        self.after(r, typed)
    }

    fn after(&self, r: &tsugu_completion::Request, typed: &str) -> Option<&str> {
        if self.created.elapsed() >= Duration::from_secs(10)
            || self.symbols != r.symbols
            || self.scope != r.scope
            || self.language != r.language
            || self.context != r.context
            || self.suffix != r.suffix
        {
            return None;
        }
        let rest = self.body.strip_prefix(typed)?;
        (!rest.is_empty()).then_some(rest)
    }
}

// Coalesce only simultaneous requests with identical raw inputs. Each
// socket keeps its own deadline. The six daemon workers bound the number
// of live flights, and weak references retain no request or response data.
struct Flight {
    request: tsugu_completion::Request,
    owner: thread::ThreadId,
    outcome: Mutex<Outcome>,
    changed: Condvar,
}

enum Outcome {
    Running,
    Complete(String),
    Retry,
}

struct Leader(Arc<Flight>);

impl Drop for Leader {
    fn drop(&mut self) {
        // A cancelled, disconnected or unwinding leader must not publish
        // partial output. A live follower may resume from the model cache.
        self.0.resolve(Outcome::Retry);
    }
}

impl Flight {
    fn matches(&self, r: &tsugu_completion::Request) -> bool {
        let key = &self.request;
        self.owner != thread::current().id()
            && key.scope == r.scope
            && key.language == r.language
            && key.prefix == r.prefix
            && key.suffix == r.suffix
            && key.context == r.context
            && key.symbols == r.symbols
            && key.value == r.value
            && key.op == r.op
    }

    fn resolve(&self, result: Outcome) {
        let mut outcome = self.outcome.lock().unwrap_or_else(|e| e.into_inner());
        if matches!(*outcome, Outcome::Running) {
            *outcome = result;
            self.changed.notify_all();
        }
    }

    fn wait(&self, cancel: &dyn Fn() -> bool) -> Option<String> {
        loop {
            // Never call the socket/deadline callback under either lock.
            if cancel() {
                return Some(String::new());
            }
            let outcome = self.outcome.lock().unwrap_or_else(|e| e.into_inner());
            match &*outcome {
                Outcome::Complete(text) => return Some(text.clone()),
                Outcome::Retry => return None,
                Outcome::Running => {
                    drop(
                        self.changed
                            .wait_timeout(outcome, Duration::from_millis(5))
                            .unwrap_or_else(|e| e.into_inner()),
                    );
                }
            }
        }
    }
}

#[derive(Default)]
struct Replay {
    // A new miss supersedes the previous cache writer, but only an explicit
    // reset or eviction revokes responses for other concurrent clients.
    epoch: u64,
    ticket: u64,
    answer: Option<Answer>,
    flights: Vec<Weak<Flight>>,
}

#[derive(Debug, PartialEq)]
enum Lookup {
    Hit(String),
    Miss(u64),
}

impl Replay {
    fn join(&mut self, r: &tsugu_completion::Request) -> Option<Arc<Flight>> {
        self.flights.retain(|f| f.strong_count() > 0);
        self.flights.iter().filter_map(Weak::upgrade).find(|f| {
            f.matches(r)
                && matches!(
                    *f.outcome.lock().unwrap_or_else(|e| e.into_inner()),
                    Outcome::Running
                )
        })
    }

    fn lead(&mut self, r: &tsugu_completion::Request) -> Leader {
        let job = Arc::new(Flight {
            request: r.clone(),
            owner: thread::current().id(),
            outcome: Mutex::new(Outcome::Running),
            changed: Condvar::new(),
        });
        self.flights.push(Arc::downgrade(&job));
        Leader(job)
    }

    fn clear(&mut self) {
        for flight in self.flights.drain(..).filter_map(|f| f.upgrade()) {
            flight.resolve(Outcome::Retry);
        }
        self.epoch = self.epoch.wrapping_add(1);
        self.invalidate_writer();
    }

    fn invalidate_writer(&mut self) {
        self.ticket = self.ticket.wrapping_add(1);
        self.answer = None;
    }

    fn exact(&self, r: &tsugu_completion::Request) -> Option<String> {
        let answer = self.answer.as_ref()?;
        // Only the original request and the last validated edit can skip
        // parsing. Check both halves against existing bytes without keeping
        // another copy of the document.
        if r.prefix.len() != answer.prefix_len && r.prefix.len() != answer.validated_len {
            return None;
        }
        answer.raw_remainder(r).map(str::to_owned)
    }

    fn begin(&mut self, r: &tsugu_completion::Request, prompt: &str) -> Lookup {
        if let Some(answer) = &mut self.answer {
            if let Some(hit) = answer.remaining(r, prompt) {
                answer.validated_len = r.prefix.len();
                return Lookup::Hit(hit);
            }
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
                validated_len: r.prefix.len(),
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
        let preview = (r.op == "preview").then(|| Instant::now() + Duration::from_millis(150));
        let (epoch, exact, running, check_local) = {
            let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
            let hit = state.replay.exact(r);
            let running = if hit.is_some() {
                None
            } else {
                state.replay.join(r)
            };
            if hit.is_some() || running.is_some() {
                state.touched = Some(Instant::now());
            }
            // A new typed prefix can continue an earlier answer. Let
            // prompt validation keep precedence over any matching line.
            let check_local = preview.is_some()
                && hit.is_none()
                && state
                    .replay
                    .answer
                    .as_ref()
                    .and_then(|answer| answer.raw_remainder(r))
                    .is_none();
            (state.replay.epoch, hit, running, check_local)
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
        // Join an identical decode before repeating its parse. After a
        // cancelled leader, fall through and check again after parsing in
        // case another follower has already taken over.
        if let Some(flight) = running {
            if let Some(hit) = flight.wait(cancel) {
                return deliver(hit);
            }
        }
        let prepared = if check_local {
            use tsugu_completion::code::Preview;
            match tsugu_completion::code::prepare_preview(r, cancel) {
                Some(Preview::Local(text)) => return deliver(text),
                Some(Preview::Prompt(prompt)) if !cancel() => Some(prompt),
                _ => return String::new(),
            }
        } else {
            None
        };
        let Some(model) = self.get() else {
            return String::new();
        };
        let Some(prompt) =
            prepared.or_else(|| tsugu_completion::code::enrich_cancellable(r, cancel))
        else {
            return String::new();
        };
        let (ticket, leader) = loop {
            let flight = {
                let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
                if state.replay.epoch != epoch {
                    return String::new();
                }
                if let Some(flight) = state.replay.join(r) {
                    flight
                } else {
                    match state.replay.begin(r, &prompt) {
                        Lookup::Hit(hit) => {
                            drop(state);
                            return deliver(hit);
                        }
                        Lookup::Miss(ticket) => break (ticket, state.replay.lead(r)),
                    }
                }
            };
            if let Some(hit) = flight.wait(cancel) {
                return deliver(hit);
            }
        };
        let mut text = String::new();
        // Inference deliberately streams whitespace-only suffixes. The
        // daemon already truncates at their first exact match, so no
        // subsequent token can contribute to this answer.
        let whitespace = !r.suffix.is_empty() && r.suffix.trim().is_empty();
        // Keep the normal deadline until the decoder has produced useful
        // UTF-8 outside the held-back suffix. Only then may a preview stop
        // early. A cancelled stream cannot publish a complete replay.
        let ready = std::cell::Cell::new(false);
        let stop = || (ready.get() && preview.is_some_and(|end| Instant::now() >= end)) || cancel();
        let result = model.scoped(&r.scope, &r.language).stream_until(
            &prompt,
            &r.suffix,
            64,
            &stop,
            |piece| {
                text.push_str(piece);
                if preview.is_some() && !ready.get() && !piece.trim().is_empty() {
                    ready.set(!tsugu_completion::code::needs_operand(r, &text, cancel));
                }
                whitespace && text.contains(&r.suffix)
            },
        );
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
            leader.0.resolve(Outcome::Complete(text.clone()));
        }
        text
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tsugu_completion::Request;

    fn server(model: Weights) -> crate::Server {
        crate::Server {
            memory: Mutex::new(crate::Memory::open(std::path::Path::new(":memory:")).unwrap()),
            model,
            kana: Weights {
                path: None,
                state: Arc::default(),
            },
            ranking: crate::ranking::Ranking::new().unwrap(),
            dict: crate::Dictionary::empty(),
            conversions: 0.into(),
            generation: 0.into(),
            quick_rank: false,
            completion_ms: 60_000,
        }
    }

    #[test]
    fn only_quick_singletons_bypass_the_kana_model() {
        for (quick, op, multiple, fixed) in [
            (true, "convert", false, true),
            (true, "convert", true, false),
            (false, "convert", false, false),
            (true, "offer", false, false),
            (true, "offer_async", false, false),
        ] {
            let mut s = server(Weights {
                path: None,
                state: Arc::default(),
            });
            s.quick_rank = quick;
            if multiple {
                s.dict.insert("にほん", "日本", 1);
            }
            // Simulate a retry delay so get() records access without
            // spawning a loader or depending on a real checkpoint.
            s.kana.path = Some("unused".into());
            s.kana.state.lock().unwrap().retry = Some(Instant::now() + Duration::from_secs(60));
            let request = Request {
                op: op.into(),
                language: "kana".into(),
                scope: "fixture".into(),
                value: "にほん".into(),
                ..Default::default()
            };
            let mut outcome = "other";
            let response =
                crate::answer_with_outcome(&s, request, None, Instant::now(), &mut outcome)
                    .unwrap();
            assert_eq!(s.kana.state.lock().unwrap().touched.is_none(), fixed);
            assert_eq!(outcome, if fixed { "fixed" } else { "fallback" });
            let expected = s.dict.convert("にほん", 8);
            assert_eq!(expected.len(), if multiple { 2 } else { 1 });
            if op == "convert" {
                assert_eq!(
                    serde_json::from_str::<Vec<String>>(&response).unwrap(),
                    expected
                );
            } else {
                assert_eq!(
                    serde_json::from_str::<(Vec<String>, Option<String>)>(&response).unwrap(),
                    (expected, None)
                );
            }
        }
    }

    #[test]
    fn concurrent_socket_frames_isolate_learning_and_reject_unterminated_writes() {
        use std::{io::Write, net::Shutdown, os::unix::net::UnixStream};

        // Exercise the real handler independently of listener permissions.
        let s = &server(Weights {
            path: None,
            state: Arc::default(),
        });
        std::thread::scope(|threads| {
            for id in 0..8 {
                threads.spawn(move || {
                    let mut request = Request {
                        op: "learn".into(),
                        scope: format!("editor{id}"),
                        language: "text".into(),
                        prefix: "shared".into(),
                        value: format!("候補{id}"),
                        ..Default::default()
                    };
                    let (peer, socket) = UnixStream::pair().unwrap();
                    serde_json::to_writer(&peer, &request).unwrap();
                    peer.shutdown(Shutdown::Write).unwrap();
                    assert!(crate::serve(s, socket, Instant::now()).is_err());

                    let value = std::mem::take(&mut request.value);
                    for (op, expected) in [
                        ("export", "[]"),
                        ("learn", ""),
                        ("complete", value.as_str()),
                    ] {
                        request.op = op.into();
                        request.value = if op == "learn" {
                            value.clone()
                        } else {
                            String::new()
                        };
                        let (mut peer, socket) = UnixStream::pair().unwrap();
                        serde_json::to_writer(&peer, &request).unwrap();
                        peer.write_all(b"\n").unwrap();
                        crate::serve(s, socket, Instant::now()).unwrap();
                        let reply = tsugu_completion::frame(&peer).unwrap();
                        assert_eq!(serde_json::from_slice::<String>(&reply).unwrap(), expected);
                    }
                });
            }
        });
    }

    fn repeat_request() -> Request {
        Request {
            scope: "fixture".into(),
            language: "rust".into(),
            op: "complete".into(),
            prefix: "println!(x);\n  print".into(),
            suffix: ");".into(),
            ..Default::default()
        }
    }

    #[test]
    fn model_free_completion_falls_back_to_one_compatible_name() {
        let s = server(Weights {
            path: None,
            state: Arc::default(),
        });
        let mut r = Request {
            op: "complete".into(),
            scope: "fixture".into(),
            language: "rust".into(),
            prefix: "use std::collections::HashMap;\nfn run() { let table = Hash".into(),
            suffix: "::new(); }".into(),
            ..Default::default()
        };
        let run = |r: &Request| crate::answer(&s, r.clone(), None, Instant::now()).unwrap();
        assert_eq!(run(&r), "Map");
        assert!(s.complete(&r, 0, &|| true).is_empty());
        r.prefix.insert_str(0, "use std::collections::HashSet;\n");
        assert_eq!(run(&r), "");
        r.language = "python".into();
        r.prefix = "object.rend".into();
        r.suffix = "_state()".into();
        r.symbols = "render_state render_scene".into();
        assert_eq!(run(&r), "er");
        r.prefix = "object.render_cached_state()\nobject.rend".into();
        assert_eq!(run(&r), "er_cached");
    }

    #[test]
    fn preview_resolves_rust_declarations_without_editor_providers() {
        let weights = Weights {
            path: None,
            state: Arc::default(),
        };
        let mut r = Request {
            op: "preview".into(),
            scope: "one".into(),
            language: "rust".into(),
            prefix: "fn render_state() {}\nfn main() { rend".into(),
            suffix: "(); }".into(),
            ..Default::default()
        };
        assert_eq!(weights.complete(&r, &|| false), "er_state");
        r.prefix.insert_str(0, "fn render_scene() {}\n");
        assert!(weights.complete(&r, &|| false).is_empty());
        r.suffix = "_state(); }".into();
        assert_eq!(weights.complete(&r, &|| false), "er");
        r.prefix = "impl Job { fn render_state(&self) {} }\nfn run(j: Job) { j.rend".into();
        assert_eq!(weights.complete(&r, &|| false), "er");
        r.language = "python".into();
        assert!(weights.complete(&r, &|| false).is_empty());
        r.language = "rust".into();
        r.prefix = "// fn render_state() {}\nfn run() { rend".into();
        assert!(weights.complete(&r, &|| false).is_empty());
    }

    #[test]
    fn preview_matches_whole_provider_identifiers_around_the_caret() {
        let weights = Weights {
            path: None,
            state: Arc::default(),
        };
        let mut r = Request {
            op: "preview".into(),
            scope: "one".into(),
            language: "rust".into(),
            prefix: "let output = task.rend".into(),
            suffix: "_state();".into(),
            symbols: "render_state render_scene".into(),
            ..Default::default()
        };
        assert_eq!(weights.complete(&r, &|| false), "er");
        r.op = "complete".into();
        assert!(weights.complete(&r, &|| false).is_empty());
        r.op = "preview".into();
        for (prefix, suffix, names, expected) in [
            ("rend", "", "render_state render_scene", ""),
            ("rend", "", "rend render_state", ""),
            ("rend", "", "render_state render_state", "er_state"),
            ("rend", "er_state", "render_state", ""),
            ("rend", "_wrong", "render_state", ""),
            ("ren", "", "render_state", ""),
            ("other_rend", "", "render_state", ""),
            ("次rend", "", "render_state", ""),
            ("rend", "次", "render_state", ""),
            ("rend", "", "render/path", ""),
            ("rend", "", "render()", ""),
            ("rénd", "", "rénder", ""),
        ] {
            r.prefix = prefix.into();
            r.suffix = suffix.into();
            r.symbols = names.into();
            assert_eq!(
                weights.complete(&r, &|| false),
                expected,
                "{prefix} | {suffix}"
            );
        }
        r.language = "text".into();
        r.prefix = "rend".into();
        r.symbols = "render_state".into();
        assert!(weights.complete(&r, &|| false).is_empty());
    }

    #[test]
    fn preview_reuses_only_unambiguous_lines_before_loading() {
        let weights = Weights {
            path: None,
            state: Arc::default(),
        };
        let mut req = repeat_request();
        // No model is installed. Test the model path independently from
        // the server's final fallback to the most recent matching line.
        assert_eq!(weights.complete(&req, &|| false), "");
        req.op = "preview".into();
        assert_eq!(weights.complete(&req, &|| false), "ln!(x");
        let checked = std::cell::Cell::new(false);
        assert_eq!(weights.complete(&req, &|| checked.replace(true)), "");
        assert!(weights.state.lock().unwrap().replay.answer.is_none());
        req.prefix = "println!(y);\nprintln!(x);\nprint".into();
        assert_eq!(weights.complete(&req, &|| false), "");
        req.prefix = "println!(x);\nprintln!(x);\nprint".into();
        assert_eq!(weights.complete(&req, &|| false), "ln!(x");
        req.suffix = "; }".into();
        assert_eq!(weights.complete(&req, &|| false), "");
        req.language = "text".into();
        req.prefix = "本日の会議です。\n本日の会".into();
        req.suffix = "。準備中です。".into();
        assert_eq!(weights.complete(&req, &|| false), "議です");
    }

    #[test]
    fn preview_yields_to_completed_and_in_progress_replay() {
        let weights = Weights {
            path: None,
            state: Arc::default(),
        };
        let mut r = repeat_request();
        r.op = "preview".into();
        let prompt = tsugu_completion::code::enrich(&r);
        {
            let mut state = weights.state.lock().unwrap();
            let ticket = miss(&mut state.replay, &r, &prompt);
            state.replay.finish(ticket, &r, prompt, "ln!(y");
        }
        assert_eq!(weights.complete(&r, &|| false), "ln!(y");
        r.prefix.push('l');
        // No model is available to validate the edited prompt here.
        // The matching line must not override this pending validation.
        assert_eq!(weights.complete(&r, &|| false), "");
        r.scope = "another".into();
        assert_eq!(weights.complete(&r, &|| false), "n!(x");
    }

    #[test]
    fn reset_or_unload_revokes_repeat_while_timeout_preserves_it() {
        for op in ["reset", "unload"] {
            let s = server(Weights {
                path: None,
                state: Arc::default(),
            });
            let req = repeat_request();
            assert_eq!(s.complete(&req, 0, &|| true), "ln!(x");
            let revoked = s.complete(&req, 0, &|| {
                let mut control = req.clone();
                control.op = op.into();
                assert_eq!(
                    crate::answer(&s, control, None, Instant::now()).as_deref(),
                    Some("")
                );
                false
            });
            assert!(revoked.is_empty());
            assert_eq!(
                crate::answer(&s, req, None, Instant::now()).as_deref(),
                Some("ln!(x")
            );
        }
    }

    #[test]
    #[ignore = "requires TSUGU_MODEL pointing to the public Qwen fixture"]
    fn concurrent_qwen_reset_and_disconnect_after_confirmed_join() {
        use std::{cell::Cell, io::Write, os::unix::net::UnixStream, sync::mpsc::channel};

        let weights = Weights::new("TSUGU_MODEL", PathBuf::new());
        let model = Model::load(weights.path.as_ref().expect("set TSUGU_MODEL")).unwrap();
        weights.state.lock().unwrap().ready = Some(Arc::new(model));
        let s = &server(weights);
        let timeout = Duration::from_secs(60);
        for action in ["reset", "disconnect-follower", "cancel-leader"] {
            let mut req = repeat_request();
            req.scope = action.to_owned();
            if action != "reset" {
                req.prefix = "fn add(a: i32, b: i32) -> i32 {\n    ".into();
                req.suffix = "\n}\n".into();
            }
            let generation = s.generation.load(crate::Ordering::Acquire);
            let before = s.model.state.lock().unwrap().replay.ticket;
            thread::scope(|scope| {
                let (ready, paused) = channel();
                let (resume, resumed) = channel();
                let request = &req;
                let leader = scope.spawn(move || {
                    let entered = Cell::new(false);
                    let result = s.complete(request, generation, &|| {
                        // The first poll precedes lookup. Pause on the first
                        // decoder poll after registration, before tokenization.
                        if entered.get() {
                            assert_ne!(action, "reset", "decoder polled beyond reset");
                            return false;
                        }
                        if s.model.state.lock().unwrap().replay.ticket != before {
                            entered.set(true);
                            ready.send(()).unwrap();
                            resumed.recv_timeout(timeout).unwrap();
                            return action == "cancel-leader";
                        }
                        false
                    });
                    assert!(entered.get());
                    result
                });
                paused.recv_timeout(timeout).unwrap();
                let (mut client, socket) = UnixStream::pair().unwrap();
                client.set_read_timeout(Some(timeout)).unwrap();
                let follower = scope.spawn(move || crate::serve(s, socket, Instant::now()));
                serde_json::to_writer(&mut client, &req).unwrap();
                client.write_all(b"\n").unwrap();
                // Only the paused leader and a joined worker own the flight.
                // Wait for actual overlap, independent of inference speed.
                let deadline = Instant::now() + timeout;
                while s.model.state.lock().unwrap().replay.flights[0].strong_count() != 2 {
                    assert!(Instant::now() < deadline, "follower did not join");
                    thread::sleep(Duration::from_millis(1));
                }
                if action == "reset" {
                    let mut control = req.clone();
                    control.op = "reset".into();
                    assert_eq!(
                        crate::answer(s, control, None, Instant::now()).as_deref(),
                        Some("")
                    );
                }
                if action == "disconnect-follower" {
                    drop(client);
                    let _ = follower.join().unwrap();
                    assert_eq!(
                        s.model.state.lock().unwrap().replay.flights[0].strong_count(),
                        1
                    );
                    resume.send(()).unwrap();
                    assert_eq!(leader.join().unwrap(), "a + b");
                } else {
                    resume.send(()).unwrap();
                    assert!(leader.join().unwrap().is_empty());
                    follower.join().unwrap().unwrap();
                    let bytes = tsugu_completion::frame(&client).unwrap();
                    let reply: String = serde_json::from_slice(&bytes).unwrap();
                    assert_eq!(reply, if action == "reset" { "" } else { "a + b" });
                }
            });
            let state = s.model.state.lock().unwrap();
            let expected = if action == "disconnect-follower" {
                1
            } else {
                2
            };
            assert_eq!(state.replay.ticket - before, expected);
            assert_eq!(state.replay.answer.is_none(), action == "reset");
        }
    }

    #[test]
    fn running_request_can_be_joined_before_loading_or_parsing() {
        // A follower needs neither a model handle nor another Rust parser.
        let weights = Weights {
            path: None,
            state: Arc::default(),
        };
        let request = Request {
            language: "rust".into(),
            prefix: "fn example() {}\n".repeat(1500),
            ..Request::default()
        };
        let leader = weights.state.lock().unwrap().replay.lead(&request);
        let (send, recv) = std::sync::mpsc::channel();
        thread::scope(|scope| {
            let follower = scope.spawn(|| {
                weights.complete(&request, &|| {
                    if Arc::strong_count(&leader.0) > 1 {
                        let _ = send.send(());
                    }
                    false
                })
            });
            let joined = recv.recv_timeout(Duration::from_secs(2));
            leader.0.resolve(Outcome::Complete("ready".into()));
            assert!(joined.is_ok());
            assert_eq!(follower.join().unwrap(), "ready");
        });
    }

    #[test]
    fn identical_requests_share_only_finished_output_and_release_keys() {
        let mut replay = Replay::default();
        let req = Request {
            scope: "doc".into(),
            language: "rust".into(),
            prefix: "fn add".into(),
            suffix: "()".into(),
            ..Default::default()
        };
        let leader = replay.lead(&req);
        // A callback on the same thread cannot wait on itself.
        assert!(replay.join(&req).is_none());
        let follower = thread::scope(|s| {
            s.spawn(|| {
                for different in [
                    Request {
                        scope: "different".into(),
                        ..req.clone()
                    },
                    Request {
                        prefix: "fn mul".into(),
                        ..req.clone()
                    },
                    Request {
                        suffix: "(value)".into(),
                        ..req.clone()
                    },
                    Request {
                        language: "go".into(),
                        ..req.clone()
                    },
                    Request {
                        symbols: "other".into(),
                        ..req.clone()
                    },
                    Request {
                        context: "other".into(),
                        ..req.clone()
                    },
                ] {
                    assert!(replay.join(&different).is_none());
                }
                replay.join(&req).unwrap()
            })
            .join()
            .unwrap()
        });
        assert_eq!(follower.wait(&|| true), Some(String::new()));
        leader.0.resolve(Outcome::Complete("value".into()));
        drop(leader);
        assert_eq!(follower.wait(&|| false).as_deref(), Some("value"));
        drop(follower);
        assert!(replay.join(&req).is_none());
        assert!(replay.flights.is_empty());
    }

    #[test]
    fn abandoned_flights_wake_waiters_and_reset_prevents_late_publication() {
        let req = Request::default();
        for reset in [false, true] {
            let mut replay = Replay::default();
            let leader = replay.lead(&req);
            let follower = leader.0.clone();
            thread::scope(|s| {
                let (entered, ready) = std::sync::mpsc::channel();
                let waiter = s.spawn(move || {
                    let start = Instant::now();
                    follower.wait(&|| {
                        entered.send(()).unwrap();
                        start.elapsed() > Duration::from_secs(5)
                    })
                });
                ready.recv_timeout(Duration::from_secs(5)).unwrap();
                if reset {
                    replay.clear();
                    leader.0.resolve(Outcome::Complete("stale".into()));
                    assert!(replay.flights.is_empty());
                }
                drop(leader);
                assert_eq!(waiter.join().unwrap(), None);
            });
        }
    }

    #[test]
    #[ignore = "requires the Qwen2.5-Coder 0.5B GGUF in TSUGU_MODEL"]
    fn concurrent_qwen_fim_shares_only_identical_scopes() {
        use std::sync::Barrier;
        let weights = Weights::new("TSUGU_MODEL", PathBuf::new());
        let model = Model::load(weights.path.as_ref().expect("set TSUGU_MODEL")).unwrap();
        weights.state.lock().unwrap().ready = Some(Arc::new(model));
        for (trial, shared) in [false, true, true, false].into_iter().enumerate() {
            let gate = Barrier::new(2);
            let before = weights.state.lock().unwrap().replay.ticket;
            let start = Instant::now();
            let run = |index| {
                let document = if shared { 0 } else { index };
                let request = Request {
                    op: "complete".into(),
                    scope: format!("fixture-{trial}-{document}"),
                    language: "rust".into(),
                    prefix: "fn add(a: i32, b: i32) -> i32 {\n    ".into(),
                    suffix: "\n}\n".into(),
                    ..Default::default()
                };
                gate.wait();
                weights.complete(&request, &|| false)
            };
            thread::scope(|s| {
                let task = s.spawn(|| run(1));
                assert_eq!(run(0), "a + b");
                assert_eq!(task.join().unwrap(), "a + b");
            });
            let elapsed = start.elapsed().as_millis();
            let launches = weights.state.lock().unwrap().replay.ticket - before;
            assert_eq!(launches, if shared { 1 } else { 2 });
            println!("Qwen FIM pair shared={shared} decodes={launches} elapsed_ms={elapsed}");
        }
    }

    #[test]
    fn synthetic_pressure_callback_releases_both_models_then_allows_recovery() {
        use std::io::Write;
        use std::sync::atomic::Ordering;

        let path = std::env::temp_dir().join(format!(
            "tsugu-pressure-{}-{}.gguf",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::File::create_new(&path)
            .unwrap()
            .write_all(&tsugu_inference::probes::tiny_gguf(true))
            .unwrap();
        let mut server = server(Weights {
            path: Some(path.clone()),
            state: Arc::default(),
        });
        server.kana.path = Some(path.clone());
        server.dict.insert("にほん", "日本", 1);
        let s = Arc::new(server);
        let request = |op: &str| {
            crate::answer(
                &s,
                Request {
                    op: op.into(),
                    scope: "pressure".into(),
                    language: "kana".into(),
                    value: "にほん".into(),
                    ..Default::default()
                },
                None,
                Instant::now(),
            )
            .unwrap()
        };
        let warm = || {
            assert_eq!(request("warm"), "");
            let deadline = Instant::now() + Duration::from_secs(5);
            while s.model.peek().is_none() || s.kana.peek().is_none() {
                assert!(Instant::now() < deadline, "background load timed out");
                thread::sleep(Duration::from_millis(1));
            }
        };
        warm();
        let active = s.model.peek().unwrap();
        let model = Arc::downgrade(&active);
        let kana = Arc::downgrade(&s.kana.peek().unwrap());
        let ticket = s.ranking.background();
        let flight = s.model.state.lock().unwrap().replay.lead(&repeat_request());
        let generation = s.generation.load(Ordering::Acquire);
        // Invoke the exact callback installed in libdispatch. No system
        // event, large allocation or production IPC command is needed.
        let notify = crate::pressure::callback(&s);
        let before = Instant::now();
        notify(std::ptr::null_mut());
        let after = Instant::now();
        assert_ne!(generation, s.generation.load(Ordering::Acquire));
        assert!(ticket.cancelled());
        assert!(matches!(*flight.0.outcome.lock().unwrap(), Outcome::Retry));
        assert!(kana.upgrade().is_none());
        assert_eq!(model.strong_count(), 1);
        drop(active);
        assert!(model.upgrade().is_none());
        let until = s.model.state.lock().unwrap().pressure_until.unwrap();
        assert!(until >= before + Duration::from_secs(30));
        assert!(until <= after + Duration::from_secs(30));
        assert_eq!(s.kana.state.lock().unwrap().pressure_until, Some(until));
        // Another notification renews the block. Warmup and a live
        // dictionary request must both leave the model slots empty.
        notify(std::ptr::null_mut());
        assert_eq!(request("warm"), "");
        let candidates: Vec<String> = serde_json::from_str(&request("convert")).unwrap();
        assert_eq!(candidates, s.dict.convert("にほん", 8));
        assert!(candidates.iter().any(|text| text == "日本"));
        for weights in [&s.model, &s.kana] {
            let mut state = weights.state.lock().unwrap();
            assert!(state.pressure_until.unwrap() >= until);
            assert!(state.ready.is_none() && !state.loading && state.retry.is_none());
            // Advance only the test's deadline, avoiding a 30-second sleep.
            state.pressure_until = Some(Instant::now());
        }
        warm();
        std::fs::remove_file(path).unwrap();
        let owner = Arc::downgrade(&s);
        drop(s);
        assert!(owner.upgrade().is_none());
        notify(std::ptr::null_mut());
    }

    #[test]
    fn pressure_discards_late_background_success_and_failure_after_cooldown() {
        use std::sync::mpsc::sync_channel;
        let timeout = Duration::from_secs(5);
        for success in [true, false] {
            let weights = Weights {
                path: Some("unused".into()),
                state: Arc::default(),
            };
            let (started, loading) = sync_channel(1);
            let (resume, paused) = sync_channel(1);
            assert!(weights
                .get_with(move |_| {
                    started.send(()).unwrap();
                    paused.recv_timeout(timeout).unwrap();
                    if success {
                        Model::from_bytes(tsugu_inference::probes::tiny_gguf(true))
                    } else {
                        Err("late failure".into())
                    }
                })
                .is_none());
            loading.recv_timeout(timeout).unwrap();
            weights.release(
                Duration::ZERO,
                Some(Instant::now() + Duration::from_secs(30)),
            );
            // Even after the deferral expires, the old loader has lost
            // its right to publish a model or impose a fresh retry delay.
            weights.state.lock().unwrap().pressure_until = Some(Instant::now());
            resume.send(()).unwrap();
            let deadline = Instant::now() + timeout;
            while weights.state.lock().unwrap().loading {
                assert!(Instant::now() < deadline, "background load timed out");
                thread::sleep(Duration::from_millis(1));
            }
            let state = weights.state.lock().unwrap();
            assert!(state.ready.is_none() && state.retry.is_none());
        }
    }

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
    fn repeated_edits_skip_parsing_only_after_prompt_validation() {
        let mut replay = Replay::default();
        let r = Request {
            scope: "doc".into(),
            language: "rust".into(),
            prefix: "fn check() {}\n// ".into(),
            suffix: "\n".into(),
            ..Request::default()
        };
        let prompt = tsugu_completion::code::enrich(&r);
        let ticket = miss(&mut replay, &r, &prompt);
        replay.finish(ticket, &r, prompt, "日本語");
        let edited = |tail: &str| Request {
            prefix: format!("{}{tail}", r.prefix),
            ..r.clone()
        };
        let typed = edited("日");
        assert_eq!(replay.exact(&typed), None);
        assert_eq!(
            replay.begin(&typed, &tsugu_completion::code::enrich(&typed)),
            Lookup::Hit("本語".into())
        );
        assert_eq!(replay.exact(&typed).as_deref(), Some("本語"));
        assert_eq!(replay.exact(&r).as_deref(), Some("日本語"));
        assert_eq!(replay.exact(&edited("月")), None);
        assert_eq!(replay.exact(&edited("日本")), None);
        for other in [
            Request {
                scope: "other".into(),
                ..typed.clone()
            },
            Request {
                suffix: "!".into(),
                ..typed.clone()
            },
            Request {
                prefix: typed.prefix.replace("check", "other"),
                ..typed.clone()
            },
            Request {
                symbols: "other".into(),
                ..typed.clone()
            },
        ] {
            assert_eq!(replay.exact(&other), None);
        }
        replay.clear();
        assert_eq!(replay.exact(&typed), None);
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
                // Force fresh inference after the interrupted stream. Merely
                // repeating one-letter argument names in the symbol provider
                // must not produce two adjacent operands without an operator.
                let cold = Request {
                    op: "preview".into(),
                    symbols: "a b".into(),
                    ..typed.clone()
                };
                assert_eq!(weights.complete(&cold, &|| false), " + b");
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
