//! The InputMethodKit Objective-C boundary. IMK creates one controller per client.
//! Never hold a RefCell borrow across a call to a client or the candidate panel.
#[cfg(feature = "appkit-probe")]
mod host_tests;
mod panel;
mod registrations;
mod warmup;
use crate::ghost::Ghost;
use objc2::{
    define_class, msg_send,
    rc::{Allocated, Retained},
    runtime::AnyObject,
    sel, AnyThread, ClassType, DefinedClass, MainThreadMarker, MainThreadOnly,
};
use objc2_app_kit::{NSApplication, NSWorkspace};
#[cfg(any(not(feature = "hosted-key-data"), test, feature = "appkit-probe"))]
use objc2_app_kit::{NSEvent, NSEventType};
use objc2_foundation::{NSArray, NSAttributedString, NSBundle, NSRange, NSString, NSURL};
use objc2_input_method_kit::{IMKCandidates, IMKInputController, IMKServer};
use std::{
    cell::{Cell, RefCell},
    sync::OnceLock,
};
use tsugu_ime::{translate, Context, Pending, Poll, Worker, SHIFT};
use tsugu_input::{Dictionary, Engine, Key, Output, Session};

#[link(name = "Carbon", kind = "framework")]
extern "C" {
    fn TISRegisterInputSource(url: *const NSURL) -> i32;
    fn IsSecureEventInputEnabled() -> u8;
}

const INSERT: NSRange = NSRange::new(isize::MAX as usize, isize::MAX as usize);

struct Settings {
    profiles: tsugu_ime::InputProfiles,
    dictionary: Dictionary,
    allow: Vec<String>,
    worker: Worker,
    ranker: Worker,
    timeout: std::time::Duration,
    rank_allow: Vec<String>,
    generation_allow: Vec<String>,
    precompute: Vec<String>,
    left_allow: Vec<String>,
    reconvert_allow: Vec<String>,
    ghost_allow: Vec<String>,
    learn_allow: Vec<String>,
    learn: std::sync::mpsc::SyncSender<tsugu_completion::Request>,
}

fn settings() -> &'static Settings {
    static SETTINGS: OnceLock<Settings> = OnceLock::new();
    SETTINGS.get_or_init(|| {
        let mut dictionary = Dictionary::default();
        let mut profiles = tsugu_ime::InputProfiles::default();
        let mut allow = Vec::new();
        let mut left_allow = Vec::new();
        let mut precompute = Vec::new();
        let mut generation_allow = Vec::new();
        let mut rank_allow = Vec::new();
        let mut reconvert_allow = Vec::new();
        let mut learn_allow = Vec::new();
        let mut ghost_allow = Vec::new();
        if let Ok(base) = tsugu_completion::state_dir() {
            profiles = tsugu_ime::InputProfiles::load(&base);
            dictionary = Dictionary::from_profile(&base)
                .unwrap_or_else(|_| Dictionary::default().with_overlays(&base));
            let list = |name: &str| tsugu_ime::read_allowlist(&base, name);
            left_allow = list("conversion-context.allow");
            generation_allow = list("generation.allow");
            rank_allow = list("conversion.allow");
            precompute = list("precompute.allow");
            precompute.retain(|app| generation_allow.contains(app) && rank_allow.contains(app));
            reconvert_allow = list("reconversion.allow");
            allow = list("completion.allow");
            learn_allow = list("learning.allow");
            ghost_allow = list("ghost.allow");
        }
        let (learn, receiver) = std::sync::mpsc::sync_channel(16);
        std::thread::spawn(move || {
            for req in receiver {
                let _ = tsugu_completion::call(&req);
            }
        });
        let generators = generation_allow.clone();
        let ranker = Worker::cancellable(move |ctx, cancelled| {
            tsugu_completion::call_cancellable(
                &tsugu_completion::Request {
                    op: if generators.contains(&ctx.scope) {
                        "offer_async"
                    } else {
                        "convert"
                    }
                    .into(),
                    scope: ctx.scope.clone(),
                    language: "kana".into(),
                    value: ctx.prefix.clone(),
                    // Rank jobs carry the reading and optional committed left window.
                    prefix: ctx.suffix.clone(),
                    ..Default::default()
                },
                rank_timeout(generators.contains(&ctx.scope)),
                cancelled,
            )
            .unwrap_or_default()
        });
        let config = std::env::var("TSUGU_COMPLETION_MS").ok().or_else(|| {
            NSBundle::mainBundle()
                .objectForInfoDictionaryKey(&NSString::from_str("TsuguCompletionMS"))?
                .downcast_ref::<NSString>()
                .map(|s| s.to_string())
        });
        let timeout = std::time::Duration::from_millis(tsugu_ime::deadline_ms(config.as_deref()));
        let worker = Worker::cancellable(move |ctx, cancelled| {
            tsugu_completion::call_cancellable(
                &tsugu_completion::Request {
                    op: "complete".into(),
                    scope: ctx.scope.clone(),
                    language: "text".into(),
                    prefix: ctx.prefix.clone(),
                    suffix: ctx.suffix.clone(),
                    ..Default::default()
                },
                timeout,
                cancelled,
            )
            .unwrap_or_default()
        });
        Settings {
            profiles,
            timeout,
            dictionary,
            allow,
            worker,
            ranker,
            rank_allow,
            generation_allow,
            precompute,
            left_allow,
            reconvert_allow,
            ghost_allow,
            learn_allow,
            learn,
        }
    })
}

// The marked range belongs to this specific asynchronous request. Keep
// document offsets local to the controller and out of the daemon protocol.
struct NativePending {
    generation: panel::Generation,
    submitted: std::time::Instant,
    job: Pending,
    anchor: Option<RankAnchor>,
}

impl NativePending {
    fn passive(context: Context) -> Option<Self> {
        let submitted = std::time::Instant::now();
        let job = settings().ranker.submit_for(context, rank_timeout(true))?;
        Some(Self {
            generation: panel::Generation::capture(),
            submitted,
            job,
            anchor: None,
        })
    }

    // A passive rank response has no UI consumer. Drop it before even
    // resolving the active client, which may reenter the controller.
    fn poll(&self) -> Option<Poll> {
        if !self.generation.still_latest() {
            return None;
        }
        match self.job.poll() {
            Poll::Ready(context, _) if context.caret == 0 && self.anchor.is_none() => None,
            other => Some(other),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct RankAnchor {
    revision: u64,
    mark: Option<NSRange>,
    selection: Option<NSRange>,
}

impl RankAnchor {
    fn capture(client: &AnyObject, revision: u64, mark: Option<NSRange>) -> Option<Self> {
        let selection = if let Some(range) = mark {
            // SAFETY: Both ranges are exposed by IMKTextInput. A candidate
            // must not follow a moved caret even inside the original mark.
            let selection: NSRange = unsafe { msg_send![client, selectedRange] };
            let current: NSRange = unsafe { msg_send![client, markedRange] };
            let end = range.location.checked_add(range.length)?;
            if current != range
                || range.length == 0
                || end >= isize::MAX as usize
                || selection.length != 0
                || !(range.location..=end).contains(&selection.location)
            {
                return None;
            }
            Some(selection)
        } else {
            None
        };
        Some(Self {
            revision,
            mark,
            selection,
        })
    }
}

#[cfg_attr(any(test, feature = "appkit-probe"), derive(Default))]
struct State {
    first_key: Cell<bool>,
    profiled: Cell<bool>,
    saved_words: registrations::Cursor,
    session: RefCell<Session>,
    panel: Option<Retained<IMKCandidates>>,
    presentation: panel::Presentation,
    candidates: RefCell<Vec<String>>,
    marked: Cell<bool>,
    reconversion: RefCell<Option<tsugu_ime::Reconversion>>,
    revision: Cell<u64>,
    selected: Cell<usize>,
    pending: RefCell<Option<NativePending>>,
    scheduled: Cell<bool>,
    warmup: warmup::Warmup,
    ghost: RefCell<Option<(panel::Generation, Ghost)>>,
    watching: Cell<bool>,
    displayed: Cell<Option<std::time::Instant>>,
    suggestion: RefCell<Option<(Context, String)>>,
}

// Only the disposable desktop build enables these probes. The normal
// binary has no runtime switch and records no events or input data.
#[inline]
fn hosted_stage(stage: &'static str) {
    if option_env!("TSUGU_HOSTED_PROBE").is_some() {
        // Only the preview is consumed repeatedly by the test host. Avoid
        // file opens in warm dispatch measurements for all other probes.
        thread_local! {
            static SEEN: Cell<u16> = const { Cell::new(0) };
        }
        let flag = match stage {
            "handle" => 1,
            "keydown" => 2,
            "translated" => 4,
            "marked" => 8,
            "recognized" => 16,
            "activated" => 32,
            "deactivated" => 64,
            "key-data" => 128,
            _ => 0,
        };
        if SEEN.get() & flag != 0 {
            return;
        }
        let Some(home) = std::env::var_os("HOME") else {
            return;
        };
        let directory = std::path::PathBuf::from(home).join(".tsugu-hosted-stages");
        if std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(directory.join(stage))
            .err()
            .is_none_or(|e| e.kind() == std::io::ErrorKind::AlreadyExists)
        {
            SEEN.set(SEEN.get() | flag);
        }
    }
}

impl State {
    fn clear_panel(&self) {
        self.reconversion.take();
        self.displayed.set(None);
        self.suggestion.take();
        self.ghost.take();
        self.candidates.take();
        if self.presentation.release() {
            if let Some(panel) = &self.panel {
                unsafe {
                    panel.hide();
                }
            }
        }
    }

    // Revoke the request and detach all composition state before calling
    // AppKit. Even a missing client or secure field must end the session.
    fn finish(&self, client: Option<&AnyObject>) {
        let revision = self.revision.get().wrapping_add(1);
        self.revision.set(revision);
        self.pending.take();
        let value = self.session.borrow_mut().flush();
        let deliver = self.marked.replace(false) || !value.is_empty();
        self.clear_panel();
        if let Some(client) = client {
            if deliver
                && self.revision.get() == revision
                && unsafe { IsSecureEventInputEnabled() } == 0
            {
                insert(client, &value);
            }
        }
    }
}

// IMK registers the candidate window with the server. Keep one strong
// reference for the server lifetime, even when every client disconnects.
// Only the UI is shared. Candidate strings and edits stay in each State.
thread_local! {
    static SERVER_PANEL: std::cell::OnceCell<Retained<IMKCandidates>> = const { std::cell::OnceCell::new() };
}

define_class!(
    // SAFETY: InputMethodKit initializes the superclass using its designated initializer.
    #[unsafe(super(IMKInputController))]
    #[name="TsuguInputController"]
    #[ivars=State]
    struct Controller;

    impl Controller {
        #[unsafe(method_id(initWithServer:delegate:client:))]
        fn init(
            this: Allocated<Self>,
            server: &IMKServer,
            delegate: Option<&AnyObject>,
            client: &AnyObject,
        ) -> Option<Retained<Self>> {
            hosted_stage("controller");
            let panel = SERVER_PANEL.with(|slot| slot.get().cloned());
            let this = this.set_ivars(State {
                first_key: Cell::new(true),
                profiled: Cell::new(false),
                saved_words: Default::default(),
                session: RefCell::new(Session::new(
                    Engine::Standard,
                    settings().dictionary.clone(),
                )),
                panel,
                selected: Cell::new(0),
                presentation: panel::Presentation::default(),
                candidates: RefCell::default(),
                marked: Cell::new(false),
                reconversion: RefCell::default(),
                revision: Cell::new(0),
                pending: RefCell::default(),
                scheduled: Cell::new(false),
                warmup: Default::default(),
                ghost: RefCell::default(),
                watching: Cell::new(false),
                displayed: Cell::new(None),
                suggestion: RefCell::default(),
            });
            unsafe { msg_send![super(this),initWithServer:server,delegate:delegate,client:client] }
        }

        #[unsafe(method(recognizedEvents:))]
        fn recognized_events(&self, _client: Option<&AnyObject>) -> usize {
            hosted_stage("recognized");
            1 << 10 // NSEventMaskKeyDown
        }

        // IMKServerInput requires a single event delivery convention.
        // Keep the hosted comparison mutually exclusive with the normal path.
        #[cfg(not(feature = "hosted-key-data"))]
        #[unsafe(method(handleEvent:client:))]
        fn handle(&self, event: Option<&NSEvent>, client: Option<&AnyObject>) -> bool {
            hosted_stage("handle");
            event.zip(client).is_some_and(|(event, client)| {
                if event.r#type() != NSEventType::KeyDown {
                    return false;
                }
                self.dispatch(client, || (event.keyCode(), event.modifierFlags().bits()),
                              |code, flags| decode_key(event, code, flags))
            })
        }

        #[cfg(feature = "hosted-key-data")]
        #[unsafe(method(inputText:key:modifiers:client:))]
        fn key_data(&self, text: Option<&NSString>, code: isize, flags: usize, client: Option<&AnyObject>) -> bool {
            hosted_stage("key-data");
            u16::try_from(code).ok().zip(client).is_some_and(|(code, client)| {
                self.dispatch(client, || (code, flags),
                              |code, flags| decode_units(code, flags, || text))
            })
        }

        #[unsafe(method(commitComposition:))]
        fn commit(&self, client: Option<&AnyObject>) {
            self.finish_client(client);
        }

        #[unsafe(method(activateServer:))]
        fn activate(&self, client: Option<&AnyObject>) {
            panel::Generation::activate();
            // Record only completed superclass activation, separate from
            // event mask negotiation and the first delivered key.
            unsafe {
                let _: () = msg_send![super(self),activateServer:client];
            }
            hosted_stage("activated");
        }

        #[unsafe(method(deactivateServer:))]
        fn deactivate(&self, client: Option<&AnyObject>) {
            self.finish_client(client);
            let state = self.ivars();
            if state.profiled.replace(false) {
                // Finish the outgoing client before restoring its default.
                let dictionary = state.session.borrow().dictionary().clone();
                state.session.replace(Session::new(Engine::Standard, dictionary));
            }
            state.first_key.set(true);
            unsafe {
                let _: () = msg_send![super(self),deactivateServer:client];
            }
            hosted_stage("deactivated");
        }

        #[unsafe(method_id(candidates:))]
        fn candidates(&self, _client: Option<&AnyObject>) -> Retained<NSArray<NSString>> {
            let state = self.ivars();
            let secure = unsafe { IsSecureEventInputEnabled() } != 0;
            state.presentation.snapshot(secure, || {
                candidate_array(&state.candidates.borrow(), state.selected.get())
            }).unwrap_or_else(|| NSArray::from_retained_slice(&[]))
        }

        #[unsafe(method(candidateSelectionChanged:))]
        fn highlight(&self, _value: Option<&NSAttributedString>) {}

        #[unsafe(method(candidateSelected:))]
        fn selected(&self, value: Option<&NSAttributedString>) {
            if unsafe { IsSecureEventInputEnabled() } != 0 {
                self.ivars().finish(None);
                return;
            }
            let Some(value) = value else {
                return;
            };
            let Some(ticket) = self.ivars().presentation.current() else {
                return;
            };
            let revision = self.ivars().revision.get();
            let Some(client) = self.client_object() else {
                self.ivars().finish(None);
                return;
            };
            let selected = value.string().to_string();
            if self.ivars().revision.get() != revision || self.ivars().presentation.current() != Some(ticket) {
                return;
            }
            let index = self
                .ivars()
                .candidates
                .borrow()
                .iter()
                .position(|s| s == &selected);
            if let Some(i) = index {
                self.ivars().pending.take();
                if self.ivars().suggestion.borrow().is_some() {
                    self.accept(&client, false);
                    return;
                }
                if self.ivars().reconversion.borrow().is_some() {
                    self.ivars().reselect(&client, Key::Select(i), can_reconvert);
                    return;
                }
                self.learn(&client, i);
                if self.ivars().revision.get() != revision || self.ivars().presentation.current() != Some(ticket) {
                    return;
                }
                let mut session = self.ivars().session.borrow_mut();
                let out = session.handle(Key::Select(i));

                drop(session);
                self.apply(&client, out);
            }
        }

        #[unsafe(method(tsuguPrecompute:))]
        fn precompute(&self, _arg: Option<&AnyObject>) {
            let state = self.ivars();
            let revision = state.revision.get();
            match state.warmup.fire(revision, std::time::Instant::now()) {
                warmup::Action::Stop => return,
                warmup::Action::Wait(delay) => return self.schedule_warmup(delay),
                warmup::Action::Start => {}
            }
            if !state.marked.get() || state.pending.borrow().is_some()
                || unsafe { IsSecureEventInputEnabled() } != 0 {
                return;
            }
            let Some(client) = self.client_object() else { return };
            let Some((ctx, anchor)) = self.rank_context(&client, None, true) else { return };
            if revision != state.revision.get() || anchor.mark.is_none()
                || !permitted(&settings().precompute, &ctx.scope)
                || revision != state.revision.get() {
                return;
            }
            // No anchor means the poll callback discards the reply. A new
            // Space request must independently verify the post-conversion
            // document and selection. Only the daemon's scoped cache survives.
            if let Some(passive) = NativePending::passive(ctx) {
                state.pending.replace(Some(passive));
                self.schedule();
            }
        }

        #[unsafe(method(tsuguPoll:))]
        fn poll(&self, _arg: Option<&AnyObject>) {
            let state = self.ivars();
            state.scheduled.set(false);
            let rev = state.revision.get();
            let result = state.pending.borrow().as_ref().and_then(NativePending::poll);
            if matches!(result, Some(Poll::Wait)) {
                self.schedule();
                return;
            }
            let Some(pending) = state.pending.take() else { return };
            if let Some(Poll::Ready(context, s)) = result {
                let Some(Some(client)) = pending.generation.read(|| self.client_object()) else {
                    return;
                };
                if rev != state.revision.get() {
                    return;
                }
                if context.caret == 0 {
                    if let Some(anchor) = pending.anchor {
                        self.rerank(&client, context, anchor, pending.submitted, &s);
                    }
                    return;
                }
                if self.context(&client, Some(&context)).as_ref() != Some(&context)
                    || rev != state.revision.get() || !pending.generation.still_latest() {
                    return;
                }
                self.preview(&client, context, s);
            }
        }

        #[unsafe(method(tsuguWatch:))]
        fn watch(&self, _arg: Option<&AnyObject>) {
            self.ivars().watching.set(false);
            if self.ivars().suggestion.borrow().is_some() {
                self.check_preview();
            }
        }
    }
);

fn candidate_array(values: &[String], selected: usize) -> Retained<NSArray<NSString>> {
    let start = if selected < values.len() { selected } else { 0 };
    let (before, after) = values.split_at(start);
    let strings: Vec<_> = after
        .iter()
        .chain(before)
        .map(|value| NSString::from_str(value))
        .collect();
    NSArray::from_retained_slice(&strings)
}

fn insert(client: &AnyObject, text: &str) {
    replace(client, text, INSERT)
}

fn mark(client: &AnyObject, preedit: &str, cursor_utf16: usize) {
    hosted_stage("marked");
    let text = NSString::from_str(preedit);
    let caret = NSRange::new(cursor_utf16, 0);
    // SAFETY: IMKTextInput uses UTF-16 offsets and takes both ranges by value.
    unsafe {
        let _: () =
            msg_send![client,setMarkedText:&*text,selectionRange:caret,replacementRange:INSERT];
    }
}

fn replace(client: &AnyObject, text: &str, range: NSRange) {
    let value = NSString::from_str(text);
    // SAFETY: IMK provides a client conforming to IMKTextInput.
    unsafe {
        let _: () = msg_send![client,insertText:&*value,replacementRange:range];
    }
}

#[cfg(any(not(feature = "hosted-key-data"), test, feature = "appkit-probe"))]
fn decode_key(event: &NSEvent, code: u16, flags: usize) -> Option<Key> {
    decode_units(code, flags, || event.characters())
}

fn decode_units<T: std::ops::Deref<Target = NSString>>(
    code: u16,
    flags: usize,
    characters: impl FnOnce() -> Option<T>,
) -> Option<Key> {
    // Most keys carry one UTF-16 code unit. Keep the common path on the stack.
    let mut bytes = [0u8; 4];
    translate(code, flags, "").or_else(|| {
        // translate already handled all supported modified shortcuts.
        if flags & (tsugu_ime::CONTROL | tsugu_ime::COMMAND | tsugu_ime::OPTION) != 0 {
            return None;
        }
        let text = characters()?;
        let c = match text.length() {
            1 => char::from_u32(text.characterAtIndex(0) as u32)?,
            2 => {
                let units = [text.characterAtIndex(0), text.characterAtIndex(1)];
                let mut iter = char::decode_utf16(units);
                let c = iter.next()?.ok()?;
                if iter.next().is_some() {
                    return None;
                }
                c
            }
            _ => return None,
        };
        translate(code, flags, c.encode_utf8(&mut bytes))
    })
}

#[cfg(any(test, feature = "appkit-probe"))]
fn deliver(client: &AnyObject, was_marked: &Cell<bool>, out: &Output) {
    deliver_current(client, was_marked, out, &Cell::new(0));
}

fn deliver_current(
    client: &AnyObject,
    was_marked: &Cell<bool>,
    out: &Output,
    revision: &Cell<u64>,
) {
    let marked = was_marked.replace(!out.preedit.is_empty());
    if !out.commit.is_empty() {
        let before = revision.get();
        insert(client, &out.commit);
        // insertText: may synchronously finish the *next* composition.
        // Re-marking it would duplicate text or overwrite a new edit.
        if revision.get() != before {
            return;
        }
    }
    if !out.preedit.is_empty() || (marked && out.commit.is_empty()) {
        mark(client, &out.preedit, out.cursor_utf16);
    }
}

// A moved mark can have the very same 40-unit left context. Check the
// original range before reading anything from the new insertion point.
fn ranking_window(client: &AnyObject, expected: Option<NSRange>) -> Option<(String, NSRange)> {
    // SAFETY: IMKTextInput exposes the active marked range in UTF-16.
    unsafe {
        let range: NSRange = msg_send![client, markedRange];
        if expected.is_some_and(|old| old != range) {
            return None;
        }
        let left = committed_left(client, range)?;
        let current: NSRange = msg_send![client, markedRange];
        (current == range).then_some((left, range))
    }
}

// A host can return a shortened substring or split a surrogate pair at
// either end of a bounded range. Validate the exact UTF-16 reply before
// converting it, without fetching text outside the permitted range.
fn client_text(text: &NSString, requested: usize) -> Option<String> {
    let mut buffer = [0u16; 128 + 64];
    if requested > buffer.len() || text.length() != requested {
        return None;
    }
    // SAFETY: The retained string spans exactly this range. The buffer
    // has space for all requested code units and is not retained by Cocoa.
    unsafe {
        text.getCharacters_range(
            std::ptr::NonNull::from(&mut buffer).cast(),
            NSRange::new(0, requested),
        );
    }
    let value = String::from_utf16(&buffer[..requested]).ok()?;
    (!value.contains('\u{fffd}')).then_some(value)
}

// Never request the marked text itself or any text after it.
fn committed_left(client: &AnyObject, marked: NSRange) -> Option<String> {
    // SAFETY: The caller has verified the IMKTextInput client and its permissions.
    unsafe {
        let length: isize = msg_send![client, length];
        if length < 0
            || length == isize::MAX
            || marked.length == 0
            || marked.location.checked_add(marked.length)? > length as usize
        {
            return None;
        }
        let units = marked.location.min(40);
        if units == 0 {
            return Some(String::new());
        }
        let range = NSRange::new(marked.location - units, units);
        let text: Option<Retained<NSAttributedString>> =
            msg_send![client, attributedSubstringFromRange:range];
        client_text(&text?.string(), units)
    }
}

// Caller has verified the bundle and the collapsed selection. Never trust
// the client to return the requested number of UTF-16 units.
fn read_window(client: &AnyObject, caret: usize) -> Option<(String, String)> {
    if !(1..isize::MAX as usize).contains(&caret) {
        return None;
    }
    // SAFETY: The client implements IMKTextInput. Document length is signed.
    unsafe {
        let len = caret.min(128);
        let length: isize = msg_send![client, length];
        if length == isize::MAX || length < caret as isize {
            return None;
        }
        let right = (length as usize - caret).min(64);
        let range = NSRange::new(caret - len, len + right);
        let text: Option<Retained<NSAttributedString>> =
            msg_send![client,attributedSubstringFromRange:range];
        tsugu_ime::split_context(client_text(&text?.string(), len + right)?, len, right)
    }
}

impl Controller {
    fn finish_client(&self, client: Option<&AnyObject>) {
        if let Some(client) = client {
            self.ivars().finish(Some(client));
        } else {
            self.ivars().finish(self.client_object().as_deref());
        }
    }

    fn client_object(&self) -> Option<Retained<AnyObject>> {
        unsafe { msg_send![self, client] }
    }
    fn clear_panel(&self) {
        self.ivars().clear_panel();
    }
    fn apply(&self, client: &AnyObject, out: Output) {
        let revision = self.ivars().revision.get();
        deliver_current(client, &self.ivars().marked, &out, &self.ivars().revision);
        // The client can synchronously deactivate during marked-text delivery.
        if self.ivars().revision.get() != revision {
            return;
        }
        self.ivars().selected.set(out.selected);
        self.ivars().present(out.candidates);
        if !out.commit.is_empty() && out.preedit.is_empty() {
            self.predict(client);
        }
    }
    fn context(&self, client: &AnyObject, expected: Option<&Context>) -> Option<Context> {
        if settings().allow.is_empty() || unsafe { IsSecureEventInputEnabled() } != 0 {
            return None;
        }
        // Only read a bounded window for explicitly enabled bundle IDs.
        unsafe {
            let id: Option<Retained<NSString>> = msg_send![client, bundleIdentifier];
            let scope = id?.to_string();
            if !permitted(&settings().allow, &scope) {
                return None;
            }
            let selection: NSRange = msg_send![client, selectedRange];
            if !tsugu_ime::can_read_context(
                IsSecureEventInputEnabled() != 0,
                &settings().allow,
                &scope,
                selection.location,
                selection.length,
            ) {
                return None;
            }
            let caret = selection.location;
            if expected.is_some_and(|ctx| !ctx.same_anchor(&scope, caret)) {
                return None;
            }
            let (prefix, suffix) = read_window(client, caret)?;
            let current: NSRange = msg_send![client, selectedRange];
            let current_id: Option<Retained<NSString>> = msg_send![client, bundleIdentifier];
            if current != selection
                || current_id?.to_string() != scope
                || !permitted(&settings().allow, &scope)
            {
                return None;
            }
            Some(Context {
                scope,
                caret,
                prefix,
                suffix,
            })
        }
    }
    fn predict(&self, client: &AnyObject) {
        if self.ivars().panel.is_none() {
            return;
        }
        let revision = self.ivars().revision.get();
        let generation = panel::Generation::capture();
        if let Some(job) = self
            .context(client, None)
            .filter(|_| revision == self.ivars().revision.get() && generation.still_latest())
            .and_then(|c| settings().worker.submit_for(c, settings().timeout))
        {
            self.ivars().pending.replace(Some(NativePending {
                generation,
                job,
                anchor: None,
                submitted: std::time::Instant::now(),
            }));
            self.schedule();
        }
    }
    fn schedule(&self) {
        if !self.ivars().scheduled.replace(true) {
            let nil: Option<&AnyObject> = None;
            unsafe {
                let _: () = msg_send![self,performSelector:sel!(tsuguPoll:),withObject:nil,afterDelay:0.008_f64];
            }
        }
    }
    fn accept(&self, client: &AnyObject, partial: bool) -> bool {
        self.ivars().accept(
            client,
            partial,
            |ctx| self.context(client, Some(ctx)),
            || self.predict(client),
        )
    }
}

pub fn run() {
    #[cfg(feature = "appkit-probe")]
    if std::env::args().nth(1).as_deref() == Some("--test-appkit") {
        return host_tests::run();
    }
    let mtm = MainThreadMarker::new().expect("Application must run on the main thread");
    if std::env::args().nth(1).as_deref() == Some("--register") {
        let url = NSBundle::mainBundle().bundleURL();
        // SAFETY: NSURL is toll-free bridged to CFURLRef and stays alive during registration.
        if unsafe { TISRegisterInputSource(&*url) } != 0 {
            eprintln!("Registration failed");
            std::process::exit(1);
        }
        return;
    }
    let app = NSApplication::sharedApplication(mtm);
    Controller::class();
    if option_env!("TSUGU_HOSTED_PROBE").is_some() {
        // Inspect only this subclass. An inherited selector says nothing
        // about which entry point this build actually registered.
        let methods = Controller::class().instance_methods();
        let defines = |selector| methods.iter().any(|m| m.name() == selector);
        let key_data = cfg!(feature = "hosted-key-data");
        assert_eq!(defines(sel!(inputText:key:modifiers:client:)), key_data);
        assert_eq!(defines(sel!(handleEvent:client:)), !key_data);
        hosted_stage(if key_data {
            "route-key-data"
        } else {
            "route-event"
        });
    }
    settings();
    let name = NSString::from_str("org.tsugu.inputmethod.Tsugu_Connection");
    let id = NSString::from_str("org.tsugu.inputmethod.Tsugu");
    let server = unsafe {
        IMKServer::initWithName_bundleIdentifier(IMKServer::alloc(), Some(&name), Some(&id))
    }
    .expect("InputMethodKit registration failed");
    let panel = unsafe {
        IMKCandidates::initWithServer_panelType(IMKCandidates::alloc(mtm), Some(&server), 1)
    }
    .expect("Cannot create candidate panel");
    // The controller must see Return and Escape before the shared panel.
    // SAFETY: preserve the framework's options and set its public NSString
    // key to the required NSNumber on a mutable copy on the main thread.
    unsafe {
        use objc2_foundation::{NSMutableDictionary, NSNumber};
        use objc2_input_method_kit::IMKCandidatesSendServerKeyEventFirst;
        let attrs: Retained<NSMutableDictionary> = match panel.attributes() {
            Some(existing) => msg_send![&*existing, mutableCopy],
            None => NSMutableDictionary::new(),
        };
        let yes = NSNumber::new_bool(true);
        let key = IMKCandidatesSendServerKeyEventFirst;
        let _: () = msg_send![&*attrs, setObject: &*yes, forKey: key];
        panel.setAttributes(Some(&attrs));
    }
    if std::env::args().nth(1).as_deref() == Some("--self-test") {
        unsafe {
            panel.hide();
        }
        return;
    }
    hosted_stage("server");
    SERVER_PANEL.with(|slot| assert!(slot.set(panel).is_ok()));
    app.run();
}
impl Controller {
    fn dispatch(
        &self,
        client: &AnyObject,
        fields: impl FnOnce() -> (u16, usize),
        decode: impl FnOnce(u16, usize) -> Option<Key>,
    ) -> bool {
        hosted_stage("keydown");
        let state = self.ivars();
        if unsafe { IsSecureEventInputEnabled() } != 0 {
            hosted_stage("secure");
            state.finish(None);
            return false;
        }
        state.revision.set(state.revision.get().wrapping_add(1));
        state.pending.take();
        // Keep the dictionary stable throughout an active edit.
        state.saved_words.refresh(
            &state.session,
            state.marked.get() || state.reconversion.borrow().is_some(),
        );
        // IMK may create a controller before its host is frontmost. Resolve
        // the profile once, before the first non-secure key (including a
        // manual mode shortcut), never in the middle of an active edit.
        if state.first_key.replace(false) && !settings().profiles.is_empty() && !state.marked.get()
        {
            let revision = state.revision.get();
            let id: Option<Retained<NSString>> = unsafe { msg_send![client, bundleIdentifier] };
            let foreground = foreground_bundle();
            if state.revision.get() != revision || unsafe { IsSecureEventInputEnabled() } != 0 {
                return false;
            }
            if let Some(id) = id {
                let session = settings().profiles.start(
                    &id.to_string(),
                    foreground.as_deref(),
                    false,
                    state.session.borrow().dictionary(),
                );
                if let Some(session) = session {
                    state.session.replace(session);
                    state.profiled.set(true);
                }
            }
        }
        let (code, flags) = fields();
        let modifiers = tsugu_ime::shortcut_modifiers(flags);
        if code == 48 && modifiers & !SHIFT == 0 && state.suggestion.borrow().is_some() {
            return self.accept(client, modifiers & SHIFT != 0);
        }
        if state.suggestion.borrow().is_some() {
            self.clear_panel();
            if code == 53 && modifiers == 0 {
                return true;
            }
        }
        if state.reconversion.borrow().is_some() {
            let key = translate(code, flags, "");
            if let Some(key) =
                key.filter(|k| matches!(k, Key::Enter | Key::Up | Key::Down | Key::Space))
            {
                return state.reselect(client, key, can_reconvert);
            }
            self.clear_panel();
            if key.is_some_and(tsugu_ime::Reconversion::is_cancel) {
                return true;
            }
        }
        if code == 15 && modifiers == (tsugu_ime::CONTROL | SHIFT) && !state.marked.get() {
            return state.panel.is_some()
                && !settings().reconvert_allow.is_empty()
                && state.begin_reconversion(client, can_reconvert);
        }
        let Some(key) = decode(code, flags) else {
            return false;
        };
        let rank = key == Key::Space
            && state.candidates.borrow().is_empty()
            && !settings().rank_allow.is_empty();
        if matches!(key, Key::Enter | Key::CommitSegment) && !state.candidates.borrow().is_empty() {
            let revision = state.revision.get();
            let ticket = state.presentation.current();
            self.learn(client, state.selected.get());
            if revision != state.revision.get() || ticket != state.presentation.current() {
                return false;
            }
        }
        hosted_stage("translated");
        let out = state.session.borrow_mut().handle(key);
        let registration = state.session.borrow_mut().take_registration_with_okuri();
        if let Some((reading, value, suffix)) = registration {
            if tsugu_completion::state_dir()
                .and_then(|base| {
                    registrations::save(&base, &settings().dictionary, &reading, &value, &suffix)
                })
                .is_err()
            {
                state
                    .saved_words
                    .rollback(&state.session, &settings().dictionary);
                eprintln!("Could not persist dictionary registration.");
            }
        }
        if !out.handled {
            return tsugu_ime::keep_marked_navigation(key, flags, state.marked.get(), &out);
        }
        let rank = rank && !out.candidates.is_empty();
        let rev = state.revision.get();
        if !settings().precompute.is_empty()
            && state.session.borrow().engine() == Engine::Standard
            && state
                .warmup
                .arm_with_clock(rev, std::time::Instant::now, &out)
        {
            self.schedule_warmup(warmup::DELAY);
        }
        self.apply(client, out);
        if rank && rev == state.revision.get() && state.presentation.current().is_some() {
            let generation = panel::Generation::capture();
            if let Some((ctx, anchor)) = self
                .rank_context(client, None, false)
                .filter(|_| state.revision.get() == rev && generation.still_latest())
            {
                let submitted = std::time::Instant::now();
                let timeout = rank_timeout(settings().generation_allow.contains(&ctx.scope));
                if let Some(job) = settings().ranker.submit_for(ctx, timeout) {
                    state.pending.replace(Some(NativePending {
                        generation,
                        job,
                        anchor: Some(anchor),
                        submitted,
                    }));
                    self.schedule();
                }
            }
        }
        true
    }

    fn schedule_warmup(&self, delay: std::time::Duration) {
        let nil: Option<&AnyObject> = None;
        // SAFETY: The one-argument selector is registered on this controller.
        unsafe {
            let _: () = msg_send![self,performSelector:sel!(tsuguPrecompute:),withObject:nil,afterDelay:delay.as_secs_f64()];
        }
    }

    // A zero caret denotes a rank request. Text completions require a nonzero caret.
    fn rank_context(
        &self,
        client: &AnyObject,
        expected: Option<(&str, Option<NSRange>)>,
        precompute: bool,
    ) -> Option<(Context, RankAnchor)> {
        if unsafe { IsSecureEventInputEnabled() } != 0 {
            return None;
        }
        let id: Option<Retained<NSString>> = unsafe { msg_send![client, bundleIdentifier] };
        let scope = id?.to_string();
        if (precompute && !settings().precompute.contains(&scope))
            || expected.is_some_and(|(s, _)| s != scope)
            || !permitted(&settings().rank_allow, &scope)
        {
            return None;
        }
        let prefix = self.ivars().session.borrow().reading();
        if prefix.is_empty() {
            return None;
        }
        let (suffix, mark) = if permitted(&settings().left_allow, &scope) {
            if matches!(expected, Some((_, None))) {
                return None;
            }
            let (left, range) = ranking_window(client, expected.and_then(|(_, mark)| mark))?;
            let id: Option<Retained<NSString>> = unsafe { msg_send![client, bundleIdentifier] };
            if id?.to_string() != scope || !permitted(&settings().left_allow, &scope) {
                return None;
            }
            (left, Some(range))
        } else if settings().generation_allow.contains(&scope) {
            // Only the range, never document text, without context permission.
            let range: NSRange = unsafe { msg_send![client, markedRange] };
            if range.length == 0
                || range.location.checked_add(range.length)? >= isize::MAX as usize
                || !permitted(&settings().generation_allow, &scope)
            {
                return None;
            }
            (String::new(), Some(range))
        } else {
            (String::new(), None)
        };
        let anchor = RankAnchor::capture(client, self.ivars().revision.get(), mark)?;
        let id: Option<Retained<NSString>> = unsafe { msg_send![client, bundleIdentifier] };
        if id?.to_string() != scope
            || !permitted(&settings().rank_allow, &scope)
            || self.ivars().revision.get() != anchor.revision
        {
            return None;
        }
        Some((
            Context {
                scope,
                caret: 0,
                prefix,
                suffix,
            },
            anchor,
        ))
    }
    fn rerank(
        &self,
        client: &AnyObject,
        context: Context,
        anchor: RankAnchor,
        submitted: std::time::Instant,
        response: &str,
    ) {
        if self.ivars().revision.get() != anchor.revision {
            return;
        }
        let Some(ticket) = self.ivars().presentation.current() else {
            return;
        };
        let current = self.rank_context(client, Some((&context.scope, anchor.mark)), false);
        if self.ivars().presentation.current() != Some(ticket) {
            return;
        }
        match rank_reply(
            &self.ivars().session,
            context,
            anchor,
            current,
            submitted,
            response,
        ) {
            Some(RankUpdate::Panel(values)) => self.ivars().present(values),
            Some(RankUpdate::Reorder(out)) => self.apply(client, out),
            None => {}
        }
    }
}

enum RankUpdate {
    // Appending may refresh the panel but never rewrite marked text.
    Panel(Vec<String>),
    Reorder(Output),
}

fn rank_reply(
    session: &RefCell<Session>,
    context: Context,
    anchor: RankAnchor,
    current: Option<(Context, RankAnchor)>,
    submitted: std::time::Instant,
    response: &str,
) -> Option<RankUpdate> {
    let (now, current_anchor) = current?;
    if anchor != current_anchor || context != now {
        return None;
    }
    let (preferred, extra) = if settings().generation_allow.contains(&context.scope) {
        let (_, extra) = serde_json::from_str::<(Vec<String>, Option<String>)>(response).ok()?;
        // A generator abstention cannot reorder or select a dictionary item.
        (Vec::new(), Some(extra?))
    } else {
        (serde_json::from_str::<Vec<String>>(response).ok()?, None)
    };
    if submitted.elapsed() >= rank_timeout(extra.is_some()) {
        return None;
    }
    let mut session = session.borrow_mut();
    if let Some(text) = extra {
        let output = session.offer_candidate(&context.prefix, &text)?;
        Some(RankUpdate::Panel(output.candidates))
    } else {
        session
            .reorder_candidates(&preferred)
            .map(RankUpdate::Reorder)
    }
}

fn rank_timeout(append_only: bool) -> std::time::Duration {
    std::time::Duration::from_millis(if append_only { 520 } else { 50 })
}

fn foreground_bundle() -> Option<String> {
    NSWorkspace::sharedWorkspace()
        .frontmostApplication()
        .and_then(|app| app.bundleIdentifier())
        .map(|s| s.to_string())
}

fn permitted(allow: &[String], scope: &str) -> bool {
    if allow.is_empty() {
        return false;
    }
    let foreground = foreground_bundle();
    tsugu_ime::allowed(
        unsafe { IsSecureEventInputEnabled() } != 0,
        allow,
        scope,
        foreground.as_deref(),
    )
}

impl Controller {
    fn learn(&self, client: &AnyObject, index: usize) {
        if settings().learn_allow.is_empty() {
            return;
        }
        let state = self.ivars();
        let revision = state.revision.get();
        let Some((_, Some(scope))) = state.presentation.read_current(|| {
            let id: Option<Retained<NSString>> = unsafe { msg_send![client, bundleIdentifier] };
            let scope = id?.to_string();
            permitted(&settings().learn_allow, &scope).then_some(scope)
        }) else {
            return;
        };
        if revision != state.revision.get() {
            return;
        }
        let Some(value) = state.candidates.borrow().get(index).cloned() else {
            return;
        };
        let prefix = self.ivars().session.borrow().reading();
        if prefix.is_empty() {
            return;
        }
        let _ = settings().learn.try_send(tsugu_completion::Request {
            op: "learn".into(),
            scope,
            language: "kana".into(),
            prefix,
            value,
            ..Default::default()
        });
    }
    fn preview(&self, client: &AnyObject, ctx: Context, text: String) {
        if !ctx.allows_insertion(&text) {
            return;
        }
        let revision = self.ivars().revision.get();
        let generation = panel::Generation::capture();
        let ghost = if ctx.suffix.lines().next().is_none_or(str::is_empty)
            && permitted(&settings().ghost_allow, &ctx.scope)
        {
            Ghost::show(client, &text)
        } else {
            None
        };
        if self.ivars().revision.get() != revision
            || !generation.still_latest()
            || unsafe { IsSecureEventInputEnabled() } != 0
        {
            return;
        }
        self.ivars().displayed.set(Some(std::time::Instant::now()));
        self.ivars().suggestion.replace(Some((ctx, text.clone())));
        if let Some(ghost) = ghost {
            self.ivars().ghost.replace(Some((generation, ghost)));
        } else {
            self.ivars().present(vec![text]);
        }
        self.schedule_watch();
    }
    fn schedule_watch(&self) {
        if !self.ivars().watching.replace(true) {
            let nil: Option<&AnyObject> = None;
            unsafe {
                let _: () = msg_send![self,performSelector:sel!(tsuguWatch:),withObject:nil,afterDelay:0.12_f64];
            }
        }
    }
    fn check_preview(&self) {
        let state = self.ivars();
        let revision = state.revision.get();
        let Some(start) = state.displayed.get() else {
            self.clear_panel();
            return;
        };
        let current = state.ghost.borrow().as_ref().map_or_else(
            || state.presentation.acceptance().is_some(),
            |(generation, _)| generation.still_latest(),
        );
        if !current {
            self.clear_panel();
            return;
        }
        if start.elapsed() >= std::time::Duration::from_secs(5) {
            let hosted = option_env!("TSUGU_HOSTED_PROBE").is_some()
                && state
                    .suggestion
                    .borrow()
                    .as_ref()
                    .is_some_and(|(ctx, _)| ctx.scope == "org.tsugu.tests.InputTab");
            self.clear_panel();
            if hosted && !state.watching.get() && state.suggestion.borrow().is_none() {
                hosted_stage("tab-expired");
            }
            return;
        }
        let Some(client) = self.client_object() else {
            self.clear_panel();
            return;
        };
        let expected = state
            .suggestion
            .borrow()
            .as_ref()
            .map(|(ctx, _)| ctx.clone());
        let Some(expected) = expected else { return };
        // The native fallback panel has no ghost geometry. Validate the
        // document even when a host changes text without sending a key event.
        let current = self.context(&client, Some(&expected));
        if revision != state.revision.get() {
            return;
        }
        if !expected.preview_valid(current.as_ref(), start.elapsed()) {
            self.clear_panel();
            return;
        }
        let ghost = state.ghost.take();
        let valid = ghost
            .as_ref()
            .is_none_or(|(generation, g)| generation.read(|| g.valid(&client)) == Some(true));
        if revision != state.revision.get() {
            return;
        }
        if !valid {
            self.clear_panel();
            return;
        }
        state.ghost.replace(ghost);
        // IMK may show its window asynchronously. Use this existing,
        // context-validated timer until the test panel really is visible.
        // The entire probe folds away in a normal build.
        if option_env!("TSUGU_HOSTED_PROBE").is_some()
            && expected.scope == "org.tsugu.tests.InputTab"
        {
            thread_local! {
                static REPORTED: Cell<Option<std::num::NonZeroU64>> = const { Cell::new(None) };
            }
            if let (Some(ticket), Some(panel)) = (state.presentation.current(), &state.panel) {
                // SAFETY: the main-thread controller retains the panel.
                if REPORTED.get() != Some(ticket)
                    && unsafe { panel.isVisible() }
                    && state.presentation.current() == Some(ticket)
                    && state.revision.get() == revision
                    && unsafe { IsSecureEventInputEnabled() } == 0
                {
                    REPORTED.set(Some(ticket));
                    hosted_stage("tab-preview");
                }
            }
        }
        self.schedule_watch();
    }
}

fn can_reconvert(scope: &str) -> bool {
    permitted(&settings().reconvert_allow, scope)
}

fn selection(
    client: &AnyObject,
    allowed: impl Fn(&str) -> bool,
    expected: Option<&tsugu_ime::Reconversion>,
) -> Option<tsugu_ime::Selection> {
    // SAFETY: only IMKTextInput clients are queried, and only after opt-in.
    unsafe {
        let id: Option<Retained<NSString>> = msg_send![client, bundleIdentifier];
        let scope = id?.to_string();
        if !allowed(&scope) {
            return None;
        }
        let range: NSRange = msg_send![client, selectedRange];
        if expected.is_some_and(|p| !p.same_range(&scope, range.location, range.length)) {
            return None;
        }
        let doc: isize = msg_send![client, length];
        if !tsugu_ime::valid_selection(range.location, range.length, doc) {
            return None;
        }
        let value: Option<Retained<NSAttributedString>> =
            msg_send![client,attributedSubstringFromRange:range];
        let text = client_text(&value?.string(), range.length)?;
        let again: NSRange = msg_send![client, selectedRange];
        let current_id: Option<Retained<NSString>> = msg_send![client, bundleIdentifier];
        if again != range || current_id?.to_string() != scope || !allowed(&scope) {
            return None;
        }
        Some(tsugu_ime::Selection {
            scope,
            start: range.location,
            text,
        })
    }
}

impl State {
    fn accept(
        &self,
        client: &AnyObject,
        partial: bool,
        context: impl FnOnce(&Context) -> Option<Context>,
        predict: impl FnOnce(),
    ) -> bool {
        let revision = self.revision.get();
        let displayed = self.displayed.get();
        // A different controller can supersede the shared candidate panel
        // without changing the document or this controller's revision.
        // Inline ghosts have their own window and never claim a panel.
        let inline = self.ghost.take();
        let ticket = self.presentation.acceptance();
        let suggestion = self.suggestion.take();
        self.clear_panel();
        if let (Some((ctx, text)), Some(start)) = (suggestion, displayed) {
            if start.elapsed() >= std::time::Duration::from_secs(5)
                || revision != self.revision.get()
            {
                return false;
            }
            // A Tab may arrive between timer ticks after a window move.
            // Validate and drop the detached ghost before querying text.
            let ticket = match inline {
                Some((generation, ghost)) => generation.validate(move || ghost.valid(client)),
                None => ticket,
            };
            let Some(ticket) = ticket else { return false };
            if !ticket.still_latest() || revision != self.revision.get() {
                return false;
            }
            let current = context(&ctx);
            if ticket.still_latest()
                && ctx.preview_valid(current.as_ref(), start.elapsed())
                && revision == self.revision.get()
                && unsafe { IsSecureEventInputEnabled() } == 0
            {
                let insertion = tsugu_ime::accepted_text(&text, partial);
                if partial && !ctx.allows_insertion(insertion) {
                    return false;
                }
                insert(client, insertion);
                // A client may synchronously switch windows or deactivate
                // during insertion. Consume the key exactly once, but never
                // read the old client again after that transfer.
                if ticket.still_latest() && revision == self.revision.get() {
                    predict();
                }
                return true;
            }
        }
        false
    }

    fn present(&self, values: Vec<String>) {
        if values.is_empty() {
            self.clear_panel();
            return;
        }
        self.candidates.replace(values);
        let ticket = self.presentation.claim();
        if let Some(panel) = &self.panel {
            unsafe {
                let revision = self.revision.get();
                panel.updateCandidates();
                if revision == self.revision.get()
                    && self.presentation.current() == Some(ticket)
                    && IsSecureEventInputEnabled() == 0
                {
                    panel.show(2);
                }
            }
        }
    }
    fn begin_reconversion(&self, client: &AnyObject, allowed: impl Fn(&str) -> bool) -> bool {
        let revision = self.revision.get();
        let Some(Some(selection)) =
            panel::Generation::capture().read(|| selection(client, allowed, None))
        else {
            return false;
        };
        if self.revision.get() != revision {
            return false;
        }
        let dictionary = self.session.borrow().dictionary().clone();
        let Some((pending, out)) = tsugu_ime::Reconversion::begin(selection, dictionary) else {
            return false;
        };
        self.reconversion.replace(Some(pending));
        self.selected.set(out.selected);
        self.present(out.candidates);
        true
    }
    fn reselect(&self, client: &AnyObject, key: Key, allowed: impl Fn(&str) -> bool) -> bool {
        let revision = self.revision.get();
        let Some(mut pending) = self.reconversion.take() else {
            return false;
        };
        let Some((ticket, selection)) = self
            .presentation
            .read_current(|| selection(client, allowed, Some(&pending)))
        else {
            return false;
        };
        if revision != self.revision.get() {
            return false;
        }
        let Some(selected) = selection else {
            self.clear_panel();
            return false;
        };
        let Some(out) = pending.handle(&selected, key) else {
            self.clear_panel();
            return false;
        };
        if out.commit.is_empty() {
            self.reconversion.replace(Some(pending));
            self.selected.set(out.selected);
            self.present(out.candidates);
        } else {
            let range = NSRange::new(selected.start, selected.text.encode_utf16().count());
            replace(client, &out.commit, range);
            // A synchronous callback may already have opened a new list.
            if self.presentation.current() == Some(ticket) {
                self.clear_panel();
            }
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use objc2::runtime::NSObject;

    #[derive(Default)]
    struct Delivery {
        marked: RefCell<String>,
        document: RefCell<String>,
        reported_length: Cell<isize>,
        marked_range: Cell<NSRange>,
        requested: Cell<Option<NSRange>>,
        inserted: RefCell<String>,
        finish_on_insert: RefCell<Option<std::rc::Rc<State>>>,
        caret: Cell<NSRange>,
        range: Cell<NSRange>,
    }

    define_class!(
        // SAFETY: A local Foundation-only receiver with IMKTextInput signatures.
        #[unsafe(super(NSObject))]
        #[name = "TsuguTestTextClient"]
        #[ivars = Delivery]
        struct Client;
        impl Client {
            #[unsafe(method(length))]
            fn length(&self)->isize { self.ivars().reported_length.get() }

            #[unsafe(method(markedRange))]
            fn marked_range(&self) -> NSRange { self.ivars().marked_range.get() }

            #[unsafe(method_id(attributedSubstringFromRange:))]
            fn substring(&self, range: NSRange) -> Retained<NSAttributedString> {
                self.ivars().requested.set(Some(range));
                let text = NSString::from_str(&self.ivars().document.borrow());
                NSAttributedString::from_nsstring(&text)
            }

            #[unsafe(method(setMarkedText:selectionRange:replacementRange:))]
            fn mark_text(&self, text: &NSString, caret: NSRange, range: NSRange) {
                self.ivars().marked.replace(text.to_string());
                self.ivars().caret.set(caret);
                self.ivars().range.set(range);
            }
            #[unsafe(method(insertText:replacementRange:))]
            fn insert_text(&self, text: &NSString, range: NSRange) {
                self.ivars().inserted.borrow_mut().push_str(&text.to_string());
                self.ivars().range.set(range);
                let finish = self.ivars().finish_on_insert.take();
                if let Some(state) = finish {
                    state.finish(Some(self));
                }
            }
        }
    );

    #[test]
    fn objc_delivery_preserves_utf16_and_explicit_replacement() {
        let obj = Client::alloc().set_ivars(Delivery::default());
        let client: Retained<Client> = unsafe { msg_send![super(obj), init] };
        assert_eq!(
            INSERT,
            NSRange::new(isize::MAX as usize, isize::MAX as usize)
        );
        mark(&client, "か😀き", 3);
        assert_eq!(*client.ivars().marked.borrow(), "か😀き");
        assert_eq!(client.ivars().caret.get(), NSRange::new(3, 0));
        assert_eq!(client.ivars().range.get(), INSERT);
        mark(&client, "", 0);
        assert!(client.ivars().marked.borrow().is_empty());
        insert(&client, "日本語");
        assert_eq!(client.ivars().range.get(), INSERT);
        replace(&client, "今日", NSRange::new(4, 1));
        assert_eq!(client.ivars().range.get(), NSRange::new(4, 1));
        assert_eq!(*client.ivars().inserted.borrow(), "日本語今日");
    }

    fn receiver() -> Retained<Client> {
        let obj = Client::alloc().set_ivars(Delivery::default());
        unsafe { msg_send![super(obj), init] }
    }

    #[test]
    fn synchronous_finish_during_skk_commit_does_not_mark_the_flushed_reading_again() {
        let state = std::rc::Rc::new(State::default());
        let client = receiver();
        let mut dictionary = Dictionary::empty();
        dictionary.import_skk("くも /雲/");
        let mut session = Session::new(Engine::Skk, dictionary);
        for key in "Kumo".chars() {
            session.handle(Key::Char(key));
        }
        assert_eq!(session.handle(Key::Space).preedit, "▼雲");
        let out = session.handle(Key::Char('A'));
        assert_eq!(out.commit, "雲");
        assert_eq!(out.preedit, "▽あ");
        state.session.replace(session);
        state.marked.set(true);
        client.ivars().finish_on_insert.replace(Some(state.clone()));
        deliver_current(&client, &state.marked, &out, &state.revision);
        assert_eq!(state.revision.get(), 1);
        assert!(!state.marked.get());
        assert!(client.ivars().marked.borrow().is_empty());
        assert!(state.session.borrow_mut().flush().is_empty());
        // As in normal delivery, secure input suppresses the nested flush.
        if unsafe { IsSecureEventInputEnabled() } == 0 {
            assert_eq!(*client.ivars().inserted.borrow(), "雲あ");
        }
    }

    #[test]
    fn disconnected_or_secure_commit_cannot_replay_into_the_next_client() {
        let state = State::default();
        let client = receiver();
        for c in "nihon".chars() {
            state.session.borrow_mut().handle(Key::Char(c));
        }
        let out = state.session.borrow_mut().handle(Key::Space);
        state.marked.set(true);
        state.candidates.replace(out.candidates);
        let context = Context {
            scope: "org.test.first".into(),
            prefix: "sample".into(),
            suffix: String::new(),
            caret: 6,
        };
        state
            .suggestion
            .replace(Some((context.clone(), "reply".into())));
        state.displayed.set(Some(std::time::Instant::now()));
        state.pending.replace(Some(NativePending {
            generation: panel::Generation::capture(),
            submitted: std::time::Instant::now(),
            job: Worker::new(|_| "late".into()).submit(context).unwrap(),
            anchor: None,
        }));
        state.finish(None);
        assert_eq!(state.revision.get(), 1);
        assert!(state.pending.borrow().is_none());
        assert!(state.suggestion.borrow().is_none());
        assert!(state.displayed.get().is_none());
        assert!(state.candidates.borrow().is_empty());
        assert!(!state.marked.get());
        assert!(state.session.borrow().reading().is_empty());
        state.finish(Some(&client));
        assert!(client.ivars().inserted.borrow().is_empty());
        assert_eq!(
            state.session.borrow_mut().handle(Key::Char('a')).preedit,
            "あ"
        );
    }

    #[test]
    fn ranking_reads_only_committed_utf16_before_mark() {
        let client = receiver();
        client.ivars().document.replace("駅😀".to_owned());
        client.ivars().reported_length.set(8);
        assert_eq!(
            committed_left(&client, NSRange::new(3, 3)).as_deref(),
            Some("駅😀")
        );
        assert_eq!(client.ivars().requested.take(), Some(NSRange::new(0, 3)));
        assert_eq!(
            committed_left(&client, NSRange::new(0, 1)).as_deref(),
            Some("")
        );
        assert_eq!(client.ivars().requested.take(), None);
        for range in [
            NSRange::new(1, 1),
            NSRange::new(3, 0),
            NSRange::new(3, 6),
            INSERT,
        ] {
            assert_eq!(committed_left(&client, range), None);
        }
        client.ivars().reported_length.set(100);
        client.ivars().document.replace("文".repeat(40));
        let original = NSRange::new(70, 2);
        client.ivars().marked_range.set(original);
        let first = ranking_window(&client, None).unwrap();
        assert_eq!(first, ("文".repeat(40), original));
        assert_eq!(client.ivars().requested.take(), Some(NSRange::new(30, 40)));
        assert_eq!(ranking_window(&client, Some(original)), Some(first));
        assert_eq!(client.ivars().requested.take(), Some(NSRange::new(30, 40)));
        for changed in [NSRange::new(71, 2), NSRange::new(70, 3)] {
            client.ivars().marked_range.set(changed);
            assert_eq!(ranking_window(&client, Some(original)), None);
            assert_eq!(client.ivars().requested.take(), None);
        }
    }

    #[test]
    fn bounded_client_text_refuses_split_surrogates_and_wrong_lengths() {
        let original = NSString::from_str("a😀b");
        assert_eq!(client_text(&original, 4).as_deref(), Some("a😀b"));
        assert!(client_text(&original, 3).is_none());
        for offset in [1, 2] {
            let half = original.substringWithRange(NSRange::new(offset, 1));
            assert!(client_text(&half, 1).is_none());
        }
        for n in [192, 193] {
            let text = NSString::from_str(&"あ".repeat(n));
            assert_eq!(client_text(&text, n).is_some(), n == 192);
        }
    }

    #[test]
    fn client_document_rejects_invalid_offsets_and_truncated_replies() {
        let client = receiver();
        client.ivars().document.replace("a😀語".to_owned());
        client.ivars().reported_length.set(4);
        assert_eq!(read_window(&client, 3), Some(("a😀".into(), "語".into())));
        assert!(read_window(&client, 2).is_none());
        for size in [-1, 0, 2, 5, isize::MAX] {
            client.ivars().reported_length.set(size);
            assert!(read_window(&client, 3).is_none());
        }
        assert!(read_window(&client, usize::MAX).is_none());
    }

    #[test]
    fn imk_subclass_has_required_entry_points() {
        let cls = Controller::class();
        assert!(std::ptr::eq(
            cls.superclass().unwrap(),
            IMKInputController::class()
        ));
        for selector in [
            sel!(initWithServer:delegate:client:),
            #[cfg(not(feature = "hosted-key-data"))]
            sel!(handleEvent:client:),
            #[cfg(feature = "hosted-key-data")]
            sel!(inputText:key:modifiers:client:),
            sel!(commitComposition:),
            sel!(deactivateServer:),
            sel!(candidates:),
            sel!(candidateSelected:),
            sel!(tsuguPoll:),
            sel!(tsuguWatch:),
        ] {
            assert!(cls.instance_method(selector).is_some());
        }
    }

    fn event(code: u16, flags: usize, text: &str) -> Retained<NSEvent> {
        let s = NSString::from_str(text);
        // Windowless event. Never post synthetic input to the system.
        let event = NSEvent::keyEventWithType_location_modifierFlags_timestamp_windowNumber_context_characters_charactersIgnoringModifiers_isARepeat_keyCode(
            NSEventType::KeyDown,
            objc2_foundation::NSPoint::default(),
            objc2_app_kit::NSEventModifierFlags::from_bits_retain(flags),
            0.0, 0, None, &s, &s, false, code,
        );
        event.expect("AppKit rejected a synthetic key-down event")
    }

    #[test]
    fn appkit_key_events_reach_the_client_and_recover_after_cancel() {
        let client = receiver();
        let mut session = Session::default();
        let marked = Cell::new(false);
        let mut key = |code, flags, text: &str| {
            let e = event(code, flags, text);
            let Some(k) = decode_key(&e, e.keyCode(), e.modifierFlags().bits()) else {
                return false;
            };
            let out = session.handle(k);
            if out.handled {
                deliver(&client, &marked, &out);
            }
            out.handled
        };
        assert!(!key(0, tsugu_ime::COMMAND, "a"));
        assert!(!key(0, 0, "ab"));
        assert!(key(0, 0, "😀"));
        assert_eq!(client.ivars().caret.get(), NSRange::new(2, 0));
        assert!(key(53, 0, "\u{1b}"));
        assert!(!marked.get());
        assert!(client.ivars().marked.borrow().is_empty());
        for (code, s) in [
            (45, "n"),
            (34, "i"),
            (4, "h"),
            (31, "o"),
            (45, "n"),
            (5, "g"),
            (31, "o"),
            (49, " "),
        ] {
            assert!(key(code, 0, s));
        }
        assert_eq!(*client.ivars().marked.borrow(), "日本語");
        for (code, text) in [(36, "\r"), (49, " "), (125, "\u{f701}"), (109, "\u{f70d}")] {
            assert!(!key(code, SHIFT, text));
            assert_eq!(*client.ivars().marked.borrow(), "日本語");
        }
        assert!(key(36, 0, "\r"));
        assert!(!key(36, 0, "\r"));
        assert!(!marked.get());
        assert_eq!(*client.ivars().inserted.borrow(), "日本語");
    }

    #[test]
    fn disconnected_completion_does_not_poison_the_next_request() {
        use std::{io::Write, os::unix::net::UnixStream, time::Duration};
        let worker = Worker::new(|ctx| {
            let (read, mut write) = UnixStream::pair().unwrap();
            if ctx.prefix == "first" {
                write.write_all(b"partial").unwrap();
            } else {
                write.write_all(b"recovered\n").unwrap();
            }
            drop(write);
            tsugu_completion::frame(&read)
                .ok()
                .and_then(|b| String::from_utf8(b).ok())
                .unwrap_or_default()
        });
        for prefix in ["first", "second"] {
            let request = worker
                .submit_for(
                    Context {
                        scope: "org.tsugu.test".into(),
                        caret: prefix.len(),
                        prefix: prefix.into(),
                        suffix: String::new(),
                    },
                    Duration::from_secs(2),
                )
                .unwrap();
            loop {
                match request.poll() {
                    Poll::Wait => std::thread::sleep(Duration::from_millis(1)),
                    Poll::Cancelled => {
                        assert_eq!(prefix, "first");
                        break;
                    }
                    Poll::Ready(_, reply) => {
                        assert_eq!(prefix, "second");
                        assert_eq!(reply, "recovered");
                        break;
                    }
                }
            }
        }
    }
}
