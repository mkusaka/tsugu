//! Offline asset store. Only a verified, parseable candidate can replace the live file.
use super::{home, Result};
use std::{
    env, fs, io,
    os::unix::fs::{DirBuilderExt, OpenOptionsExt, PermissionsExt},
    path::Path,
    process::Command,
};

fn invalid() -> io::Error {
    io::Error::other("Invalid asset path, version or metadata")
}
fn private(dir: &Path) -> Result {
    if !dir.try_exists()? {
        fs::DirBuilder::new().mode(0o700).create(dir)?;
    }
    if dir.is_symlink() || !dir.is_dir() || dir.metadata()?.permissions().mode() & 0o077 != 0 {
        return Err(invalid());
    }
    Ok(())
}
fn file(path: &Path) -> Result {
    if !path.symlink_metadata()?.is_file() {
        return Err(invalid());
    }
    Ok(())
}
fn version(name: &str) -> Result {
    if name.is_empty()
        || name.len() > 80
        || name.starts_with('.')
        || !name
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_' | b'.'))
    {
        return Err(invalid());
    }
    Ok(())
}
fn digest(path: &Path) -> Result<String> {
    file(path)?;
    let output = Command::new("shasum")
        .args(["-a", "256"])
        .stdin(fs::File::open(path)?)
        .output()?;
    if !output.status.success() {
        return Err(io::Error::other("SHA-256 calculation failed"));
    }
    let text = String::from_utf8(output.stdout).map_err(|_| invalid())?;
    let value = text.split_whitespace().next().ok_or_else(invalid)?;
    check_hash(value)?;
    Ok(value.to_owned())
}
fn check_hash(s: &str) -> Result {
    if s.len() == 64 && s.bytes().all(|c| c.is_ascii_hexdigit()) {
        Ok(())
    } else {
        Err(invalid())
    }
}

fn copy_verified(source: &Path, target: &Path, expected: &str) -> Result {
    check_hash(expected)?;
    file(source)?;
    let mut input = fs::File::open(source)?;
    let mut output = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(target)?;
    io::copy(&mut input, &mut output)?;
    output.sync_all()?;
    if !digest(target)?.eq_ignore_ascii_case(expected) {
        return Err(io::Error::other("Asset SHA-256 mismatch"));
    }
    Ok(())
}

fn import(store: &Path, name: &str, source: &Path, hash: &str) -> Result {
    version(name)?;
    let dest = store.join(name);
    if dest.try_exists()? || dest.is_symlink() {
        return Err(io::Error::other("Version already exists"));
    }
    let stage = store.join(format!(".pending-{}", std::process::id()));
    fs::DirBuilder::new().mode(0o700).create(&stage)?;
    let save = || -> Result {
        copy_verified(source, &stage.join("payload"), hash)?;
        fs::write(
            stage.join("manifest"),
            format!("TSUGU1\n{name}\n{}\n", hash.to_lowercase()),
        )?;
        fs::rename(&stage, dest)
    };
    let result = save();
    if result.is_err() {
        let _ = fs::remove_dir_all(stage);
    }
    result
}

fn manifest(store: &Path, name: &str) -> Result<String> {
    version(name)?;
    let entry = store.join(name);
    if !entry.symlink_metadata()?.is_dir() {
        return Err(invalid());
    }
    let path = entry.join("manifest");
    file(&path)?;
    if path.metadata()?.len() > 256 {
        return Err(invalid());
    }
    let data = fs::read_to_string(path)?;
    let mut rows = data.lines();
    if rows.next() != Some("TSUGU1") || rows.next() != Some(name) {
        return Err(invalid());
    }
    let hash = rows.next().ok_or_else(invalid)?;
    check_hash(hash)?;
    if rows.next().is_some() {
        return Err(invalid());
    }
    Ok(hash.to_owned())
}
fn verify(store: &Path, name: &str) -> Result {
    let expected = manifest(store, name)?;
    if digest(&store.join(name).join("payload"))? != expected {
        return Err(io::Error::other("Stored asset changed"));
    }
    Ok(())
}
fn activate(store: &Path, name: &str, live: &Path, kind: &str) -> Result {
    let expected = manifest(store, name)?;
    let stage = store.join(format!(".switch-{}", std::process::id()));
    if stage.try_exists()? || stage.is_symlink() || live.is_symlink() {
        return Err(invalid());
    }
    let apply = || -> Result {
        copy_verified(&store.join(name).join("payload"), &stage, &expected)?;
        if kind == "dictionary" {
            tsugu_input::Dictionary::open(&stage)?;
        } else {
            tsugu_inference::Model::load(&stage)
                .map_err(|_| io::Error::other("Unsupported model"))?;
        }
        if live.try_exists()? {
            let old = digest(live)?;
            if old == expected {
                return Ok(());
            }
            let prior = format!("previous-{old}");
            if store.join(&prior).try_exists()? {
                verify(store, &prior)?;
            } else {
                import(store, &prior, live, &old)?;
            }
        }
        fs::rename(&stage, live)
    };
    let result = apply();
    if stage.exists() {
        let _ = fs::remove_file(stage);
    }
    result
}

pub fn run(args: Vec<String>) -> Result {
    let usage = || {
        io::Error::other("Expected asset import KIND VERSION FILE SHA256, asset verify|activate KIND VERSION or asset list KIND")
    };
    let kind = args.get(1).ok_or_else(usage)?;
    let base = env::var_os("TSUGU_HOME")
        .map(std::path::PathBuf::from)
        .unwrap_or(home()?.join(".tsugu"));
    let live = base.join(match kind.as_str() {
        "model" => "model.gguf",
        "kana" => "kana.gguf",
        "dictionary" => "dictionary.bin",
        _ => return Err(usage()),
    });
    let root = base.join("assets");
    let store = root.join(kind);
    for dir in [&base, &root, &store] {
        private(dir)?;
    }
    let lock_path = root.join("versions.lock");
    if lock_path.is_symlink() {
        return Err(invalid());
    }
    let lock = fs::OpenOptions::new()
        .create(true)
        .append(true)
        .mode(0o600)
        .open(lock_path)?;
    lock.try_lock()?;
    match args.as_slice() {
        [cmd, _, name, path, hash] if cmd == "import" => {
            import(&store, name, Path::new(path), hash)
        }
        [cmd, _, name] if cmd == "verify" => verify(&store, name),
        [cmd, _, name] if cmd == "activate" => activate(&store, name, &live, kind),
        [cmd, _] if cmd == "list" => {
            let current = if live.try_exists()? {
                Some(digest(&live)?)
            } else {
                None
            };
            for entry in fs::read_dir(&store)? {
                let name = entry?.file_name();
                let Some(name) = name.to_str() else {
                    continue;
                };
                if name.starts_with('.') {
                    continue;
                }
                let hash = manifest(&store, name)?;
                let mark = if current.as_ref() == Some(&hash) {
                    "*"
                } else {
                    " "
                };
                println!("{mark} {name} {hash}");
            }
            Ok(())
        }
        _ => Err(usage()),
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn atomic_switch_refuses_damaged_or_unparseable_assets() -> Result {
        let root = env::temp_dir().join(format!("tsugu-assets-{}", std::process::id()));
        private(&root)?;
        let store = root.join("versions");
        private(&store)?;
        let live = root.join("dictionary.bin");
        let source = root.join("fixture");
        tsugu_input::Dictionary::default().write_to(fs::File::create(&source)?)?;
        let hash = digest(&source)?;
        assert!(import(&store, "../escape", &source, &hash).is_err());
        assert!(import(&store, "bad", &source, &"0".repeat(64)).is_err());
        import(&store, "one", &source, &hash)?;
        assert!(import(&store, "one", &source, &hash).is_err());
        activate(&store, "one", &live, "dictionary")?;
        fs::write(&source, "invalid")?;
        import(&store, "two", &source, &digest(&source)?)?;
        assert!(activate(&store, "two", &live, "dictionary").is_err());
        assert_eq!(digest(&live)?, hash);
        let mut dict = tsugu_input::Dictionary::default();
        dict.insert("つぐ", "継ぐ", 0);
        dict.write_to(fs::File::create(&source)?)?;
        import(&store, "three", &source, &digest(&source)?)?;
        activate(&store, "three", &live, "dictionary")?;
        verify(&store, &format!("previous-{hash}"))?;
        assert_ne!(digest(&live)?, hash);
        fs::write(store.join("one/payload"), "tampered")?;
        assert!(verify(&store, "one").is_err());
        assert!(activate(&store, "one", &live, "dictionary").is_err());
        assert_eq!(digest(&live)?, digest(&source)?);
        fs::remove_dir_all(root)
    }
}
