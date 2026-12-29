//! The only Objective-C boundary. IMK creates one controller per client.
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

const INSERT: NSRange = NSRange::new(isize::MAX as usize, 0);

struct Settings {
    dictionary: Dictionary,
    allow: Vec<String>,
    worker: Worker,
    ranker: Worker,
    rank_allow: Vec<String>,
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
            let list = |name: &str| {
                fs::read_to_string(base.join(name))
                    .unwrap_or_default()
                    .lines()
                    .map(str::trim)
                    .filter(|s| !s.is_empty() && !s.starts_with('#'))
                    .map(str::to_owned)
                    .collect()
            };
            rank_allow = list("conversion.allow");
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
            tsugu_completion::call(&tsugu_completion::Request {
                op: "convert".into(),
                scope: ctx.scope.clone(),
                language: "kana".into(),
                value: ctx.prefix.clone(),
                ..Default::default()
            })
            .unwrap_or_default()
        });
        let worker = Worker::new(|ctx| {
            tsugu_completion::request(&ctx.scope, "text", &ctx.prefix, "").unwrap_or_default()
        });
        Settings {
            dictionary,
            allow,
            worker,
            ranker,
            rank_allow,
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
            let panel = unsafe {
                IMKCandidates::initWithServer_panelType(
                    IMKCandidates::alloc(
                        MainThreadMarker::new().expect("IMK must initialize on the main thread"),
                    ),
                    Some(server),
                    1,
                )
            };
            let this = this.set_ivars(State {
                session: RefCell::new(Session::new(
                    Engine::Standard,
                    settings().dictionary.clone(),
                )),
                panel,
                selected: Cell::new(0),
                candidates: RefCell::default(),
                marked: Cell::new(false),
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
        fn handle(&self, event: &NSEvent, client: &AnyObject) -> bool {
            self.dispatch(event, client)
        }

        #[unsafe(method(commitComposition:))]
        fn commit(&self, client: &AnyObject) {
            self.finish(client)
        }

        #[unsafe(method(deactivateServer:))]
        fn deactivate(&self, client: &AnyObject) {
            self.finish(client);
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
        fn selected(&self, value: &NSAttributedString) {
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
                if self.context(&client).as_ref() != Some(&context) {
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
    let value = NSString::from_str(text);
    // SAFETY: IMK provides a client conforming to IMKTextInput.
    unsafe {
        let _: () = msg_send![client,insertText:&*value,replacementRange:INSERT];
    }
}

impl Controller {
    fn client_object(&self) -> Option<Retained<AnyObject>> {
        unsafe { msg_send![self, client] }
    }
    fn clear_panel(&self) {
        let state = self.ivars();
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
        let marked = self.ivars().marked.replace(!out.preedit.is_empty());
        if !out.commit.is_empty() {
            insert(client, &out.commit);
        }
        if !out.preedit.is_empty() || (marked && out.commit.is_empty()) {
            let text = NSString::from_str(&out.preedit);
            let caret = NSRange::new(out.cursor_utf16, 0);
            unsafe {
                let _: () = msg_send![client,setMarkedText:&*text,selectionRange:caret,replacementRange:INSERT];
            }
        }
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
        // Only read a bounded prefix for explicitly enabled bundle IDs.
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
            let len = caret.min(128);
            let range = NSRange::new(caret - len, len);
            let text: Option<Retained<NSAttributedString>> =
                msg_send![client,attributedSubstringFromRange:range];
            let prefix = text?.string().to_string();
            if prefix.encode_utf16().count() != len {
                return None;
            }
            Some(Context {
                scope,
                caret,
                prefix,
            })
        }
    }
    fn predict(&self, client: &AnyObject) {
        if self.ivars().panel.is_none() {
            return;
        }
        if let Some(job) = self
            .context(client)
            .and_then(|c| settings().worker.submit(c))
        {
            self.ivars().pending.replace(Some(job));
            self.schedule();
        }
    }
    fn schedule(&self) {
        if !self.ivars().scheduled.replace(true) {
            let nil: Option<&AnyObject> = None;
            unsafe {
                let _: () = msg_send![self,performSelector:sel!(tsuguPoll:),withObject:nil,afterDelay:0.016_f64];
            }
        }
    }
    fn accept(&self, client: &AnyObject, partial: bool) -> bool {
        let suggestion = self.ivars().suggestion.take();
        self.clear_panel();
        if let Some((ctx, text)) = suggestion {
            if self.context(client) == Some(ctx) {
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
        }
        // Most keys carry one UTF-16 code unit. Keep the common path on the stack.
        let mut bytes = [0u8; 4];
        let Some(key) = translate(code, flags, "").or_else(|| {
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
        }) else {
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
        })
    }
    fn rerank(&self, client: &AnyObject, context: Context, response: &str) {
        if self.rank_context(client) != Some(context) {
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
        let ghost = if permitted(&settings().ghost_allow, &ctx.scope) {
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
