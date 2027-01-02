//! IMK controllers share the main thread. Publish only confirmed, saved
//! registrations, never a client's session or its private in-progress edits.
use std::cell::{Cell, RefCell};
use tsugu_input::{Dictionary, Session};

thread_local! {
    static SAVED: RefCell<Option<(u64, Dictionary)>> = const { RefCell::new(None) };
}

pub(super) fn save(
    dir: &std::path::Path,
    initial: &Dictionary,
    reading: &str,
    surface: &str,
    suffix: &str,
) -> std::io::Result<()> {
    tsugu_ime::persist_registration_with_okuri(dir, reading, surface, suffix)?;
    SAVED.with_borrow_mut(|saved| {
        // Another controller may have registered a different word while
        // this one was composing. Merge into the newest snapshot.
        let (revision, dictionary) = saved.get_or_insert_with(|| (0, initial.clone()));
        dictionary.register_skk(reading, surface, suffix);
        *revision = revision.wrapping_add(1);
    });
    Ok(())
}

#[derive(Default)]
pub(super) struct Cursor(Cell<u64>);

impl Cursor {
    // SKK has already applied the word locally when the host receives it.
    // Undo only the dictionary mutation on failure. Keep the committed text.
    pub(super) fn rollback(&self, session: &RefCell<Session>, initial: &Dictionary) {
        SAVED.with_borrow(|saved| {
            let (revision, dictionary) = saved.as_ref().map_or((0, initial), |(n, d)| (*n, d));
            *session.borrow_mut().dictionary_mut() = dictionary.clone();
            self.0.set(revision);
        });
    }

    pub(super) fn refresh(&self, session: &RefCell<Session>, editing: bool) {
        if editing {
            return;
        }
        SAVED.with_borrow(|saved| {
            if let Some((revision, dictionary)) = saved {
                if self.0.get() != *revision {
                    *session.borrow_mut().dictionary_mut() = dictionary.clone();
                    self.0.set(*revision);
                }
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tsugu_input::{Engine, Key};

    fn type_keys(session: &RefCell<Session>, input: &str) -> String {
        let mut marked = String::new();
        for c in input.chars() {
            let key = if c == ' ' { Key::Space } else { Key::Char(c) };
            marked = session.borrow_mut().handle(key).preedit;
        }
        marked
    }

    #[test]
    fn successful_registrations_survive_client_changes_and_restart() {
        SAVED.take();
        let dir = std::env::temp_dir().join(format!("tsugu-live-skk-{}", std::process::id()));
        let initial = Dictionary::default();
        let client = || RefCell::new(Session::new(Engine::Skk, initial.clone()));
        let a = client();
        let b = client();
        assert_eq!(type_keys(&a, "Mizukara 水柄"), "[みずから]水柄");
        assert_eq!(type_keys(&b, "KaKu"), "▼書く");
        assert_eq!(a.borrow_mut().handle(Key::Enter).commit, "水柄");
        let (key, word, suffix) = a.borrow_mut().take_registration_with_okuri().unwrap();
        save(&dir, &initial, &key, &word, &suffix).unwrap();
        let seen = Cursor::default();
        seen.refresh(&b, true);
        assert!(b.borrow().dictionary().exact("みずから").is_empty());
        assert_eq!(b.borrow_mut().handle(Key::Enter).commit, "書く");
        seen.refresh(&b, false);
        assert_eq!(type_keys(&b, "Mizukara "), "▼水柄");
        assert_eq!(b.borrow_mut().flush(), "水柄");
        save(&dir, &initial, "かk", "描", "く").unwrap();
        assert!(save(&dir.join("registered.tsv"), &initial, "かk", "掻", "く").is_err());
        for (session, cursor) in [(&b, seen), (&client(), Cursor::default())] {
            cursor.refresh(session, false);
            assert_eq!(type_keys(session, "KaKu"), "▼描く");
            assert_eq!(session.borrow_mut().flush(), "描く");
            assert_eq!(type_keys(session, "Mizukara "), "▼水柄");
        }
        let restarted = RefCell::new(Session::new(
            Engine::Skk,
            Dictionary::from_profile(&dir).unwrap(),
        ));
        std::fs::remove_dir_all(dir).unwrap();
        assert_eq!(type_keys(&restarted, "KaKu"), "▼描く");
        assert_eq!(restarted.borrow_mut().flush(), "描く");
        assert_eq!(type_keys(&restarted, "Mizukara "), "▼水柄");
    }

    #[test]
    fn failed_write_does_not_override_the_last_saved_registration() {
        SAVED.take();
        let dir = std::env::temp_dir().join(format!("tsugu-failed-skk-{}", std::process::id()));
        let initial = Dictionary::default();
        let local = RefCell::new(Session::new(Engine::Skk, initial.clone()));
        let cursor = Cursor::default();
        save(&dir, &initial, "みずから", "水柄", "").unwrap();
        cursor.refresh(&local, false);
        assert_eq!(type_keys(&local, "Mizukara  失敗"), "[みずから]失敗");
        assert_eq!(local.borrow_mut().handle(Key::Enter).commit, "失敗");
        let (key, word, suffix) = local.borrow_mut().take_registration_with_okuri().unwrap();
        std::fs::set_permissions(
            dir.join("registered.tsv"),
            std::os::unix::fs::PermissionsExt::from_mode(0o644),
        )
        .unwrap();
        assert!(save(&dir, &initial, &key, &word, &suffix).is_err());
        cursor.rollback(&local, &initial);
        assert!(local.borrow_mut().flush().is_empty());
        cursor.refresh(&local, false);
        assert_eq!(type_keys(&local, "Mizukara "), "▼水柄");
        assert_eq!(local.borrow_mut().flush(), "水柄");
        std::fs::set_permissions(
            dir.join("registered.tsv"),
            std::os::unix::fs::PermissionsExt::from_mode(0o600),
        )
        .unwrap();
        save(&dir, &initial, "みずから", "再登録", "").unwrap();
        cursor.refresh(&local, false);
        assert_eq!(type_keys(&local, "Mizukara "), "▼再登録");
        assert_eq!(type_keys(&local, " "), "▼水柄");
        assert_eq!(type_keys(&local, " "), "[みずから]");

        // Removing the log externally takes effect on IME restart.
        std::fs::remove_file(dir.join("registered.tsv")).unwrap();
        SAVED.take();
        let fresh = RefCell::new(Session::new(
            Engine::Skk,
            Dictionary::from_profile(&dir).unwrap(),
        ));
        Cursor::default().refresh(&fresh, false);
        assert_eq!(type_keys(&fresh, "Mizukara "), "[みずから]");
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn older_edits_cannot_revert_a_registration_in_another_client() {
        let dir = std::env::temp_dir().join(format!("tsugu-cross-skk-{}", std::process::id()));
        for finish in ["cancel", "fail", "save"] {
            SAVED.take();
            let initial = Dictionary::empty();
            let local = RefCell::new(Session::new(Engine::Skk, initial.clone()));
            let cursor = Cursor::default();
            assert_eq!(type_keys(&local, "KaKu描"), "[かk]描");
            // A second client registers while the first still has its old dictionary.
            save(&dir, &initial, "かk", "書", "き").unwrap();
            cursor.refresh(&local, true);
            if finish == "cancel" {
                local.borrow_mut().handle(Key::Escape);
                local.borrow_mut().flush();
                assert!(local.borrow_mut().take_registration().is_none());
            } else {
                assert_eq!(local.borrow_mut().handle(Key::Enter).commit, "描く");
                let (key, word, ending) =
                    local.borrow_mut().take_registration_with_okuri().unwrap();
                if finish == "save" {
                    save(&dir, &initial, &key, &word, &ending).unwrap();
                } else {
                    cursor.rollback(&local, &initial);
                }
            }
            cursor.refresh(&local, false);
            let replay = RefCell::new(Session::new(
                Engine::Skk,
                Dictionary::empty().with_overlays(&dir),
            ));
            for client in [&local, &replay] {
                assert_eq!(type_keys(client, "KaKi"), "▼書き");
                client.borrow_mut().flush();
                let expected = if finish == "save" {
                    "▼描く"
                } else {
                    "▼書く"
                };
                assert_eq!(type_keys(client, "KaKu"), expected);
            }
            std::fs::remove_dir_all(&dir).unwrap();
        }
    }
}
