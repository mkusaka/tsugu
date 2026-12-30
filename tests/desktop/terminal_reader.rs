//! One-use foreground PTY verifier for a synthetic fixture. Never log, echo,
//! store, interpret or execute the bytes from the terminal.
use std::fs::{self, File};
use std::io::{self, IsTerminal, Read, Write};
use std::os::unix::fs::MetadataExt;
use std::path::Path;
use std::time::{Duration, Instant};

fn foreground() -> bool {
    // SAFETY: inspect the controlling terminal of this process only.
    unsafe { libc::tcgetpgrp(0) == libc::getpgrp() }
}

struct Raw(libc::termios);

impl Raw {
    fn enter() -> io::Result<Self> {
        if !io::stdin().is_terminal() || !io::stdout().is_terminal() || !foreground() {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
        let mut original = std::mem::MaybeUninit::uninit();
        // SAFETY: stdin is the foreground terminal. Only use the result
        // after a successful read and change our own TTY for this scope.
        unsafe {
            if libc::tcgetattr(0, original.as_mut_ptr()) != 0 {
                return Err(io::Error::last_os_error());
            }
            let saved = original.assume_init();
            let mut raw = saved;
            libc::cfmakeraw(&mut raw);
            raw.c_cc[libc::VMIN] = 0;
            raw.c_cc[libc::VTIME] = 1;
            if libc::tcsetattr(0, libc::TCSAFLUSH, &raw) != 0 {
                return Err(io::Error::last_os_error());
            }
            Ok(Self(saved))
        }
    }
}

impl Drop for Raw {
    fn drop(&mut self) {
        if foreground() {
            // SAFETY: restore the attributes received for this open descriptor.
            unsafe { libc::tcsetattr(0, libc::TCSAFLUSH, &self.0) };
        }
    }
}

fn main() -> io::Result<()> {
    let path = std::env::current_exe()?;
    let root = path.parent().ok_or(io::ErrorKind::InvalidInput)?;
    let name = root
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or_default();
    let token = name.strip_prefix("TsuguTrial").unwrap_or_default();
    let meta = root.symlink_metadata()?;
    if token.len() != 12
        || !token.bytes().all(|c| c.is_ascii_hexdigit())
        || meta.mode() & 0o077 != 0
        || !meta.is_dir()
        || path != root.join(format!("{name}.command"))
    {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    std::env::set_current_dir(root)?;
    let mode = fs::read_to_string("mode")?;
    let (keys, expected) = match mode.as_str() {
        "digit" => (1, "7"),
        "conversion" => (10, "日本語"),
        _ => return Err(io::ErrorKind::InvalidInput.into()),
    };
    let _raw = Raw::enter()?;
    print!("\x1b]0;{name}\x07\r\nReader-{name}\r\n");
    io::stdout().flush()?;
    File::create_new("ready")?;
    let mut received = 0usize;
    let mut key = 0;
    let mut valid = true;
    let started = Instant::now();
    let mut buf = [0u8; 64];
    let mut stopping = false;
    // Even on mismatched bytes, never hand input back to the shell while
    // XCTest might be running. The driver times out well before this limit.
    while started.elapsed() < Duration::from_secs(180) && foreground() {
        let n = io::stdin().read(&mut buf)?;
        if n > 0 {
            let end = received.saturating_add(n);
            valid &= expected.as_bytes().get(received..end) == Some(&buf[..n]);
            received = end;
        }
        // Drain a full VTIME interval after observing stop. Never acknowledge
        // another key while stopping, or accept a prefix of delayed output.
        if stopping && n == 0 {
            if valid && received == expected.len() && key == keys {
                File::create_new("verified")?;
            }
            break;
        }
        if stopping || Path::new("stop").exists() {
            stopping = true;
            continue;
        }
        if key < keys && Path::new(&format!("request-{key}")).exists() && foreground() {
            File::create_new(format!("ack-{key}"))?;
            key += 1;
        }
    }
    drop(_raw);
    File::create_new("stopped")?;
    Ok(())
}
