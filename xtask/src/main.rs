//! Per-user installation. No sudo and no shell interpolation of paths.
mod assets;
mod snapshot;
use std::{
    env, fs, io,
    path::{Path, PathBuf},
    process::Command,
};

type Result<T = ()> = io::Result<T>;
const INFO: &str = include_str!("../../frontends/macos/resources/Info.plist");
const IDENTIFIER: &str = "org.tsugu.inputmethod.Tsugu";
const DAEMON: &str = "org.tsugu.tsugud";
const APP: &str = "Tsugu.app";

fn run(cmd: &mut Command) -> Result {
    if cmd.status()?.success() {
        Ok(())
    } else {
        Err(io::Error::other(format!(
            "{} failed",
            cmd.get_program().to_string_lossy()
        )))
    }
}

fn home() -> Result<PathBuf> {
    env::var_os("HOME")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .ok_or_else(|| io::Error::other("Missing absolute home directory"))
}

fn timeout_ms() -> Option<u64> {
    env::var("TSUGU_COMPLETION_MS")
        .ok()?
        .parse::<u64>()
        .ok()
        .map(|ms| ms.clamp(10, 10000))
}

fn backend() -> Result<Option<&'static str>> {
    match env::var("TSUGU_BACKEND").as_deref() {
        Ok("accelerate") => Ok(Some("accelerate")),
        Ok("metal") => Ok(Some("metal")),
        Ok("cpu") | Err(env::VarError::NotPresent) => Ok(None),
        _ => Err(io::Error::other("Expected cpu, accelerate or metal")),
    }
}
fn bundle() -> Result<PathBuf> {
    let cargo = env::var_os("CARGO").unwrap_or_else(|| "cargo".into());
    let out = PathBuf::from("target/bundle");
    // Separate feature resolution keeps the daemon's SQLite and parser dependencies out of the IME.
    for (package, bin) in [("tsugu-ime", "tsugu-ime"), ("tsugu-completion", "tsugud")] {
        let mut command = Command::new(&cargo);
        command.args([
            "build",
            "--locked",
            "--release",
            "-p",
            package,
            "--bin",
            bin,
            "--target-dir",
            "target/bundle",
        ]);
        if bin == "tsugu-ime" && env::var("TSUGU_HOSTED_KEY_DATA").as_deref() == Ok("1") {
            if env::var("TSUGU_HOSTED_PROBE").as_deref() != Ok("1")
                || env::var("RUNNER_ENVIRONMENT").as_deref() != Ok("github-hosted")
            {
                return Err(io::Error::other("Key-data trial requires the hosted probe"));
            }
            command.args(["--features", "hosted-key-data"]);
        }
        if bin == "tsugud" {
            if let Some(feature) = backend()? {
                command.args(["--features", feature]);
            }
        }
        run(&mut command)?;
    }
    let app = out.join(APP);
    remove_bundle(&app)?;
    let contents = app.join("Contents");
    fs::create_dir_all(contents.join("MacOS"))?;
    fs::create_dir_all(contents.join("Resources"))?;
    let info = timeout_ms().map_or_else(
        || INFO.to_owned(),
        |ms| {
            INFO.replace(
                "</dict>",
                &format!("<key>TsuguCompletionMS</key><string>{ms}</string></dict>"),
            )
        },
    );
    fs::write(contents.join("Info.plist"), info)?;
    for name in ["tsugu-ime", "tsugud"] {
        fs::copy(
            out.join("release").join(name),
            contents.join("MacOS").join(name),
        )?;
    }
    // A monochrome T with a short trailing stroke. sips reads BMP natively.
    let bmp = out.join("icon.bmp");
    fs::write(&bmp, icon())?;
    run(Command::new("sips")
        .args(["-s", "format", "png"])
        .arg(bmp)
        .arg("--out")
        .arg(contents.join("Resources/Tsugu.png"))
        .stdout(std::process::Stdio::null()))?;
    let signing = env::var_os("TSUGU_SIGN_IDENTITY").unwrap_or_else(|| "-".into());
    for path in [contents.join("MacOS/tsugud"), app.clone()] {
        run(Command::new("codesign")
            .args(["--force", "--sign"])
            .arg(&signing)
            .arg(path))?;
    }
    verify(&app)?;
    Ok(app)
}

fn icon() -> Vec<u8> {
    let mut data = vec![0_u8; 54 + 16 * 16 * 3];
    data[..2].copy_from_slice(b"BM");
    for (pos, n) in [
        (2, 822_u32),
        (10, 54),
        (14, 40),
        (18, 16),
        (22, 16),
        (26, 1 | (24 << 16)),
        (34, 768),
    ] {
        data[pos..pos + 4].copy_from_slice(&n.to_le_bytes());
    }
    for y in 0..16 {
        for x in 0..16 {
            let i = 54 + 3 * (y * 16 + x);
            if ((12..14).contains(&y) && (2..14).contains(&x))
                || ((2..12).contains(&y) && (7..9).contains(&x))
                || ((2..4).contains(&y) && (10..14).contains(&x))
            {
                data[i..i + 3].fill(255);
            }
        }
    }
    data
}

fn signature_matches(details: &[u8]) -> bool {
    // codesign writes display metadata to stderr, including private paths.
    // Only compare the exact identifier. Do not log or retain the output.
    let mut ids = details
        .split(|&b| b == b'\n')
        .filter_map(|line| line.strip_prefix(b"Identifier="));
    ids.next() == Some(IDENTIFIER.as_bytes()) && ids.next().is_none()
}

fn plist_matches(plist: &Path, key: &str, value: &str) -> Result<bool> {
    let field = Command::new("/usr/bin/plutil")
        .args(["-extract", key, "raw", "-o", "-"])
        .arg(plist)
        .output()?;
    Ok(field.status.success()
        && field.stdout.strip_suffix(b"\n").unwrap_or(&field.stdout) == value.as_bytes())
}

fn verify(app: &Path) -> Result {
    let contents = app.join("Contents");
    let plist = contents.join("Info.plist");
    if !check_bundle(app)?
        || !plist_matches(&plist, "CFBundleExecutable", "tsugu-ime")?
        || !plist_matches(&plist, "TISInputSourceID", IDENTIFIER)?
        || !plist_matches(
            &plist,
            "InputMethodServerControllerClass",
            "TsuguInputController",
        )?
    {
        return Err(io::Error::other("Unexpected Tsugu metadata"));
    }
    let bin = contents.join("MacOS");
    if bin.is_symlink()
        || ["tsugu-ime", "tsugud"].iter().any(|name| {
            let path = bin.join(name);
            path.is_symlink() || !path.is_file()
        })
    {
        return Err(io::Error::other("Missing or linked Tsugu executable"));
    }
    for path in [app.to_owned(), bin.join("tsugud")] {
        let status = Command::new("/usr/bin/codesign")
            .args(["--verify", "--strict", "--deep"])
            .arg(path)
            .output()?;
        if !status.status.success() {
            return Err(io::Error::other("Tsugu signature verification failed"));
        }
    }
    let display = Command::new("/usr/bin/codesign")
        .args(["--display", "--verbose=4"])
        .arg(app)
        .output()?;
    if !display.status.success() || !signature_matches(&display.stderr) {
        return Err(io::Error::other("Unexpected Tsugu signing identifier"));
    }
    Ok(())
}

fn check_bundle(path: &Path) -> Result<bool> {
    if !path.try_exists()? {
        return Ok(false);
    }
    let contents = path.join("Contents");
    let plist = contents.join("Info.plist");
    if path.is_symlink() || contents.is_symlink() || plist.is_symlink() || !plist.is_file() {
        return Err(io::Error::other(
            "Refusing to modify linked or missing bundle contents",
        ));
    }
    // A matching input source ID elsewhere in the plist does not identify
    // the bundle. On macOS always parse the actual CFBundleIdentifier key.
    let matches = if cfg!(target_os = "macos") {
        plist_matches(&plist, "CFBundleIdentifier", IDENTIFIER)?
    } else {
        // Portable filesystem tests use only the generated XML fixture.
        fs::read_to_string(&plist)?.contains(&format!(
            "<key>CFBundleIdentifier</key><string>{IDENTIFIER}</string>"
        ))
    };
    if !matches {
        return Err(io::Error::other("Refusing to modify unrelated bundle"));
    }
    Ok(true)
}

fn remove_bundle(path: &Path) -> Result {
    if check_bundle(path)? {
        fs::remove_dir_all(path)?;
    }
    Ok(())
}

// The staged and live bundles share a volume. A failed second rename restores the original.
fn replace(staged: &Path, live: &Path, backup: &Path) -> Result {
    if !check_bundle(staged)? {
        return Err(io::Error::other("Missing staged bundle"));
    }
    let existed = check_bundle(live)?;
    if existed {
        remove_bundle(backup)?;
        fs::rename(live, backup)?;
    }
    if let Err(error) = fs::rename(staged, live) {
        if existed {
            fs::rename(backup, live)?;
        }
        return Err(error);
    }
    Ok(())
}

fn xml_path(binary: &Path) -> Result<String> {
    Ok(binary
        .to_str()
        .ok_or_else(|| io::Error::other("Invalid path encoding"))?
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;"))
}
fn model_policy(lazy: Option<&str>, idle: Option<&str>) -> String {
    let mut variables = String::new();
    if lazy == Some("1") {
        variables.push_str("<key>TSUGU_LAZY_MODELS</key><string>1</string>");
    }
    if let Some(seconds) = idle.and_then(|s| s.parse::<u64>().ok()).filter(|n| *n > 0) {
        variables.push_str(&format!(
            "<key>TSUGU_IDLE_SECONDS</key><string>{seconds}</string>"
        ));
    }
    variables
}
fn daemon_plist(app: &Path) -> Result<String> {
    let escaped = xml_path(&app.join("Contents/MacOS/tsugud"))?;
    let mut variables = model_policy(
        env::var("TSUGU_LAZY_MODELS").ok().as_deref(),
        env::var("TSUGU_IDLE_SECONDS").ok().as_deref(),
    );
    if let Some(feature) = backend()? {
        variables.push_str(&format!(
            "<key>TSUGU_BACKEND</key><string>{feature}</string>"
        ));
    }
    if env::var("TSUGU_QUICK_RANK").as_deref() == Ok("1") {
        variables.push_str("<key>TSUGU_QUICK_RANK</key><string>1</string>");
    }
    if let Ok(cap) = env::var("TSUGU_PREPARE_MIB") {
        let value = cap
            .parse::<usize>()
            .ok()
            .filter(|&v| v <= 2048)
            .ok_or_else(|| {
                io::Error::other("Expected a matrix budget of 0 to 2048 MiB per model")
            })?;
        variables.push_str(&format!(
            "<key>TSUGU_PREPARE_MIB</key><string>{value}</string>"
        ));
    }
    if let Some(ms) = timeout_ms() {
        variables.push_str(&format!(
            "<key>TSUGU_COMPLETION_MS</key><string>{ms}</string>"
        ));
    }
    for key in ["TSUGU_KANA_MODEL", "TSUGU_MODEL"] {
        if let Some(path) = env::var_os(key) {
            let value = xml_path(&PathBuf::from(path).canonicalize()?)?;
            variables.push_str(&format!("<key>{key}</key><string>{value}</string>"));
        }
    }
    Ok(format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<plist version="1.0"><dict>
<key>Label</key><string>{DAEMON}</string>
<key>ProgramArguments</key><array><string>{escaped}</string></array>
<key>EnvironmentVariables</key><dict>{variables}</dict>
<key>KeepAlive</key><true/>
<key>ThrottleInterval</key><integer>10</integer>
<key>Umask</key><integer>63</integer>
</dict></plist>"#
    ))
}

fn read_agent(plist: &Path) -> Result<Option<String>> {
    if plist.is_symlink() {
        return Err(io::Error::other("Unexpected launch agent symlink"));
    }
    if !plist.try_exists()? {
        return Ok(None);
    }
    let contents = fs::read_to_string(plist)?;
    if !contents.contains(&format!("<string>{DAEMON}</string>")) {
        return Err(io::Error::other(
            "Refusing to replace unrelated launch agent",
        ));
    }
    Ok(Some(contents))
}

// A successful bootout can precede both removal of the service label
// and release of the daemon's advisory lock. Wait for both before trying
// bootstrap again, replacing the history database, or removing the app.
fn await_shutdown(
    lock: &Path,
    mut registered: impl FnMut() -> Result<bool>,
    timeout: std::time::Duration,
) -> Result {
    use std::time::{Duration, Instant};
    let start = Instant::now();
    loop {
        if !registered()? {
            match lock.symlink_metadata() {
                Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(()),
                Err(e) => return Err(e),
                Ok(meta) if !meta.is_file() => {
                    return Err(io::Error::other("Unexpected daemon lock"))
                }
                Ok(_) => {}
            }
            let file = fs::OpenOptions::new().append(true).open(lock)?;
            match file.try_lock() {
                Ok(()) => return Ok(()),
                Err(fs::TryLockError::Error(e)) => return Err(e),
                Err(fs::TryLockError::WouldBlock) => {}
            }
        }
        if start.elapsed() >= timeout {
            return Err(io::Error::new(
                io::ErrorKind::TimedOut,
                "Daemon did not stop",
            ));
        }
        std::thread::sleep(Duration::from_millis(50));
    }
}

fn manage_daemon(plist: &Path, contents: Option<&str>) -> Result {
    use std::io::Write;
    use std::os::unix::fs::OpenOptionsExt;
    read_agent(plist)?;
    let user = Command::new("id").arg("-u").output()?;
    if !user.status.success() {
        return Err(io::Error::other("Could not identify login session"));
    }
    let domain = format!("gui/{}", String::from_utf8_lossy(&user.stdout).trim());
    let service = format!("{domain}/{DAEMON}");
    let registered = || -> Result<bool> {
        Ok(Command::new("launchctl")
            .args(["print", &service])
            .output()?
            .status
            .success())
    };
    if registered()? {
        run(Command::new("launchctl").args(["bootout", &service]))?;
        await_shutdown(
            &home()?.join(".tsugu/daemon.lock"),
            registered,
            std::time::Duration::from_secs(30),
        )?;
    }
    if let Some(contents) = contents {
        fs::create_dir_all(plist.parent().unwrap())?;
        let temp = plist.with_extension(format!("{}.tmp", std::process::id()));
        let mut file = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&temp)?;
        file.write_all(contents.as_bytes())?;
        file.sync_all()?;
        fs::rename(&temp, plist)?;
        run(Command::new("launchctl")
            .args(["bootstrap", &domain])
            .arg(plist))?;
    } else if plist.try_exists()? {
        fs::remove_file(plist)?;
    }
    Ok(())
}

fn deploy(
    stage: &Path,
    app: &Path,
    backup: &Path,
    activate: impl FnOnce() -> Result,
    recover: impl FnOnce() -> Result,
) -> Result {
    let had_live = check_bundle(app)?;
    replace(stage, app, backup)?;
    if let Err(failure) = activate() {
        if had_live {
            replace(backup, app, stage)?;
            remove_bundle(stage)?;
        } else {
            remove_bundle(app)?;
        }
        recover()?;
        return Err(failure);
    }
    Ok(())
}

fn register(app: &Path) -> Result {
    run(Command::new(app.join("Contents/MacOS/tsugu-ime")).arg("--register"))
}

fn main() -> Result {
    let command = env::args().nth(1).unwrap_or_default();
    if command == "asset" {
        return assets::run(env::args().skip(2).collect());
    }
    if !cfg!(target_os = "macos") {
        return Err(io::Error::other("Requires macOS"));
    }
    env::set_current_dir(Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap())?;
    let dir = home()?.join("Library/Input Methods");
    let app = dir.join(APP);
    let backup = dir.join(".Tsugu.previous");
    let stage = dir.join(".Tsugu.staging.app");
    let plist = home()?
        .join("Library/LaunchAgents")
        .join(format!("{DAEMON}.plist"));
    match command.as_str() {
        "backup" | "restore" => {
            return snapshot::run(
                &env::args().nth(2).unwrap_or_default(),
                command == "restore",
            )
        }
        "bundle" => {
            bundle()?;
            return Ok(());
        }
        "install" | "upgrade" => {
            let built = bundle()?;
            fs::create_dir_all(&dir)?;
            remove_bundle(&stage)?;
            run(Command::new("ditto").arg(built).arg(&stage))?;
            verify(&stage)?;
        }
        "rollback" => {
            if !check_bundle(&backup)? {
                return Err(io::Error::other("No previous version"));
            }
            remove_bundle(&stage)?;
            run(Command::new("ditto").arg(&backup).arg(&stage))?;
            verify(&stage)?;
        }
        "uninstall" => {
            check_bundle(&app)?;
            manage_daemon(&plist, None)?;
            for path in [&app, &backup, &stage] {
                remove_bundle(path)?;
            }
            return Ok(());
        }
        "doctor" => return verify(&app),
        _ => {
            return Err(io::Error::other(
                "Expected bundle, install, upgrade, rollback, backup, restore, doctor or uninstall",
            ))
        }
    }
    let previous = read_agent(&plist)?;
    let next = daemon_plist(&app)?;
    deploy(
        &stage,
        &app,
        &backup,
        || {
            register(&app)?;
            manage_daemon(&plist, Some(&next))
        },
        || {
            if app.try_exists()? {
                register(&app)?;
            }
            manage_daemon(&plist, previous.as_deref())
        },
    )?;
    println!(
        "Enable Tsugu in Keyboard settings. Log out and back in if the input source list is stale."
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn shutdown_requires_service_removal_and_lock_release() -> Result {
        use std::time::Duration;
        let dir = env::temp_dir().join(format!("tsugu-shutdown-{}", std::process::id()));
        fs::create_dir(&dir)?;
        let path = dir.join("daemon.lock");
        let stopped = || Ok(false);
        await_shutdown(&path, stopped, Duration::ZERO)?;
        assert_eq!(
            await_shutdown(&path, || Ok(true), Duration::ZERO)
                .unwrap_err()
                .kind(),
            io::ErrorKind::TimedOut
        );
        let daemon = fs::File::create_new(&path)?;
        daemon.try_lock()?;
        assert_eq!(
            await_shutdown(&path, stopped, Duration::ZERO)
                .unwrap_err()
                .kind(),
            io::ErrorKind::TimedOut
        );
        let mut calls = 0;
        await_shutdown(
            &path,
            || {
                calls += 1;
                if calls == 3 {
                    daemon.unlock()?;
                }
                Ok(calls == 1)
            },
            Duration::from_secs(5),
        )?;
        assert_eq!(calls, 3);
        daemon.try_lock()?;
        drop(daemon);
        let link = dir.join("linked");
        std::os::unix::fs::symlink(&path, &link)?;
        assert!(await_shutdown(&link, stopped, Duration::ZERO).is_err());
        fs::remove_dir_all(dir)
    }

    #[test]
    fn require_one_exact_signing_identifier() {
        let id = format!("Identifier={IDENTIFIER}");
        assert!(signature_matches(
            format!("Format=app bundle\n{id}\n").as_bytes()
        ));
        for invalid in [
            "".to_owned(),
            format!("Team{id}"),
            format!("{id}.Other"),
            format!("{id}\n{id}"),
        ] {
            assert!(!signature_matches(invalid.as_bytes()));
        }
    }

    #[test]
    fn metadata_matches_server() {
        assert!(INFO.contains(&format!("{IDENTIFIER}_Connection")));
        assert!(INFO.contains("<string>TsuguInputController</string>"));
        assert_eq!(icon().len(), 822);
        assert!(model_policy(Some("1"), Some("45"))
            .contains("<key>TSUGU_IDLE_SECONDS</key><string>45</string>"));
        assert!(model_policy(Some("1"), None).contains("TSUGU_LAZY_MODELS"));
        assert!(model_policy(Some("0"), Some("<key>")).is_empty());
        assert!(model_policy(None, Some("0")).is_empty());
        let plist = daemon_plist(Path::new("A&B <Test>")).unwrap();
        assert!(plist.contains("A&amp;B &lt;Test&gt;/Contents/MacOS/tsugud"));
    }
    #[test]
    fn upgrade_and_rollback_preserve_unrelated_files() -> Result {
        let base = env::temp_dir().join(format!("tsugu-install-test-{}", std::process::id()));
        fs::create_dir(&base)?;
        let (live, backup, stage) = (base.join(APP), base.join("old"), base.join("new"));
        let create = |p: &Path, value: &str| -> Result {
            fs::create_dir_all(p.join("Contents"))?;
            fs::write(p.join("Contents/Info.plist"), INFO)?;
            fs::write(p.join("version"), value)
        };
        create(&stage, "one")?;
        replace(&stage, &live, &backup)?;
        create(&stage, "fault")?;
        let restored = std::cell::Cell::new(false);
        let failure = deploy(
            &stage,
            &live,
            &backup,
            || Err(io::Error::other("simulated launchd bootstrap error")),
            || {
                restored.set(true);
                Ok(())
            },
        );
        assert!(failure.is_err() && restored.get());
        assert_eq!(fs::read_to_string(live.join("version"))?, "one");
        let plist = base.join("agent.plist");
        fs::write(&plist, "unrelated")?;
        assert!(read_agent(&plist).is_err());
        fs::write(&plist, daemon_plist(&live)?)?;
        assert!(read_agent(&plist)?.is_some());
        create(&stage, "two")?;
        replace(&stage, &live, &backup)?;
        assert_eq!(fs::read_to_string(live.join("version"))?, "two");
        replace(&backup, &live, &stage)?;
        assert_eq!(fs::read_to_string(live.join("version"))?, "one");
        assert!(replace(&backup, &live, &stage).is_err());
        // A decoy bundle can still contain Tsugu's input source identifier.
        let decoy = INFO.replacen(IDENTIFIER, "org.tsugu.fixture.Other", 1);
        assert!(decoy.contains(IDENTIFIER));
        fs::write(live.join("Contents/Info.plist"), decoy)?;
        assert!(remove_bundle(&live).is_err());
        fs::write(live.join("Contents/Info.plist"), "unrelated")?;
        assert!(remove_bundle(&live).is_err());
        assert!(live.exists());
        fs::remove_dir_all(base)
    }
}
