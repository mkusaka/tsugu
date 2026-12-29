//! Per-user installation. No sudo and no shell interpolation of paths.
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

fn bundle() -> Result<PathBuf> {
    let cargo = env::var_os("CARGO").unwrap_or_else(|| "cargo".into());
    let out = PathBuf::from("target/bundle");
    run(Command::new(cargo).args([
        "build",
        "--locked",
        "--release",
        "--bin",
        "tsugu-ime",
        "--bin",
        "tsugud",
        "--target-dir",
        "target/bundle",
    ]))?;
    let app = out.join(APP);
    remove_bundle(&app)?;
    let contents = app.join("Contents");
    fs::create_dir_all(contents.join("MacOS"))?;
    fs::create_dir_all(contents.join("Resources"))?;
    fs::write(contents.join("Info.plist"), INFO)?;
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

fn verify(app: &Path) -> Result {
    run(Command::new("plutil")
        .arg("-lint")
        .arg(app.join("Contents/Info.plist"))
        .stdout(std::process::Stdio::null()))?;
    run(Command::new("codesign")
        .args(["--verify", "--strict", "--deep"])
        .arg(app))
}

fn check_bundle(path: &Path) -> Result<bool> {
    if !path.try_exists()? {
        return Ok(false);
    }
    if path.is_symlink()
        || !fs::read_to_string(path.join("Contents/Info.plist"))?
            .contains(&format!("<string>{IDENTIFIER}</string>"))
    {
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

fn daemon_plist(app: &Path) -> Result<String> {
    let binary = app.join("Contents/MacOS/tsugud");
    let escaped = binary
        .to_str()
        .ok_or_else(|| io::Error::other("Invalid path encoding"))?
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;");
    Ok(format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<plist version="1.0"><dict>
<key>Label</key><string>{DAEMON}</string>
<key>ProgramArguments</key><array><string>{escaped}</string></array>
<key>KeepAlive</key><true/>
<key>ThrottleInterval</key><integer>10</integer>
<key>Umask</key><integer>63</integer>
</dict></plist>"#
    ))
}

fn manage_daemon(app: &Path, enable: bool) -> Result {
    let agents = home()?.join("Library/LaunchAgents");
    let plist = agents.join(format!("{DAEMON}.plist"));
    let user = Command::new("id").arg("-u").output()?;
    if !user.status.success() {
        return Err(io::Error::other("Could not identify login session"));
    }
    let domain = format!("gui/{}", String::from_utf8_lossy(&user.stdout).trim());
    let service = format!("{domain}/{DAEMON}");
    if Command::new("launchctl")
        .args(["print", &service])
        .output()?
        .status
        .success()
    {
        run(Command::new("launchctl").args(["bootout", &service]))?;
    }
    if plist.is_symlink() {
        return Err(io::Error::other("Unexpected launch agent symlink"));
    }
    if enable {
        fs::create_dir_all(&agents)?;
        fs::write(&plist, daemon_plist(app)?)?;
        run(Command::new("launchctl")
            .args(["bootstrap", &domain])
            .arg(&plist))?;
    } else if plist.try_exists()? {
        fs::remove_file(plist)?;
    }
    Ok(())
}

fn main() -> Result {
    let command = env::args().nth(1).unwrap_or_default();
    if !cfg!(target_os = "macos") {
        return Err(io::Error::other("Requires macOS"));
    }
    env::set_current_dir(Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap())?;
    let dir = home()?.join("Library/Input Methods");
    let app = dir.join(APP);
    let backup = dir.join(".Tsugu.previous");
    let stage = dir.join(".Tsugu.staging.app");
    match command.as_str() {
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
            replace(&stage, &app, &backup)?;
        }
        "rollback" => {
            verify(&backup)?;
            remove_bundle(&stage)?;
            replace(&backup, &app, &stage)?;
            if stage.try_exists()? {
                fs::rename(&stage, &backup)?;
            }
        }
        "uninstall" => {
            manage_daemon(&app, false)?;
            for path in [&app, &backup, &stage] {
                remove_bundle(path)?;
            }
            return Ok(());
        }
        "doctor" => return verify(&app),
        _ => {
            return Err(io::Error::other(
                "Expected bundle, install, upgrade, rollback, doctor or uninstall",
            ))
        }
    }
    run(Command::new(app.join("Contents/MacOS/tsugu-ime")).arg("--register"))?;
    manage_daemon(&app, true)?;
    println!(
        "Enable Tsugu in Keyboard settings. Log out and back in if the input source list is stale."
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn metadata_matches_server() {
        assert!(INFO.contains(&format!("{IDENTIFIER}_Connection")));
        assert!(INFO.contains("<string>TsuguInputController</string>"));
        assert_eq!(icon().len(), 822);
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
        create(&stage, "two")?;
        replace(&stage, &live, &backup)?;
        assert_eq!(fs::read_to_string(live.join("version"))?, "two");
        replace(&backup, &live, &stage)?;
        assert_eq!(fs::read_to_string(live.join("version"))?, "one");
        assert!(replace(&backup, &live, &stage).is_err());
        fs::write(live.join("Contents/Info.plist"), "unrelated")?;
        assert!(remove_bundle(&live).is_err());
        assert!(live.exists());
        fs::remove_dir_all(base)
    }
}
