//! Replay virtual key codes through the native key map, input session and a
//! synthetic client. This test never sends keyboard events to the desktop.
use std::time::Duration;
use tsugu_ime::{translate, Context, Poll, Worker, COMMAND, CONTROL, OPTION, SHIFT};
use tsugu_input::{Dictionary, Engine, Mode, Session};

#[derive(Default)]
struct Client {
    session: Session,
    committed: String,
    marked: String,
    position: usize,
}

impl Client {
    fn send(&mut self, code: u16, flags: usize, s: &str) -> bool {
        let Some(key) = translate(code, flags, s) else {
            return false;
        };
        let out = self.session.handle(key);
        if !out.handled {
            return tsugu_ime::keep_marked_navigation(key, flags, !self.marked.is_empty(), &out);
        }
        self.committed.push_str(&out.commit);
        self.marked = out.preedit;
        self.position = out.cursor_utf16;
        assert!(tsugu_input::utf16_to_byte(&self.marked, self.position).is_some());
        true
    }
    fn text(&mut self, s: &str) {
        for c in s.chars() {
            assert!(self.send(0, if c.is_uppercase() { SHIFT } else { 0 }, &c.to_string()));
        }
    }
    fn press(&mut self, code: u16) {
        assert!(self.send(code, 0, ""));
    }
}

#[test]
fn compose_convert_and_commit_once() {
    let mut c = Client::default();
    c.text("nihongo");
    assert_eq!(c.marked, "にほんご");
    c.press(49);
    assert_eq!(c.marked, "日本語");
    c.press(36);
    assert_eq!(c.committed, "日本語");
    assert!(!c.send(36, 0, ""));
    assert!(c.session.flush().is_empty());
}

#[test]
fn editing_inside_emoji_and_cancel() {
    let mut c = Client::default();
    c.text("ka😀ku");
    c.press(123);
    assert_eq!(c.position, 3);
    c.press(51);
    c.text("ki");
    c.press(117);
    assert_eq!(c.marked, "かき");
    c.press(53);
    assert!(c.committed.is_empty() && c.marked.is_empty());
}

#[test]
fn shrink_segment_then_commit_tail() {
    let mut c = Client::default();
    c.text("nihongo");
    c.press(49);
    assert!(c.send(123, SHIFT, ""));
    assert!(c.send(36, CONTROL, ""));
    assert_eq!(c.committed, "日本");
    assert_eq!(c.marked, "ご");
    c.press(76);
    assert_eq!(c.committed, "日本ご");
}

#[test]
fn skk_okuri_and_standard_switch() {
    let mut c = Client::default();
    assert!(c.send(1, SHIFT | CONTROL, ""));
    c.text("KaKu");
    c.press(49);
    c.press(36);
    assert_eq!(c.committed, "描く");
    assert!(c.send(38, SHIFT | CONTROL, ""));
    c.text("kyou");
    c.press(49);
    c.press(125);
    c.press(36);
    assert_eq!(c.committed, "描く京");
}

#[test]
fn registration_round_trip_and_permissions() {
    use std::os::unix::fs::PermissionsExt;
    let dir = std::env::temp_dir().join(format!("tsugu-skk-test-{}", std::process::id()));
    let mut c = Client::default();
    assert!(c.send(1, SHIFT | CONTROL, ""));
    c.text("Tsugu");
    c.press(49);
    c.text("継ぐ");
    c.press(36);
    let (reading, value) = c.session.take_registration().unwrap();
    assert!(c.session.take_registration().is_none());
    tsugu_ime::persist_registration(&dir, &reading, &value).unwrap();
    let file = dir.join("registered.tsv");
    assert_eq!(
        std::fs::metadata(&file).unwrap().permissions().mode() & 0o777,
        0o600
    );
    let mut dict = Dictionary::default();
    assert_eq!(dict.import_mozc(&std::fs::read_to_string(file).unwrap()), 1);
    let mut restored = Client {
        session: Session::new(Engine::Skk, dict),
        ..Client::default()
    };
    restored.text("Tsugu");
    restored.press(49);
    restored.press(36);
    assert_eq!(restored.committed, "継ぐ");
    assert!(tsugu_ime::persist_registration(&dir, "a", "x\ny").is_err());
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn modes_and_clients_are_independent() {
    let mut a = Client::default();
    let mut b = Client::default();
    a.press(98);
    assert_eq!(a.session.mode(), Mode::Katakana);
    a.text("tsugu");
    b.text("tsugu");
    assert_eq!(a.marked, "ツグ");
    assert_eq!(b.marked, "つぐ");
    a.press(102);
    a.text("Rust");
    assert_eq!(a.committed, "ツグRust");
    a.press(104);
    assert_eq!(a.session.mode(), Mode::Hiragana);
}

#[test]
fn passthrough_does_not_mutate_input() {
    let mut c = Client::default();
    c.text("ka");
    for (code, flags, s) in [
        (0, COMMAND, "a"),
        (0, OPTION, "å"),
        (0, 0, "ab"),
        (0, 0, ""),
        (48, SHIFT, "\t"),
        (36, COMMAND, ""),
        (0, CONTROL, "x"),
        (0, 0, "\u{f700}"),
    ] {
        assert!(!c.send(code, flags, s));
        assert_eq!(c.marked, "か");
    }
}

fn context(prefix: &str) -> Context {
    Context {
        scope: "org.tsugu.test".into(),
        suffix: String::new(),
        caret: prefix.encode_utf16().count(),
        prefix: prefix.into(),
    }
}

#[test]
fn stale_request_does_not_cross_sessions() {
    let (entered, ready) = std::sync::mpsc::channel();
    let (release, wait) = std::sync::mpsc::channel();
    let worker = Worker::new(move |ctx| {
        if ctx.prefix == "old" {
            entered.send(()).unwrap();
            wait.recv().unwrap();
        }
        ctx.prefix.clone()
    });
    let stale = worker.submit(context("old")).unwrap();
    ready.recv_timeout(Duration::from_secs(1)).unwrap();
    drop(stale);
    let active = worker.submit(context("new")).unwrap();
    assert!(worker.submit(context("overflow")).is_none());
    release.send(()).unwrap();
    loop {
        match active.poll() {
            Poll::Wait => std::thread::sleep(Duration::from_millis(1)),
            Poll::Ready(c, s) => {
                assert_eq!(c, context("new"));
                assert_eq!(s, "new");
                break;
            }
            Poll::Cancelled => panic!("missing reply"),
        }
    }
}

#[test]
fn reject_missing_scope_or_invalid_response() {
    let worker = Worker::new(|_| "\0".into());
    assert!(worker.submit(context(" ")).is_none());
    assert!(worker
        .submit(Context {
            scope: String::new(),
            ..context("x")
        })
        .is_none());
    let p = worker.submit(context("x")).unwrap();
    loop {
        match p.poll() {
            Poll::Wait => std::thread::sleep(Duration::from_millis(1)),
            Poll::Cancelled => break,
            Poll::Ready(_, _) => panic!("invalid response became visible"),
        }
    }
}

#[test]
fn timed_out_ranking_preserves_dictionary_order() {
    let worker = Worker::new(|_| "late".into());
    let request = worker
        .submit_for(context("reading"), Duration::ZERO)
        .unwrap();
    let mut c = Client::default();
    c.text("kyou");
    c.press(49);
    assert_eq!(c.session.reading(), "きょう");
    assert!(matches!(request.poll(), Poll::Cancelled));
    c.press(36);
    assert_eq!(c.committed, "今日");
    assert!(c.session.reorder_candidates(&["京".into()]).is_none());
}

#[test]
fn reranking_only_reorders_dictionary_candidates() {
    let mut c = Client::default();
    c.text("kyou");
    c.press(49);
    let out = c
        .session
        .reorder_candidates(&["unknown".into(), "京".into()])
        .unwrap();
    assert_eq!(out.preedit, "京");
    assert!(!out.candidates.iter().any(|s| s == "unknown"));
    c.press(36);
    assert_eq!(c.committed, "京");
}

#[test]
fn context_denied_by_default_and_in_secure_fields() {
    use tsugu_ime::can_read_context;
    let app = "org.tsugu.test";
    let allow = vec![app.to_owned()];
    assert!(can_read_context(false, &allow, app, 8, 0));
    assert!(!can_read_context(true, &allow, app, 8, 0));
    assert!(!can_read_context(false, &allow, app, 8, 4));
    assert!(!can_read_context(
        false,
        &allow,
        app,
        isize::MAX as usize,
        0
    ));
    assert!(!can_read_context(false, &allow, app, 0, 0));
    assert!(!can_read_context(false, &allow, "org.tsugu.test2", 8, 0));
    assert!(!can_read_context(false, &["*".to_owned()], app, 8, 0));
    assert!(!can_read_context(false, &[], app, 8, 0));
}

#[test]
fn registration_refuses_world_readable_directory() {
    use std::os::unix::fs::PermissionsExt;
    let dir = std::env::temp_dir().join(format!("tsugu-privacy-{}", std::process::id()));
    std::fs::create_dir(&dir).unwrap();
    std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o755)).unwrap();
    assert!(tsugu_ime::persist_registration(&dir, "つぐ", "継ぐ").is_err());
    assert!(!dir.join("registered.tsv").exists());
    std::fs::remove_dir(dir).unwrap();
}

#[test]
fn ghost_geometry_and_permissions_fail_closed() {
    use tsugu_ime::{allowed, fits_screen};
    let scope = "org.tsugu.test";
    let list = vec![scope.into()];
    assert!(allowed(false, &list, scope, Some(scope)));
    assert!(!allowed(true, &list, scope, Some(scope)));
    assert!(!allowed(false, &list, scope, None));
    assert!(!allowed(false, &list, scope, Some("org.tsugu.other")));
    assert!(!allowed(false, &[], scope, Some(scope)));
    let screen = [-1200.0, 20.0, 1200.0, 800.0];
    assert!(fits_screen([-100.0, 40.0, 90.0, 16.0], screen));
    assert!(!fits_screen([-100.0, 40.0, 120.0, 16.0], screen));
    assert!(!fits_screen([-100.0, 0.0, 90.0, 16.0], screen));
    assert!(!fits_screen([-100.0, 40.0, 90.0, f64::NAN], screen));
}

#[test]
fn deadlines_are_bounded() {
    assert_eq!(tsugu_ime::deadline_ms(None), 300);
    assert_eq!(tsugu_ime::deadline_ms(Some("x")), 300);
    assert_eq!(tsugu_ime::deadline_ms(Some("0")), 10);
    assert_eq!(tsugu_ime::deadline_ms(Some("1200")), 1200);
    assert_eq!(tsugu_ime::deadline_ms(Some("10001")), 10000);
}

#[test]
fn policy_rejects_symlinks_and_untrusted_permissions() {
    use std::os::unix::fs::{symlink, DirBuilderExt, PermissionsExt};
    use tsugu_ime::read_allowlist;
    let dir = std::env::temp_dir().join(format!("tsugu-policy-{}", std::process::id()));
    std::fs::DirBuilder::new().mode(0o700).create(&dir).unwrap();
    let file = dir.join("completion.allow");
    std::fs::write(&file, "# comment\ncom.example.App\n*\ncom.*\n").unwrap();
    assert_eq!(
        read_allowlist(&dir, "completion.allow"),
        ["com.example.App"]
    );
    symlink(&file, dir.join("learning.allow")).unwrap();
    assert!(read_allowlist(&dir, "learning.allow").is_empty());
    std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o666)).unwrap();
    assert!(read_allowlist(&dir, "completion.allow").is_empty());
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn reconversion_rechecks_the_current_selection() {
    use tsugu_ime::{valid_selection, Reconversion, Selection};
    use tsugu_input::Key;
    let s = Selection {
        scope: "org.tsugu.test".into(),
        start: 3,
        text: "京".into(),
    };
    let (mut pending, out) = Reconversion::begin(s.clone(), Dictionary::default()).unwrap();
    assert!(out.commit.is_empty());
    assert!(pending.same_range(&s.scope, 3, 1));
    assert!(!pending.same_range("other", 3, 1));
    assert!(!pending.same_range(&s.scope, 2, 1));
    assert!(!pending.same_range(&s.scope, 3, 2));
    assert!(out.candidates.iter().any(|s| s == "今日"));
    for other in [
        Selection {
            scope: "other".into(),
            ..s.clone()
        },
        Selection {
            start: 2,
            ..s.clone()
        },
        Selection {
            text: "語".into(),
            ..s.clone()
        },
    ] {
        assert!(pending.handle(&other, Key::Enter).is_none());
    }
    assert!(pending.handle(&s, Key::Escape).is_none());
    assert_eq!(pending.handle(&s, Key::Enter).unwrap().commit, "今日");
    assert!(valid_selection(0, 128, 128));
    for (start, len, size) in [
        (0, 129, 129),
        (1, 0, 2),
        (usize::MAX, 1, 1),
        (0, 1, -1),
        (0, 1, isize::MAX),
        (1, 2, 2),
    ] {
        assert!(!valid_selection(start, len, size));
    }
}

#[test]
fn textedit_mid_composition_script_restores_previous_commit() {
    // Replay the real AppleScript loops without a desktop or keyboard access.
    let mut client = Client::default();
    let mut checkpoints = Vec::new();
    for line in include_str!("textedit.applescript").lines() {
        let Some(list) = line.strip_prefix("repeat with k in {") else {
            continue;
        };
        for raw in list.strip_suffix('}').unwrap().split(", ") {
            let code = raw.parse::<u16>().unwrap();
            let text = match code {
                45 => "n",
                34 => "i",
                4 => "h",
                31 => "o",
                5 => "g",
                _ => "",
            };
            assert!(client.send(code, 0, text));
            match code {
                123 => {
                    assert_eq!(client.marked, "にご");
                    assert_eq!(client.position, 1);
                }
                124 => {
                    assert_eq!(client.marked, "にほんご");
                    assert_eq!(client.position, 4);
                }
                49 => assert_eq!(client.marked, "日本語"),
                53 => checkpoints.push(client.marked.clone()),
                _ => {}
            }
        }
        assert!(client.marked.is_empty());
        checkpoints.push(client.committed.clone());
    }
    assert_eq!(
        checkpoints,
        ["日本語", "にほんご", "", "日本語", "日本語にほんご"]
    );
}

#[test]
fn preview_expires_without_timer_and_rejects_host_side_edits() {
    let original = context("今日");
    assert!(original.same_anchor("org.tsugu.test", 2));
    assert!(!original.same_anchor("org.tsugu.other", 2));
    assert!(!original.same_anchor("org.tsugu.test", 1));
    assert!(original.preview_valid(Some(&original), Duration::from_millis(4999)));
    assert!(!original.preview_valid(Some(&original), Duration::from_secs(5)));
    assert!(!original.preview_valid(None, Duration::ZERO));
    for stale in [
        context("明日"),
        Context {
            scope: "org.tsugu.other".into(),
            ..original.clone()
        },
        Context {
            caret: 3,
            ..original.clone()
        },
        Context {
            suffix: "。".into(),
            ..original.clone()
        },
    ] {
        assert!(!original.preview_valid(Some(&stale), Duration::ZERO));
    }
}

#[test]
fn partial_accept_keeps_combining_marks_and_emoji_together() {
    use tsugu_ime::accepted_text;
    assert_eq!(accepted_text("", true), "");
    for first in ["か\u{3099}", "🇯🇵", "👩🏽‍💻", "✈️", "x", "\r\n"] {
        let suggestion = format!("{first}abc");
        assert_eq!(accepted_text(&suggestion, true), first);
        assert_eq!(accepted_text(&suggestion, false), suggestion);
    }
}

#[test]
fn tab_acceptance_respects_existing_graphemes_and_line_breaks() {
    use tsugu_ime::{accepted_text, single_line_preview};
    let ctx = Context {
        suffix: "\n".into(),
        ..context("Hello")
    };
    let suggestion = "\rcontinued";
    assert!(ctx.allows_insertion(suggestion));
    assert!(!ctx.allows_insertion(accepted_text(suggestion, true)));
    assert!(!ctx.allows_insertion("\u{301}a"));
    assert!(!ctx.allows_insertion("end\r"));
    for first in [" ", ",", "!", "\n", "\r\n", "\u{2028}", "\u{2029}"] {
        let text = format!("{first}continued");
        assert_eq!(accepted_text(&text, true), first);
        assert!(ctx.allows_insertion(first));
        assert!(ctx.allows_insertion(&text));
        assert_eq!(single_line_preview(&text), matches!(first, " " | "," | "!"));
    }
    let emoji = Context {
        suffix: "💻".into(),
        ..context("Role: ")
    };
    assert!(!emoji.allows_insertion("👩‍"));
    assert!(emoji.allows_insertion("👩‍💻"));
}

#[test]
fn opt_in_profiles_start_isolated_sessions_and_reject_ambiguous_policy() {
    use std::os::unix::fs::{symlink, DirBuilderExt, PermissionsExt};
    use tsugu_ime::InputProfiles;
    use tsugu_input::Key;

    let dir = std::env::temp_dir().join(format!("tsugu-profiles-{}", std::process::id()));
    std::fs::DirBuilder::new().mode(0o700).create(&dir).unwrap();
    let file = dir.join("input-profiles.tsv");
    assert!(InputProfiles::load(&dir).is_empty());
    let rows = "# local settings\norg.test.A\tskk\tkatakana\norg.test.B\tstandard\tascii\n";
    std::fs::write(&file, rows).unwrap();
    let profiles = InputProfiles::load(&dir);
    let dictionary = Dictionary::default();
    let open = |app| profiles.start(app, Some(app), false, &dictionary).unwrap();
    let mut a = open("org.test.A");
    assert_eq!((a.engine(), a.mode()), (Engine::Skk, Mode::Katakana));
    assert!(a.handle(Key::Char('K')).commit.is_empty());
    let mut b = open("org.test.B");
    assert_eq!((b.engine(), b.mode()), (Engine::Standard, Mode::Ascii));
    assert_eq!(b.handle(Key::Char('x')).commit, "x");
    assert!(b.flush().is_empty());
    let mut next = open("org.test.A");
    assert!(next.flush().is_empty());
    next.handle(Key::Mode(Mode::Hiragana));
    assert_eq!(next.mode(), Mode::Hiragana);
    assert_eq!(open("org.test.A").mode(), Mode::Katakana);
    for (app, front, secure) in [
        ("org.test.A", None, false),
        ("org.test.A", Some("org.test.B"), false),
        ("org.test.B", Some("org.test.B"), true),
        ("org.test.a", Some("org.test.a"), false),
        ("org.test.A.extra", Some("org.test.A.extra"), false),
    ] {
        assert!(profiles.start(app, front, secure, &dictionary).is_none());
    }

    for invalid in [
        "org.test.A\tstandard\thiragana",
        "*\tskk\tascii",
        "org..C\tskk\tascii",
        "org.test.C\tunknown\tascii",
        "org.test.C\tskk\tunknown",
        "org.test.C\tskk\tascii\tlearn",
    ] {
        std::fs::write(&file, format!("{rows}{invalid}")).unwrap();
        assert!(InputProfiles::load(&dir).is_empty());
    }
    std::fs::write(&file, rows).unwrap();
    std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o666)).unwrap();
    assert!(InputProfiles::load(&dir).is_empty());
    std::fs::remove_file(&file).unwrap();
    std::fs::write(dir.join("target"), rows).unwrap();
    symlink(dir.join("target"), &file).unwrap();
    assert!(InputProfiles::load(&dir).is_empty());
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn inserting_roman_units_keeps_the_following_kana_in_both_engines() {
    let mut client = Client::default();
    client.text("yo");
    client.press(123);
    client.text("k");
    assert_eq!(client.marked, "kよ");
    assert_eq!(client.position, 1);
    client.text("a");
    assert_eq!(client.marked, "かよ");
    assert_eq!(client.position, 1);
    client.press(36);
    assert_eq!(client.committed, "かよ");

    assert!(client.send(1, CONTROL | SHIFT, "S"));
    client.text("You");
    client.press(123);
    client.press(123);
    client.text("Ka");
    client.press(124);
    assert_eq!(client.marked, "▽かよう");
    assert_eq!(client.position, 3);
    client.press(53);
    assert_eq!(client.marked, "");
    assert_eq!(client.committed, "かよ");
}

#[test]
fn cancelling_okuri_deletes_each_original_unit_without_touching_the_document() {
    let mut client = Client::default();
    client.text("eki");
    client.press(36);
    assert!(client.send(1, CONTROL | SHIFT, "S"));
    client.text("KyanI");
    for (code, expected) in [(53, "▽きゃんい"), (51, "▽きゃん"), (51, "▽きゃ"), (51, "")]
    {
        client.press(code);
        assert_eq!(client.marked, expected);
        assert_eq!(client.position, expected.encode_utf16().count());
        assert_eq!(client.committed, "えき");
    }
}

#[test]
fn register_skk_after_editing_inside_the_surface() {
    let mut c = Client::default();
    assert!(c.send(1, CONTROL | SHIFT, ""));
    c.text("Tsugu");
    c.press(49);
    assert_eq!(c.marked, "[つぐ]");
    c.text("yo");
    c.press(123);
    c.text("k");
    assert_eq!((&*c.marked, c.position), ("[つぐ]kよ", 5));
    c.text("a");
    assert_eq!((&*c.marked, c.position), ("[つぐ]かよ", 5));
    c.press(36);
    assert_eq!(c.committed, "かよ");
    assert!(c.marked.is_empty());
    assert_eq!(
        c.session.take_registration(),
        Some(("つぐ".into(), "かよ".into()))
    );
    assert_eq!(c.session.take_registration(), None);
    c.text("Tsugu");
    c.press(49);
    assert_eq!(c.marked, "▼かよ");
    c.press(36);
    assert_eq!(c.committed, "かよかよ");
    assert_eq!(c.session.take_registration(), None);
}

#[test]
fn registration_append_separates_an_incomplete_tail_and_skips_repeated_rows() {
    use std::fs;
    let dir = std::env::temp_dir().join(format!("tsugu-registration-tail-{}", std::process::id()));
    let save = |surface| tsugu_ime::persist_registration(&dir, "つぐ", surface).unwrap();
    save("継ぐ");
    let path = dir.join("registered.tsv");
    let first = fs::read(&path).unwrap();
    save("継ぐ");
    assert_eq!(fs::read(&path).unwrap(), first);
    let mut interrupted = first;
    interrupted.extend_from_slice("つぐ\t0\t0\t0\t".as_bytes());
    interrupted.extend_from_slice(b"\xe3\x81");
    fs::write(&path, &interrupted).unwrap();
    save("接ぐ");
    save("継ぐ");
    let fresh = Dictionary::from_profile(&dir).unwrap();
    assert!(fs::read(&path).unwrap().starts_with(&interrupted));
    fs::remove_dir_all(dir).unwrap();
    assert_eq!(fresh.exact("つぐ")[0].surface, "継ぐ");
    assert_eq!(fresh.exact("つぐ")[1].surface, "接ぐ");
}

#[test]
fn completion_window_cannot_split_graphemes_or_accept_ambiguous_utf16() {
    use tsugu_ime::split_context;
    for cluster in ["か\u{3099}", "👩‍💻", "🇯🇵", "\r\n", "👍🏽", "𠮷"] {
        let n = cluster.encode_utf16().count();
        for i in 1..n {
            assert!(split_context(cluster.into(), i, n - i).is_none());
        }
        assert_eq!(
            split_context(format!("{cluster}。"), n, 1),
            Some((cluster.into(), "。".into()))
        );
        assert_eq!(
            split_context(cluster.into(), n, 0),
            Some((cluster.into(), String::new()))
        );
    }
    assert!(split_context("a\u{fffd}".into(), 1, 1).is_none());
    assert!(split_context("a😀".into(), 1, 1).is_none());
    assert!(split_context("字".repeat(192), 128, 64).is_some());
    assert!(split_context("字".repeat(192), 129, 63).is_none());
    assert!(split_context("字".repeat(192), 127, 65).is_none());
    assert!(split_context("a".into(), usize::MAX, usize::MAX).is_none());
}

#[test]
fn cancelling_segment_edits_restores_the_hidden_caret_before_deleting() {
    for mode in [97, 98] {
        for cancel in [53, 51, 117] {
            let mut c = Client::default();
            c.press(mode);
            c.text("kyounihongo👩🏽‍💻");
            c.press(123);
            let original = c.marked.clone();
            let caret = c.position;
            assert_eq!(caret, 7);
            c.press(49);
            c.press(124);
            assert!(c.send(123, SHIFT, ""));
            c.press(125);
            assert_ne!(c.position, caret);
            c.press(cancel);
            assert_eq!(c.marked, original, "cancel key {cancel}");
            assert_eq!(c.position, caret);
            assert!(c.committed.is_empty());
            // A second forward delete acts at the now-visible caret.
            c.press(117);
            assert_eq!(c.marked, original.strip_suffix("👩🏽‍💻").unwrap());
            c.press(36);
            assert_eq!(c.committed, original.strip_suffix("👩🏽‍💻").unwrap());
        }
    }
}

#[test]
fn forward_delete_during_skk_selection_consumes_the_key_and_retains_okuri() {
    let mut c = Client::default();
    assert!(c.send(1, CONTROL | SHIFT, ""));
    c.text("KaKu");
    assert_eq!(c.marked, "▼書く");
    c.press(117);
    assert_eq!(c.marked, "▽かく");
    assert!(c.committed.is_empty());
    c.press(36);
    assert_eq!(c.committed, "かく");
}

#[test]
fn cancelling_reconversion_keeps_the_selected_text_out_of_host_deletion() {
    use tsugu_ime::{Reconversion, Selection};
    let original = Selection {
        scope: "org.tsugu.test".into(),
        start: 2,
        text: "今日👩🏽‍💻".into(),
    };
    for code in [53, 51, 117] {
        let (mut pending, out) =
            Reconversion::begin(original.clone(), Dictionary::default()).unwrap();
        assert!(out.commit.is_empty());
        let cycle = translate(49, 0, "").unwrap();
        assert!(!Reconversion::is_cancel(cycle));
        assert!(pending.handle(&original, cycle).unwrap().commit.is_empty());
        let key = translate(code, 0, "").unwrap();
        assert!(Reconversion::is_cancel(key));
        assert!(pending.handle(&original, key).is_none());
        for modifier in [COMMAND, OPTION, CONTROL] {
            assert!(!translate(code, modifier, "").is_some_and(Reconversion::is_cancel));
        }
    }
    for code in [36, 48, 123, 124, 125, 126] {
        assert!(!Reconversion::is_cancel(translate(code, 0, "").unwrap()));
    }
}

#[test]
fn conditional_okuri_survive_reload_and_legacy_appends() {
    use std::fs;
    use tsugu_ime::{persist_registration, persist_registration_with_okuri as save};
    let dir = std::env::temp_dir().join(format!("tsugu-okuri-{}", std::process::id()));
    let path = dir.join("registered.tsv");
    let mut c = Client {
        session: Session::new(Engine::Skk, Dictionary::empty()),
        ..Default::default()
    };
    for (raw, stem, suffix) in [("KaKu", "描", "く"), ("KaKi", "書", "き")] {
        c.text(raw);
        while c.marked.starts_with('▼') {
            c.press(49);
        }
        assert_eq!(c.marked, "[かk]");
        c.text(stem);
        c.press(36);
        let (key, word, ending) = c.session.take_registration_with_okuri().unwrap();
        assert_eq!((&*key, &*word, &*ending), ("かk", stem, suffix));
        assert!(c.session.take_registration().is_none());
        save(&dir, &key, &word, &ending).unwrap();
        let saved = fs::read(&path).unwrap();
        save(&dir, &key, &word, &ending).unwrap();
        persist_registration(&dir, &key, &word).unwrap();
        assert_eq!(fs::read(&path).unwrap(), saved);
    }
    assert_eq!(c.committed, "描く書き");
    let earlier = fs::read(&path).unwrap();
    for bad in ["く\n", "く\t", "\0"] {
        assert!(save(&dir, "かk", "壊", bad).is_err());
    }
    assert_eq!(fs::read(&path).unwrap(), earlier);
    persist_registration(&dir, "かk", "掻").unwrap();
    fs::write(dir.join("dictionary.skk"), "かk /[く/別/]/").unwrap();
    for fallback in ["掻け", "書け"] {
        let d = Dictionary::from_profile(&dir).unwrap();
        for (raw, expected) in [("KaKu", "描く"), ("KaKi", "書き"), ("KaKe", fallback)] {
            c.session = Session::new(Engine::Skk, d.clone());
            c.text(raw);
            assert_eq!(c.marked, format!("▼{expected}"));
            c.press(36);
            assert!(c.committed.ends_with(expected));
        }
        fs::write(&path, &earlier).unwrap();
    }
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn reconversion_enter_and_click_commit_the_same_registered_candidate() {
    use tsugu_ime::{persist_registration, Reconversion, Selection};
    use tsugu_input::Key;
    let dir = std::env::temp_dir().join(format!("tsugu-reselect-{}", std::process::id()));
    for word in ["公", "光", "校"] {
        persist_registration(&dir, "こう", word).unwrap();
    }
    let dictionary = Dictionary::from_profile(&dir).unwrap();
    std::fs::remove_dir_all(dir).unwrap();
    let selection = Selection {
        scope: "org.tsugu.test".into(),
        start: 3,
        text: "公".into(),
    };
    let (mut keys, mut panel) = Reconversion::begin(selection.clone(), dictionary.clone()).unwrap();
    assert_eq!(&panel.candidates[..3], ["校", "光", "公"]);
    for key in [Key::Down, Key::Space, Key::Up] {
        panel = keys.handle(&selection, key).unwrap();
        assert!(panel.commit.is_empty());
        assert_eq!(panel.candidates[panel.selected], panel.preedit);
    }
    let expected = &panel.candidates[panel.selected];
    assert_eq!(expected, "光");
    let (mut click, _) = Reconversion::begin(selection.clone(), dictionary).unwrap();
    let clicked = click
        .handle(&selection, Key::Select(panel.selected))
        .unwrap();
    assert_eq!(clicked.commit, *expected);
    assert_eq!(
        keys.handle(&selection, Key::Enter).unwrap().commit,
        *expected
    );
}

#[test]
fn reconversion_accepts_one_intact_line_within_the_utf16_limit() {
    use tsugu_ime::{Reconversion, Selection};
    let begin = |text: &str| {
        Reconversion::begin(
            Selection {
                scope: "org.tsugu.test".into(),
                start: 3,
                text: text.into(),
            },
            Dictionary::default(),
        )
    };
    let limit = "😀".repeat(64);
    assert!(begin(&limit).is_some());
    assert!(begin(&format!("{limit}京")).is_none());
    assert!(begin("👩‍💻とか\u{3099}").is_some());
    for separator in ['\u{2028}', '\u{2029}', '\u{fffd}', '\r', '\n'] {
        assert!(
            begin(&format!("今日{separator}です")).is_none(),
            "{separator:?}"
        );
    }
}

#[test]
fn forward_delete_at_the_end_of_a_pending_skk_unit_stays_in_preedit() {
    for (prefix, expected, suffix, commit) in [("KaK", "▽かk", "u", "書く"), ("k", "k", "a", "か")]
    {
        let mut c = Client::default();
        assert!(c.send(1, CONTROL | SHIFT, ""));
        assert!(!c.send(117, 0, ""));
        c.text(prefix);
        assert_eq!(c.marked, expected);
        let caret = c.position;
        assert!(c.send(117, 1 << 23, "\u{f728}"), "{prefix}");
        assert_eq!(c.position, caret);
        assert_eq!(c.marked, expected);
        assert!(c.committed.is_empty());
        c.text(suffix);
        if !c.marked.is_empty() {
            c.press(36);
        }
        assert_eq!(c.committed, commit);
        assert!(!c.send(117, 0, ""));
    }
}

#[test]
fn plain_navigation_and_cancel_keys_never_leave_marked_text_for_the_host() {
    for (engine, trace) in [
        (Engine::Standard, "k"),
        (Engine::Standard, "nihon"),
        (Engine::Standard, "nihon_"),
        (Engine::Skk, "k"),
        (Engine::Skk, "/"),
        (Engine::Skk, "Kyou"),
        (Engine::Skk, "KaK"),
        (Engine::Skk, "KaKu"),
        (Engine::Skk, "Kyou_"),
        (Engine::Skk, "Mizu_"),
        (Engine::Skk, "Mizu_ura"),
    ] {
        for code in [123, 124, 125, 126, 48, 51, 53] {
            let mut c = Client::default();
            if engine == Engine::Skk {
                assert!(c.send(1, CONTROL | SHIFT, ""));
            }
            assert!(!c.send(code, 0, ""), "idle {engine:?} {code}");
            for ch in trace.chars() {
                if ch == '_' {
                    c.press(49);
                } else {
                    c.text(&ch.to_string());
                }
            }
            assert!(!c.marked.is_empty());
            let original = (c.marked.clone(), c.position);
            assert!(c.send(code, 0, ""), "{engine:?} {trace} {code}");
            let stays = match code {
                123 | 124 => {
                    engine == Engine::Skk && ["k", "KaK", "KaKu", "Kyou_"].contains(&trace)
                }
                125 | 126 => !original.0.starts_with('▼') && trace != "nihon_",
                48 => engine == Engine::Skk && !original.0.starts_with('▼'),
                _ => false,
            };
            if stays {
                assert_eq!(
                    (c.marked, c.position),
                    original,
                    "{engine:?} {trace} {code}"
                );
            }
            assert!(c.committed.is_empty());
            assert!(c.session.take_registration().is_none());
        }
    }
}

#[test]
fn plain_navigation_preserves_shortcuts_ascii_and_assigned_tab_actions() {
    for engine in [Engine::Standard, Engine::Skk] {
        let mut c = Client::default();
        if engine == Engine::Skk {
            assert!(c.send(1, CONTROL | SHIFT, ""));
        }
        c.text("k");
        let up = tsugu_input::Key::Up;
        let pending = c.session.handle(up);
        assert!(!tsugu_ime::keep_marked_navigation(up, 0, false, &pending));
        assert!(!c.send(48, SHIFT, "\u{19}"));
        for flags in [COMMAND, CONTROL, OPTION, SHIFT] {
            for (code, text) in [(48, "\t"), (125, "\u{f701}"), (126, "\u{f700}")] {
                assert!(!c.send(code, flags, text));
                assert_eq!(c.marked, "k");
            }
        }
        c.press(53);
        c.press(109);
        c.text("k");
        assert_eq!(c.committed, "k");
        for code in [123, 124, 125, 126, 48, 51, 53] {
            assert!(!c.send(code, 0, ""));
        }
    }
    let mut c = Client::default();
    c.text("niho");
    c.press(48);
    assert_eq!(c.marked, "日本");
    c.press(53);
    c.press(53);
    assert!(c.send(1, CONTROL | SHIFT, ""));
    c.text("KaKu");
    c.press(48);
    assert_eq!(c.marked, "▼描く");
    c.press(36);
    assert_eq!(c.committed, "描く");
    assert!(!c.send(48, 0, "\t"));
}

#[test]
fn bare_space_does_not_split_empty_or_incomplete_skk_readings() {
    for (trace, next, expected) in [("KaK", "u", "▼書く"), ("/", "12", "▽12")] {
        let mut c = Client::default();
        assert!(c.send(1, CONTROL | SHIFT, ""));
        assert!(!c.send(49, 0, " "));
        c.text(trace);
        let original = (c.marked.clone(), c.position);
        for flags in [SHIFT, COMMAND, CONTROL, OPTION] {
            assert!(!c.send(49, flags, " "));
        }
        assert!(c.send(49, 0, " "), "{trace}");
        assert_eq!((c.marked.clone(), c.position), original);
        assert!(c.committed.is_empty());
        assert!(c.session.take_registration().is_none());
        c.text(next);
        assert_eq!(c.marked, expected);
    }
}

#[test]
fn shifted_shortcuts_do_not_choose_or_commit_a_conversion() {
    for (engine, expected) in [(Engine::Standard, "日本語"), (Engine::Skk, "書く")] {
        let mut c = Client::default();
        if engine == Engine::Skk {
            assert!(c.send(1, CONTROL | SHIFT, ""));
            c.text("KaKu");
        } else {
            c.text("nihongo");
            c.press(49);
        }
        let original = (c.marked.clone(), c.position);
        for (code, text) in [
            (36, "\r"),
            (76, "\u{3}"),
            (48, "\u{19}"),
            (49, " "),
            (125, "\u{f701}"),
            (126, "\u{f700}"),
            (97, "\u{f709}"),
            (98, "\u{f70a}"),
            (109, "\u{f70d}"),
            (102, ""),
            (104, ""),
        ] {
            assert!(!c.send(code, SHIFT, text), "{engine:?} {code}");
            assert!(translate(code, SHIFT, "").is_none());
            assert_eq!((c.marked.clone(), c.position), original);
            assert!(c.committed.is_empty());
        }
        c.press(36);
        assert_eq!(c.committed, expected);
    }
}

#[test]
fn caps_lock_preserves_tab_and_shift_tab_without_stealing_shortcuts() {
    use tsugu_ime::shortcut_modifiers;
    let caps = 1 << 16;
    for state in [0, caps, caps | 0x101] {
        assert_eq!(shortcut_modifiers(state), 0);
        assert_eq!(shortcut_modifiers(state | SHIFT), SHIFT);
        for modifier in [COMMAND, CONTROL, OPTION, 1 << 23] {
            assert_ne!(shortcut_modifiers(state | SHIFT | modifier) & !SHIFT, 0);
        }
    }
}
