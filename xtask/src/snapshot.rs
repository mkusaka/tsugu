//! Private, versioned snapshots. Never copy a live SQLite file or daemon socket.
use super::{home, manage_daemon, read_agent, Result, DAEMON};
use rusqlite::{Connection, OpenFlags};
use std::{
    fs, io,
    os::unix::fs::{DirBuilderExt, PermissionsExt},
    path::Path,
};

const FILES: &[&str] = &[
    "history.db",
    "registered.tsv",
    "dictionary.bin",
    "dictionary.skk",
    "dictionary.tsv",
    "completion.allow",
    "conversion.allow",
    "conversion-context.allow",
    "generation.allow",
    "precompute.allow",
    "input-profiles.tsv",
    "literal-words.txt",
    "reconversion.allow",
    "learning.allow",
    "ghost.allow",
];
const VERSION: &str = "tsugu-1\n";

fn private(dir: &Path) -> Result {
    if !dir.try_exists()? {
        fs::DirBuilder::new().mode(0o700).create(dir)?;
    }
    if dir.is_symlink() || !dir.is_dir() || dir.metadata()?.permissions().mode() & 0o077 != 0 {
        return Err(io::Error::other("Private directory required"));
    }
    Ok(())
}

fn regular(path: &Path) -> Result<bool> {
    if path.is_symlink() || (path.try_exists()? && !path.is_file()) {
        return Err(io::Error::other("Expected regular data file"));
    }
    path.try_exists()
}

fn check(db: &Path) -> Result<Connection> {
    let conn = Connection::open_with_flags(db, OpenFlags::SQLITE_OPEN_READ_ONLY)
        .map_err(io::Error::other)?;
    let result: String = conn
        .query_row("PRAGMA quick_check", [], |row| row.get(0))
        .map_err(io::Error::other)?;
    if result != "ok" {
        return Err(io::Error::other("History check failed"));
    }
    conn.prepare("SELECT scope,lang,key,value,hits FROM memory LIMIT 0")
        .map_err(io::Error::other)?;
    Ok(conn)
}

fn backup(data: &Path, dest: &Path) -> Result {
    if dest.try_exists()? || dest.is_symlink() {
        return Err(io::Error::other("Snapshot already exists"));
    }
    let stage = dest.with_extension(format!("{}.pending", std::process::id()));
    fs::DirBuilder::new().mode(0o700).create(&stage)?;
    let create = || -> Result {
        for name in FILES {
            let source = data.join(name);
            if !regular(&source)? {
                continue;
            }
            let target = stage.join(name);
            if *name == "history.db" {
                let db = check(&source)?;
                db.execute(
                    "VACUUM INTO ?1",
                    [target.to_str().ok_or(io::ErrorKind::InvalidInput)?],
                )
                .map_err(io::Error::other)?;
                check(&target)?;
            } else {
                fs::copy(source, &target)?;
            }
            fs::set_permissions(target, fs::Permissions::from_mode(0o600))?;
        }
        fs::write(stage.join("format"), VERSION)?;
        fs::rename(&stage, dest)
    };
    let result = create();
    if result.is_err() {
        let _ = fs::remove_dir_all(stage);
    }
    result
}

fn verify(snapshot: &Path) -> Result {
    if !snapshot.try_exists()? {
        return Err(io::Error::other("Snapshot missing"));
    }
    private(snapshot)?;
    if !regular(&snapshot.join("format"))?
        || fs::read_to_string(snapshot.join("format"))? != VERSION
    {
        return Err(io::Error::other("Unsupported snapshot format"));
    }
    for name in FILES {
        let path = snapshot.join(name);
        if regular(&path)? && *name == "history.db" {
            check(&path)?;
        }
    }
    Ok(())
}

fn install(snapshot: &Path, data: &Path) -> Result {
    for name in FILES {
        let file = data.join(name);
        let from = snapshot.join(name);
        let exists = regular(&file)?;
        if regular(&from)? {
            let temp = data.join(format!(".restore-{}-{name}", std::process::id()));
            let mut output = fs::File::create_new(&temp)?;
            output.set_permissions(fs::Permissions::from_mode(0o600))?;
            io::copy(&mut fs::File::open(from)?, &mut output)?;
            output.sync_all()?;
            fs::rename(temp, file)?;
        } else if exists {
            fs::remove_file(file)?;
        }
    }
    Ok(())
}

fn restore(snapshot: &Path, data: &Path, rescue: &Path) -> Result {
    let lock = data.join("daemon.lock");
    regular(&lock)?;
    let guard = fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(lock)?;
    guard.try_lock()?;
    for ext in ["wal", "shm", "journal"] {
        if data.join(format!("history.db-{ext}")).try_exists()? {
            return Err(io::Error::other(
                "Close all database writers and checkpoint history first",
            ));
        }
    }
    verify(snapshot)?;
    backup(data, rescue)?;
    if let Err(error) = install(snapshot, data) {
        install(rescue, data)?;
        return Err(error);
    }
    Ok(())
}

pub fn run(name: &str, restore_mode: bool) -> Result {
    if name.is_empty()
        || name.len() > 60
        || !name
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || c == b'-' || c == b'_')
    {
        return Err(io::Error::other(
            "Specify a short snapshot name using letters, digits, dash or underscore",
        ));
    }
    let data = home()?.join(".tsugu");
    let root = home()?.join(".tsugu-backups");
    private(&data)?;
    private(&root)?;
    let snapshot = root.join(name);
    if !restore_mode {
        return backup(&data, &snapshot);
    }
    verify(&snapshot)?;
    let plist = home()?
        .join("Library/LaunchAgents")
        .join(format!("{DAEMON}.plist"));
    let previous = read_agent(&plist)?;
    if previous.is_some() {
        manage_daemon(&plist, None)?;
    }
    let rescue = format!("before-restore-{}", std::process::id());
    let result = restore(&snapshot, &data, &root.join(&rescue));
    if let Some(contents) = previous {
        manage_daemon(&plist, Some(&contents))?;
    }
    result?;
    println!("Previous state saved as {rescue}. Restart the IME to reload dictionaries.");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn snapshot_restore_and_refusal_paths() -> Result {
        let root = std::env::temp_dir().join(format!("tsugu-snapshot-{}", std::process::id()));
        private(&root)?;
        let data = root.join("state");
        private(&data)?;
        let snapshot = root.join("first");
        let rescue = root.join("second");
        let history = data.join("history.db");
        let db = Connection::open(&history).unwrap();
        db.execute_batch("CREATE TABLE memory(scope,lang,key,value,hits); INSERT INTO memory VALUES ('a','b','c','d',1);").unwrap();
        fs::write(data.join("registered.tsv"), "old")?;
        fs::write(data.join("unmanaged"), "keep")?;
        fs::write(data.join("literal-words.txt"), "main")?;
        backup(&data, &snapshot)?;
        fs::remove_file(data.join("literal-words.txt"))?;
        assert!(backup(&data, &snapshot).is_err());
        assert!(!snapshot.join("unmanaged").exists());
        db.execute("DELETE FROM memory", []).unwrap();
        drop(db);
        fs::write(data.join("registered.tsv"), "new")?;
        let lock = fs::File::create(data.join("daemon.lock"))?;
        lock.try_lock()?;
        assert!(restore(&snapshot, &data, &rescue).is_err());
        drop(lock);
        restore(&snapshot, &data, &rescue)?;
        assert_eq!(fs::read_to_string(data.join("literal-words.txt"))?, "main");
        assert_eq!(fs::read_to_string(data.join("registered.tsv"))?, "old");
        assert_eq!(fs::read_to_string(rescue.join("registered.tsv"))?, "new");
        assert_eq!(fs::read_to_string(data.join("unmanaged"))?, "keep");
        let n: i64 = check(&history)?
            .query_row("SELECT COUNT(*) FROM memory", [], |r| r.get(0))
            .unwrap();
        assert_eq!(n, 1);
        fs::write(snapshot.join("history.db"), "broken")?;
        assert!(verify(&snapshot).is_err());
        assert!(run("../escape", false).is_err());
        fs::remove_dir_all(root)
    }
}
