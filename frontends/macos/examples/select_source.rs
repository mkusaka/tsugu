//! Hosted macOS test helper. Never register a bundle or print source metadata.
//! Register the verified fixture first. Use --textedit or --run COMMAND [args].
use std::process::ExitCode;

fn hosted() -> bool {
    [
        ("CI", "true"),
        ("GITHUB_ACTIONS", "true"),
        ("RUNNER_ENVIRONMENT", "github-hosted"),
        ("RUNNER_OS", "macOS"),
    ]
    .iter()
    .all(|(k, v)| std::env::var(k).as_deref() == Ok(*v))
}

fn main() -> ExitCode {
    if !hosted() {
        eprintln!("Requires an isolated GitHub-hosted macOS job.");
        return ExitCode::FAILURE;
    }
    #[cfg(target_os = "macos")]
    match native::run() {
        Ok(()) => return ExitCode::SUCCESS,
        Err(reason) => eprintln!("TIS trial incomplete. {reason}"),
    }
    ExitCode::FAILURE
}

#[cfg(target_os = "macos")]
mod native {
    use objc2_foundation::NSString;
    use std::ffi::c_void;
    use std::process::{Command, Stdio};
    use std::time::{Duration, Instant};

    const ID: &str = "org.tsugu.inputmethod.Tsugu";
    type Ref = *const c_void;
    type Result<T> = std::result::Result<T, &'static str>;

    #[link(name = "Carbon", kind = "framework")]
    extern "C" {
        static kTISPropertyInputSourceID: Ref;
        static kTISPropertyBundleID: Ref;
        static kTISPropertyInputSourceIsEnabled: Ref;
        fn TISCreateInputSourceList(filter: Ref, all: u8) -> Ref;
        fn TISCopyCurrentKeyboardInputSource() -> Ref;
        fn TISGetInputSourceProperty(source: Ref, key: Ref) -> Ref;
        fn TISEnableInputSource(source: Ref) -> i32;
        fn TISDisableInputSource(source: Ref) -> i32;
        fn TISSelectInputSource(source: Ref) -> i32;
    }

    #[link(name = "CoreFoundation", kind = "framework")]
    extern "C" {
        static kCFRunLoopDefaultMode: Ref;
        fn CFRunLoopRunInMode(mode: Ref, seconds: f64, return_after_source: u8) -> i32;
        fn CFArrayGetCount(array: Ref) -> isize;
        fn CFArrayGetValueAtIndex(array: Ref, i: isize) -> Ref;
        fn CFBooleanGetValue(value: Ref) -> u8;
        fn CFEqual(a: Ref, b: Ref) -> u8;
        fn CFRetain(value: Ref) -> Ref;
        fn CFRelease(value: Ref);
    }

    // The owning handles below come only from Copy, Create or Retain.
    struct Owned(Ref);
    impl Drop for Owned {
        fn drop(&mut self) {
            // SAFETY: each handle owns exactly one reference.
            unsafe { CFRelease(self.0) }
        }
    }

    fn current() -> Option<Owned> {
        // SAFETY: called on the main thread in the hosted login session.
        let source = unsafe { TISCopyCurrentKeyboardInputSource() };
        (!source.is_null()).then_some(source).map(Owned)
    }

    fn equal(a: Ref, b: Ref) -> bool {
        // SAFETY: callers pass live CoreFoundation properties or NSStrings.
        !a.is_null() && !b.is_null() && unsafe { CFEqual(a, b) != 0 }
    }

    fn matches(source: Ref, id: &NSString) -> bool {
        let expected = (id as *const NSString).cast();
        // SAFETY: both TIS properties are borrowed CFStrings. NSString is
        // toll-free bridged, and the owning source stays alive for both reads.
        unsafe {
            equal(
                TISGetInputSourceProperty(source, kTISPropertyInputSourceID),
                expected,
            ) && equal(
                TISGetInputSourceProperty(source, kTISPropertyBundleID),
                expected,
            )
        }
    }

    fn enabled(source: &Owned) -> Result<bool> {
        // SAFETY: this property is a borrowed CFBoolean.
        unsafe {
            let value = TISGetInputSourceProperty(source.0, kTISPropertyInputSourceIsEnabled);
            if value.is_null() {
                return Err("Cannot inspect enabled state.");
            }
            Ok(CFBooleanGetValue(value) != 0)
        }
    }

    fn pause() {
        // SAFETY: pump source notifications briefly on the main thread.
        unsafe {
            CFRunLoopRunInMode(kCFRunLoopDefaultMode, 0.05, 0);
        }
    }

    fn lookup(id: &NSString) -> Result<Owned> {
        let end = Instant::now() + Duration::from_secs(8);
        let mut listed = false;
        loop {
            // SAFETY: no filter, include disabled sources. Array elements are
            // borrowed and the single exact match is retained before release.
            unsafe {
                let raw = TISCreateInputSourceList(std::ptr::null(), 1);
                if raw.is_null() {
                    return Err("Source listing failed.");
                }
                let list = Owned(raw);
                if !listed {
                    println!("TIS listing succeeded.");
                    listed = true;
                }
                let mut result = None;
                for index in 0..CFArrayGetCount(list.0) {
                    let item = CFArrayGetValueAtIndex(list.0, index);
                    if !item.is_null() && matches(item, id) {
                        if result.is_some() {
                            return Err("Ambiguous Tsugu registration.");
                        }
                        result = Some(Owned(CFRetain(item)));
                    }
                }
                if let Some(found) = result {
                    println!("TIS source registered.");
                    return Ok(found);
                }
            }
            if Instant::now() >= end {
                return Err("No exact Tsugu registration found.");
            }
            pause();
        }
    }

    fn select(source: &Owned, expected: Option<&NSString>) -> Result<()> {
        // SAFETY: both candidate and original source handles are retained.
        if unsafe { TISSelectInputSource(source.0) } != 0 {
            return Err("Keyboard selection failed.");
        }
        let end = Instant::now() + Duration::from_secs(5);
        while Instant::now() < end {
            pause();
            if let Some(active) = current() {
                // SAFETY: property values remain valid during comparison.
                let same = unsafe {
                    equal(
                        TISGetInputSourceProperty(source.0, kTISPropertyInputSourceID),
                        TISGetInputSourceProperty(active.0, kTISPropertyInputSourceID),
                    )
                };
                if same && expected.is_none_or(|id| matches(active.0, id)) {
                    return Ok(());
                }
            }
        }
        Err("Keyboard selection could not be confirmed.")
    }

    fn command() -> Result<Command> {
        let mut args = std::env::args_os().skip(1);
        let mode = args.next().ok_or("Specify --textedit or --run COMMAND.")?;
        let mut cmd = if mode == "--textedit" && args.next().is_none() {
            let mut cmd = Command::new("/usr/bin/osascript");
            cmd.arg(concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/tests/textedit.applescript"
            ));
            cmd.stdout(Stdio::null());
            cmd
        } else if mode == "--run" {
            let mut cmd = Command::new(args.next().ok_or("Missing test command.")?);
            // Only a trusted CI test driver producing sanitized counters.
            cmd.args(args).stdout(Stdio::inherit());
            cmd
        } else {
            return Err("Expected --textedit or --run COMMAND.");
        };
        cmd.stdin(Stdio::null()).stderr(Stdio::null());
        Ok(cmd)
    }

    pub(super) fn run() -> Result<()> {
        let mut cmd = command()?;
        let id = NSString::from_str(ID);
        let previous = current().ok_or("Missing previous keyboard source.")?;
        if matches(previous.0, &id) {
            return Err("Expected a clean test login.");
        }
        let source = lookup(&id)?;
        let already_enabled = enabled(&source)?;
        // SAFETY: the target is retained and both of its identifiers matched.
        if !already_enabled && unsafe { TISEnableInputSource(source.0) } != 0 {
            return Err("Enabling Tsugu failed.");
        }
        // All fallible work after enabling must pass through restoration.
        let trial = (|| {
            if !enabled(&source)? {
                return Err("Cannot confirm Tsugu is enabled.");
            }
            println!("TIS source enabled.");
            select(&source, Some(&id))?;
            println!("TIS source selected.");
            let status = cmd.status().map_err(|_| "Test driver unavailable.")?;
            if !status.success() {
                return Err("Test driver failed.");
            }
            if !current().is_some_and(|active| matches(active.0, &id)) {
                return Err("Keyboard source changed during the trial.");
            }
            Ok(())
        })();
        select(&previous, None).map_err(|_| "Could not restore the previous keyboard.")?;
        println!("TIS previous source restored.");
        // SAFETY: never disable a previously enabled or still selected source.
        if !already_enabled && unsafe { TISDisableInputSource(source.0) } != 0 {
            return Err("Could not restore the enabled state.");
        }
        trial
    }
}
