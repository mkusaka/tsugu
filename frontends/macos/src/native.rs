//! The InputMethodKit Objective-C boundary. IMK creates one controller per client.
//! Never hold a RefCell borrow across a call to a client or the candidate panel.
use crate::ghost::Ghost;
use objc2::{
    define_class, msg_send,
    rc::{Allocated, Retained},
    runtime::AnyObject,
    sel, AnyThread, ClassType, DefinedClass, MainThreadMarker, MainThreadOnly,
};
use objc2_app_kit::{NSApplication, NSEvent, NSEventType, NSWorkspace};
use objc2_foundation::{NSArray, NSAttributedString, NSBundle, NSRange, NSString, NSURL};
use objc2_input_method_kit::{IMKCandidates, IMKInputController, IMKServer};
use std::{
    cell::{Cell, RefCell},
    fs,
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
    dictionary: Dictionary,
    allow: Vec<String>,
    worker: Worker,
    ranker: Worker,
    timeout: std::time::Duration,
    rank_allow: Vec<String>,
    reconvert_allow: Vec<String>,
    ghost_allow: Vec<String>,
    learn_allow: Vec<String>,
    learn: std::sync::mpsc::SyncSender<tsugu_completion::Request>,
}

fn settings() -> &'static Settings {
    static SETTINGS: OnceLock<Settings> = OnceLock::new();
    SETTINGS.get_or_init(|| {
        let mut dictionary = Dictionary::default();
        let mut mapped = false;
        let mut allow = Vec::new();
        let mut rank_allow = Vec::new();
        let mut reconvert_allow = Vec::new();
        let mut learn_allow = Vec::new();
        let mut ghost_allow = Vec::new();
        if let Ok(base) = tsugu_completion::state_dir() {
            if let Ok(dict) = Dictionary::open(base.join("dictionary.bin")) {
                dictionary = dict;
                mapped = true;
            }
            if let Ok(data) = fs::read_to_string(base.join("dictionary.skk")) {
                dictionary.import_skk(&data);
            }
            if let Ok(data) = fs::read_to_string(base.join("dictionary.tsv")) {
                dictionary.import_mozc(&data);
            }
            if let Ok(data) = fs::read_to_string(base.join("registered.tsv")) {
                dictionary.import_mozc(&data);
            }
            let list = |name: &str| tsugu_ime::read_allowlist(&base, name);
            rank_allow = list("conversion.allow");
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
        if !mapped {
            dictionary.compact();
        }
        let ranker = Worker::new(|ctx| {
            tsugu_completion::call_with_timeout(
                &tsugu_completion::Request {
                    op: "convert".into(),
                    scope: ctx.scope.clone(),
                    language: "kana".into(),
                    value: ctx.prefix.clone(),
                    ..Default::default()
                },
                std::time::Duration::from_millis(50),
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
        let worker = Worker::new(move |ctx| {
            tsugu_completion::call_with_timeout(
                &tsugu_completion::Request {
                    op: "complete".into(),
                    scope: ctx.scope.clone(),
                    language: "text".into(),
                    prefix: ctx.prefix.clone(),
                    suffix: ctx.suffix.clone(),
                    ..Default::default()
                },
                timeout,
            )
            .unwrap_or_default()
        });
        Settings {
            timeout,
            dictionary,
            allow,
            worker,
            ranker,
            rank_allow,
            reconvert_allow,
            ghost_allow,
            learn_allow,
            learn,
        }
    })
}

struct State {
    session: RefCell<Session>,
    panel: Option<Retained<IMKCandidates>>,
    candidates: RefCell<Vec<String>>,
    marked: Cell<bool>,
    reconversion: RefCell<Option<tsugu_ime::Reconversion>>,
    revision: Cell<u64>,
    selected: Cell<usize>,
    pending: RefCell<Option<Pending>>,
    scheduled: Cell<bool>,
    ghost: RefCell<Option<Ghost>>,
    watching: Cell<bool>,
    displayed: Cell<Option<std::time::Instant>>,
    suggestion: RefCell<Option<(Context, String)>>,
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
            let panel = MainThreadMarker::new().and_then(|mtm| unsafe {
                IMKCandidates::initWithServer_panelType(IMKCandidates::alloc(mtm), Some(server), 1)
            });
            let this = this.set_ivars(State {
                session: RefCell::new(Session::new(
                    Engine::Standard,
                    settings().dictionary.clone(),
                )),
                panel,
                selected: Cell::new(0),
                candidates: RefCell::default(),
                marked: Cell::new(false),
                reconversion: RefCell::default(),
                revision: Cell::new(0),
                pending: RefCell::default(),
                scheduled: Cell::new(false),
                ghost: RefCell::default(),
                watching: Cell::new(false),
                displayed: Cell::new(None),
                suggestion: RefCell::default(),
            });
            unsafe { msg_send![super(this),initWithServer:server,delegate:delegate,client:client] }
        }

        #[unsafe(method(handleEvent:client:))]
        fn handle(&self, event: Option<&NSEvent>, client: Option<&AnyObject>) -> bool {
            event.zip(client).is_some_and(|(e, c)| self.dispatch(e, c))
        }

        #[unsafe(method(commitComposition:))]
        fn commit(&self, client: Option<&AnyObject>) {
            if let Some(client) = client {
                self.finish(client)
            } else if let Some(client) = self.client_object() {
                self.finish(&client)
            }
        }

        #[unsafe(method(deactivateServer:))]
        fn deactivate(&self, client: Option<&AnyObject>) {
            if let Some(c) = client {
                self.finish(c);
            } else if let Some(c) = self.client_object() {
                self.finish(&c);
            } else {
                self.clear_panel();
                self.ivars().pending.take();
            }
            unsafe {
                let _: () = msg_send![super(self),deactivateServer:client];
            }
        }

        #[unsafe(method_id(candidates:))]
        fn candidates(&self, _client: Option<&AnyObject>) -> Retained<NSArray<NSString>> {
            let mut values: Vec<_> = self
                .ivars()
                .candidates
                .borrow()
                .iter()
                .map(|s| NSString::from_str(s))
                .collect();
            if self.ivars().selected.get() < values.len() {
                values.rotate_left(self.ivars().selected.get());
            }
            NSArray::from_retained_slice(&values)
        }

        #[unsafe(method(candidateSelectionChanged:))]
        fn highlight(&self, _value: Option<&NSAttributedString>) {}

        #[unsafe(method(candidateSelected:))]
        fn selected(&self, value: Option<&NSAttributedString>) {
            let Some(value) = value else {
                return;
            };
            if unsafe { IsSecureEventInputEnabled() } != 0 {
                self.clear_panel();
                return;
            }
            let Some(client) = self.client_object() else {
                return;
            };
            let selected = value.string().to_string();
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
                    self.reselect(&client, Key::Select(i));
                    return;
                }
                self.learn(&client, i);
                let mut session = self.ivars().session.borrow_mut();
                let out = session.handle(Key::Select(i));

                drop(session);
                self.apply(&client, out);
            }
        }

        #[unsafe(method(tsuguPoll:))]
        fn poll(&self, _arg: Option<&AnyObject>) {
            let state = self.ivars();
            state.scheduled.set(false);
            let rev = state.revision.get();
            let result = state.pending.borrow().as_ref().map(Pending::poll);
            if matches!(result, Some(Poll::Wait)) {
                self.schedule();
                return;
            }
            state.pending.take();
            if let Some(Poll::Ready(context, s)) = result {
                let Some(client) = self.client_object() else {
                    return;
                };
                if context.caret == 0 {
                    self.rerank(&client, context, &s);
                    return;
                }
                if self.context(&client).as_ref() != Some(&context) || rev != state.revision.get() {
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

fn insert(client: &AnyObject, text: &str) {
    replace(client, text, INSERT)
}

fn mark(client: &AnyObject, preedit: &str, cursor_utf16: usize) {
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

fn decode_key(event: &NSEvent, code: u16, flags: usize) -> Option<Key> {
    // Most keys carry one UTF-16 code unit. Keep the common path on the stack.
    let mut bytes = [0u8; 4];
    translate(code, flags, "").or_else(|| {
        let text = event.characters()?;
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

fn deliver(client: &AnyObject, was_marked: &Cell<bool>, out: &Output) {
    let marked = was_marked.replace(!out.preedit.is_empty());
    if !out.commit.is_empty() {
        insert(client, &out.commit);
    }
    if !out.preedit.is_empty() || (marked && out.commit.is_empty()) {
        mark(client, &out.preedit, out.cursor_utf16);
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
        let mut prefix = text?.string().to_string();
        let boundary = tsugu_input::utf16_to_byte(&prefix, len)?;
        let suffix = prefix.split_off(boundary);
        if suffix.encode_utf16().count() != right {
            return None;
        }

        Some((prefix, suffix))
    }
}

impl Controller {
    fn client_object(&self) -> Option<Retained<AnyObject>> {
        unsafe { msg_send![self, client] }
    }
    fn clear_panel(&self) {
        let state = self.ivars();
        state.reconversion.take();
        state.displayed.set(None);
        state.suggestion.take();
        state.ghost.take();
        if !state.candidates.take().is_empty() {
            if let Some(panel) = &state.panel {
                unsafe {
                    panel.hide();
                }
            }
        }
    }
    fn present(&self, values: Vec<String>) {
        if values.is_empty() {
            self.clear_panel();
            return;
        }
        self.ivars().candidates.replace(values);
        if let Some(panel) = &self.ivars().panel {
            unsafe {
                panel.updateCandidates();
                panel.show(2);
            }
        }
    }
    fn apply(&self, client: &AnyObject, out: Output) {
        deliver(client, &self.ivars().marked, &out);
        self.ivars().selected.set(out.selected);
        self.present(out.candidates);
        if !out.commit.is_empty() && out.preedit.is_empty() {
            self.predict(client);
        }
    }
    fn context(&self, client: &AnyObject) -> Option<Context> {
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
            let (prefix, suffix) = read_window(client, caret)?;
            let current: NSRange = msg_send![client, selectedRange];
            if current != selection || !permitted(&settings().allow, &scope) {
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
        if let Some(job) = self
            .context(client)
            .and_then(|c| settings().worker.submit_for(c, settings().timeout))
        {
            self.ivars().pending.replace(Some(job));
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
        let suggestion = self.ivars().suggestion.take();
        self.clear_panel();
        let revision = self.ivars().revision.get();
        if let Some((ctx, text)) = suggestion {
            if self.context(client) == Some(ctx) && revision == self.ivars().revision.get() {
                let end = if partial {
                    text.chars().next().map_or(0, char::len_utf8)
                } else {
                    text.len()
                };
                insert(client, &text[..end]);
                self.predict(client);
                return true;
            }
        }
        false
    }
}

pub fn run() {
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
    settings();
    let name = NSString::from_str("org.tsugu.inputmethod.Tsugu_Connection");
    let id = NSString::from_str("org.tsugu.inputmethod.Tsugu");
    let server = unsafe {
        IMKServer::initWithName_bundleIdentifier(IMKServer::alloc(), Some(&name), Some(&id))
    }
    .expect("InputMethodKit registration failed");
    if std::env::args().nth(1).as_deref() == Some("--self-test") {
        let panel = unsafe {
            IMKCandidates::initWithServer_panelType(IMKCandidates::alloc(mtm), Some(&server), 1)
        }
        .expect("Cannot create candidate panel");
        unsafe {
            panel.hide();
        }
        return;
    }
    app.run();
}
impl Controller {
    fn dispatch(&self, event: &NSEvent, client: &AnyObject) -> bool {
        if event.r#type() != NSEventType::KeyDown {
            return false;
        }
        let state = self.ivars();
        state.revision.set(state.revision.get().wrapping_add(1));
        state.pending.take();
        if unsafe { IsSecureEventInputEnabled() } != 0 {
            self.clear_panel();
            state.session.borrow_mut().flush();
            state.marked.set(false);
            return false;
        }
        let flags = event.modifierFlags().bits();
        let code = event.keyCode();
        if code == 48 && (flags & 0xffff0000) & !SHIFT == 0 && state.suggestion.borrow().is_some() {
            return self.accept(client, flags & SHIFT != 0);
        }
        if state.suggestion.borrow().is_some() {
            self.clear_panel();
            if code == 53 && flags & 0xffff0000 == 0 {
                return true;
            }
        }
        if state.reconversion.borrow().is_some() {
            let key = translate(code, flags, "");
            if let Some(key) =
                key.filter(|k| matches!(k, Key::Enter | Key::Up | Key::Down | Key::Space))
            {
                return self.reselect(client, key);
            }
            self.clear_panel();
            if key == Some(Key::Escape) {
                return true;
            }
        }
        if code == 15 && flags & 0xffff0000 == (tsugu_ime::CONTROL | SHIFT) && !state.marked.get() {
            return self.begin_reconversion(client);
        }
        let Some(key) = decode_key(event, code, flags) else {
            return false;
        };
        let rank = key == Key::Space
            && state.candidates.borrow().is_empty()
            && !settings().rank_allow.is_empty();
        if matches!(key, Key::Enter | Key::CommitSegment) && !state.candidates.borrow().is_empty() {
            self.learn(client, state.selected.get());
        }
        let out = state.session.borrow_mut().handle(key);
        if let Some((reading, value)) = state.session.borrow_mut().take_registration() {
            if tsugu_completion::state_dir()
                .and_then(|base| tsugu_ime::persist_registration(&base, &reading, &value))
                .is_err()
            {
                eprintln!("Could not persist dictionary registration.");
            }
        }
        if !out.handled {
            return false;
        }
        let rank = rank && !out.candidates.is_empty();
        self.apply(client, out);
        if rank {
            if let Some(ctx) = self.rank_context(client) {
                if let Some(job) = settings()
                    .ranker
                    .submit_for(ctx, std::time::Duration::from_millis(50))
                {
                    state.pending.replace(Some(job));
                    self.schedule();
                }
            }
        }
        true
    }

    // A zero caret denotes a reading-only request. Text completions require a nonzero caret.
    fn rank_context(&self, client: &AnyObject) -> Option<Context> {
        if unsafe { IsSecureEventInputEnabled() } != 0 {
            return None;
        }
        let id: Option<Retained<NSString>> = unsafe { msg_send![client, bundleIdentifier] };
        let scope = id?.to_string();
        if !permitted(&settings().rank_allow, &scope) {
            return None;
        }
        let prefix = self.ivars().session.borrow().reading();
        if prefix.is_empty() {
            return None;
        }
        Some(Context {
            scope,
            caret: 0,
            prefix,
            suffix: String::new(),
        })
    }
    fn rerank(&self, client: &AnyObject, context: Context, response: &str) {
        let revision = self.ivars().revision.get();
        if self.rank_context(client) != Some(context) || revision != self.ivars().revision.get() {
            return;
        }
        let Ok(preferred) = serde_json::from_str::<Vec<String>>(response) else {
            return;
        };
        let out = self
            .ivars()
            .session
            .borrow_mut()
            .reorder_candidates(&preferred);
        if let Some(out) = out {
            self.apply(client, out);
        }
    }
    fn finish(&self, client: &AnyObject) {
        self.ivars()
            .revision
            .set(self.ivars().revision.get().wrapping_add(1));
        self.ivars().pending.take();
        self.clear_panel();
        let value = self.ivars().session.borrow_mut().flush();
        if (self.ivars().marked.replace(false) || !value.is_empty())
            && unsafe { IsSecureEventInputEnabled() } == 0
        {
            insert(client, &value);
        }
    }
}

fn permitted(allow: &[String], scope: &str) -> bool {
    if allow.is_empty() {
        return false;
    }
    let foreground = NSWorkspace::sharedWorkspace()
        .frontmostApplication()
        .and_then(|app| app.bundleIdentifier())
        .map(|s| s.to_string());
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
        let id: Option<Retained<NSString>> = unsafe { msg_send![client, bundleIdentifier] };
        let Some(scope) = id.map(|id| id.to_string()) else {
            return;
        };
        if !permitted(&settings().learn_allow, &scope) {
            return;
        }
        let Some(value) = self.ivars().candidates.borrow().get(index).cloned() else {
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
        let ghost = if ctx.suffix.lines().next().is_none_or(str::is_empty)
            && permitted(&settings().ghost_allow, &ctx.scope)
        {
            Ghost::show(client, &text)
        } else {
            None
        };
        self.ivars().displayed.set(Some(std::time::Instant::now()));
        self.ivars().suggestion.replace(Some((ctx, text.clone())));
        if ghost.is_some() {
            self.ivars().ghost.replace(ghost);
        } else {
            self.present(vec![text]);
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
        if self
            .ivars()
            .displayed
            .get()
            .is_none_or(|time| time.elapsed() >= std::time::Duration::from_secs(5))
        {
            self.clear_panel();
            return;
        }
        let Some(client) = self.client_object() else {
            self.clear_panel();
            return;
        };
        let scope = self
            .ivars()
            .suggestion
            .borrow()
            .as_ref()
            .map(|(ctx, _)| ctx.scope.clone());
        if !scope
            .as_deref()
            .is_some_and(|scope| permitted(&settings().allow, scope))
        {
            self.clear_panel();
            return;
        }
        let ghost = self.ivars().ghost.take();
        if ghost.as_ref().is_some_and(|g| !g.valid(&client)) {
            self.clear_panel();
            return;
        }
        self.ivars().ghost.replace(ghost);
        self.schedule_watch();
    }
}

impl Controller {
    fn selection(&self, client: &AnyObject) -> Option<tsugu_ime::Selection> {
        if settings().reconvert_allow.is_empty() {
            return None;
        }
        // SAFETY: only IMKTextInput clients are queried, and only after opt-in.
        unsafe {
            let id: Option<Retained<NSString>> = msg_send![client, bundleIdentifier];
            let scope = id?.to_string();
            if !permitted(&settings().reconvert_allow, &scope) {
                return None;
            }
            let range: NSRange = msg_send![client, selectedRange];
            let doc: isize = msg_send![client, length];
            if !tsugu_ime::valid_selection(range.location, range.length, doc) {
                return None;
            }
            let value: Option<Retained<NSAttributedString>> =
                msg_send![client,attributedSubstringFromRange:range];
            let text = value?.string().to_string();
            let again: NSRange = msg_send![client, selectedRange];
            if again != range
                || text.encode_utf16().count() != range.length
                || !permitted(&settings().reconvert_allow, &scope)
            {
                return None;
            }
            Some(tsugu_ime::Selection {
                scope,
                start: range.location,
                text,
            })
        }
    }
    fn begin_reconversion(&self, client: &AnyObject) -> bool {
        let state = self.ivars();
        let revision = state.revision.get();
        if state.panel.is_none() {
            return false;
        }
        let Some(selection) = self.selection(client) else {
            return false;
        };
        if state.revision.get() != revision {
            return false;
        }
        let dictionary = state.session.borrow().dictionary().clone();
        let Some((pending, out)) = tsugu_ime::Reconversion::begin(selection, dictionary) else {
            return false;
        };
        state.reconversion.replace(Some(pending));
        state.selected.set(out.selected);
        self.present(out.candidates);
        true
    }
    fn reselect(&self, client: &AnyObject, key: Key) -> bool {
        let state = self.ivars();
        let revision = state.revision.get();
        let Some(mut pending) = state.reconversion.take() else {
            return false;
        };
        let Some(selected) = self.selection(client) else {
            self.clear_panel();
            return false;
        };
        if revision != state.revision.get() {
            return false;
        }
        let Some(out) = pending.handle(&selected, key) else {
            self.clear_panel();
            return false;
        };
        if out.commit.is_empty() {
            state.reconversion.replace(Some(pending));
            state.selected.set(out.selected);
            self.present(out.candidates);
        } else {
            let range = NSRange::new(selected.start, selected.text.encode_utf16().count());
            replace(client, &out.commit, range);
            self.clear_panel();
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
        inserted: RefCell<String>,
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

            #[unsafe(method_id(attributedSubstringFromRange:))]
            fn substring(&self, _range: NSRange) -> Retained<NSAttributedString> {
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
            sel!(handleEvent:client:),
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
