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
        static kTISPropertyInputSourceIsSelectCapable: Ref;
        static kTISPropertyInputSourceIsEnableCapable: Ref;
        static kTISPropertyInputSourceType: Ref;
        static kTISTypeKeyboardInputMethodWithoutModes: Ref;
        static kTISTypeKeyboardInputMethodModeEnabled: Ref;
        static kTISTypeKeyboardInputMode: Ref;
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

    fn identity(source: Ref, id: &NSString) -> (bool, bool) {
        let expected = (id as *const NSString).cast();
        // SAFETY: both TIS properties are borrowed CFStrings. NSString is
        // toll-free bridged, and the owning source stays alive for both reads.
        unsafe {
            (
                equal(
                    TISGetInputSourceProperty(source, kTISPropertyInputSourceID),
                    expected,
                ),
                equal(
                    TISGetInputSourceProperty(source, kTISPropertyBundleID),
                    expected,
                ),
            )
        }
    }

    fn matches(source: Ref, id: &NSString) -> bool {
        identity(source, id) == (true, true)
    }

    #[derive(Default, Debug, PartialEq, Eq)]
    struct Counts {
        source_id: usize,
        bundle_id: usize,
        exact: usize,
        selectable: usize,
        enable_capable: usize,
        enabled_flag: usize,
        single_method: usize,
        parent_method: usize,
        child_mode: usize,
    }

    impl Counts {
        // Only inspect type and capabilities of entries matching a known
        // Tsugu ID. Never print identifiers or count unrelated keyboards.
        fn observe(&mut self, item: Ref, id: &NSString) -> bool {
            let (source, bundle) = identity(item, id);
            if !source && !bundle {
                return false;
            }
            self.source_id += usize::from(source);
            self.bundle_id += usize::from(bundle);
            self.exact += usize::from(source && bundle);
            // SAFETY: borrowed CFString and CFBoolean properties remain
            // valid while their source is retained by the enumeration.
            unsafe {
                let kind = TISGetInputSourceProperty(item, kTISPropertyInputSourceType);
                let flag = |key| {
                    let value = TISGetInputSourceProperty(item, key);
                    usize::from(!value.is_null() && CFBooleanGetValue(value) != 0)
                };
                self.selectable += flag(kTISPropertyInputSourceIsSelectCapable);
                self.enable_capable += flag(kTISPropertyInputSourceIsEnableCapable);
                self.enabled_flag += flag(kTISPropertyInputSourceIsEnabled);
                self.single_method +=
                    usize::from(equal(kind, kTISTypeKeyboardInputMethodWithoutModes));
                self.parent_method +=
                    usize::from(equal(kind, kTISTypeKeyboardInputMethodModeEnabled));
                self.child_mode += usize::from(equal(kind, kTISTypeKeyboardInputMode));
            }
            source && bundle
        }
    }

    fn status(operation: &'static str, code: i32) -> Result<()> {
        if code != 0 {
            eprintln!("TIS {operation} OSStatus={code}");
            return Err("Keyboard source operation failed.");
        }
        Ok(())
    }

    fn same_source(a: &Owned, b: &Owned) -> bool {
        // Some built-in layouts have no bundle property. In that case both
        // must omit it. Source IDs are always required.
        unsafe {
            let property = |source: &Owned, key| TISGetInputSourceProperty(source.0, key);
            let a_bundle = property(a, kTISPropertyBundleID);
            let b_bundle = property(b, kTISPropertyBundleID);
            equal(
                property(a, kTISPropertyInputSourceID),
                property(b, kTISPropertyInputSourceID),
            ) && ((a_bundle.is_null() && b_bundle.is_null()) || equal(a_bundle, b_bundle))
        }
    }

    fn pause() {
        // SAFETY: pump source notifications briefly on the main thread.
        unsafe {
            CFRunLoopRunInMode(kCFRunLoopDefaultMode, 0.05, 0);
        }
    }

    fn enumerate(id: &NSString, all_installed: bool) -> Result<(Counts, Option<Owned>)> {
        // SAFETY: TIS returns a Create-rule snapshot. Its elements are
        // borrowed. Retain the exact match before releasing the list.
        unsafe {
            let raw = TISCreateInputSourceList(std::ptr::null(), u8::from(all_installed));
            if raw.is_null() {
                return Err("Source listing failed.");
            }
            let list = Owned(raw);
            let mut counts = Counts::default();
            let mut result = None;
            for index in 0..CFArrayGetCount(list.0) {
                let item = CFArrayGetValueAtIndex(list.0, index);
                if !item.is_null() && counts.observe(item, id) && result.is_none() {
                    result = Some(Owned(CFRetain(item)));
                }
            }
            Ok((counts, result))
        }
    }

    fn lookup(id: &NSString, wait_enabled: bool) -> Result<(Owned, bool)> {
        let end = Instant::now() + Duration::from_secs(8);
        let mut previous = None;
        loop {
            // A per-item enabled flag in the installed snapshot can reflect
            // bundle defaults. Require membership in the enabled-only list
            // before selecting, and use that same list to decide cleanup.
            let (enabled_counts, enabled) = enumerate(id, false)?;
            let (installed_counts, installed) = enumerate(id, true)?;
            let counts = (enabled_counts, installed_counts);
            if previous.as_ref() != Some(&counts) {
                println!("TIS listing succeeded. after_enable={wait_enabled} enabled_list={:?} installed_list={:?}", counts.0, counts.1);
            }
            if counts.0.exact > 1 || counts.1.exact > 1 {
                return Err("Ambiguous Tsugu registration.");
            }
            if let Some(found) = enabled {
                return Ok((found, true));
            }
            if !wait_enabled {
                if let Some(found) = installed {
                    return Ok((found, false));
                }
            }
            previous = Some(counts);
            if Instant::now() >= end {
                return Err(if wait_enabled {
                    "No enabled Tsugu registration found."
                } else {
                    "No exact Tsugu registration found."
                });
            }
            pause();
        }
    }

    fn select(source: &Owned, expected: Option<&NSString>) -> Result<()> {
        // SAFETY: both candidate and original source handles are retained.
        let phase = if expected.is_some() {
            "select"
        } else {
            "restore"
        };
        status(phase, unsafe { TISSelectInputSource(source.0) })?;
        let end = Instant::now() + Duration::from_secs(5);
        while Instant::now() < end {
            pause();
            if let Some(active) = current() {
                if same_source(source, &active) && expected.is_none_or(|id| matches(active.0, id)) {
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

    // This mode runs only on a disposable hosted VM. Leave Tsugu enabled
    // for later XCTest trials, but always restore the original selection.
    fn diagnose() -> Result<()> {
        if !std::env::args_os()
            .skip(2)
            .eq(["bash", "tests/macos-ui/run.sh", "Keyboard"].map(std::ffi::OsString::from))
        {
            return Err("Expected the hosted Keyboard XCTest driver.");
        }
        let verified = Command::new("target/debug/xtask")
            .arg("doctor")
            .output()
            .is_ok_and(|output| output.status.success());
        if !verified {
            return Err("Keyboard diagnostic requires the verified installed bundle.");
        }
        let id = NSString::from_str(ID);
        let previous = current().ok_or("Missing previous keyboard source.")?;
        if matches(previous.0, &id) {
            return Err("Expected a clean test login.");
        }
        let (source, enabled) = lookup(&id, false)?;
        if enabled {
            println!("TIS exact source already enabled.");
            return Ok(());
        }
        let attempt = (|| {
            let front = objc2_app_kit::NSWorkspace::sharedWorkspace().frontmostApplication();
            // SAFETY: the handle has both exact IDs and a verified fixture.
            status("enable", unsafe { TISEnableInputSource(source.0) })?;
            println!("TIS enable returned success.");
            match lookup(&id, true) {
                Ok(_) => return Ok(()),
                Err("No enabled Tsugu registration found.") => {}
                Err(error) => return Err(error),
            }
            let after = objc2_app_kit::NSWorkspace::sharedWorkspace().frontmostApplication();
            if front != after {
                return Err("Foreground changed after enable. Possible confirmation pending.");
            }
            println!("TIS source remains disabled. Checking visible Keyboard settings.");
            let output = Command::new("bash")
                .args(["tests/macos-ui/run.sh", "Keyboard"])
                .stdin(Stdio::null())
                .stderr(Stdio::null())
                .status()
                .map_err(|_| "Keyboard test driver unavailable.")?;
            let visible = lookup(&id, true).is_ok();
            println!("TIS enabled after visible settings={visible}");
            if !output.success() {
                return Err("Keyboard diagnostic did not complete.");
            }
            if !visible {
                return Err("Visible Settings did not enable the exact Tsugu source.");
            }
            Ok(())
        })();
        if !current().is_some_and(|active| same_source(&previous, &active)) {
            select(&previous, None).map_err(|_| "Could not restore previous keyboard.")?;
        }
        println!("TIS previous source confirmed.");
        attempt
    }

    pub(super) fn run() -> Result<()> {
        if std::env::args_os()
            .nth(1)
            .is_some_and(|arg| arg == "--diagnose")
        {
            return diagnose();
        }
        let mut cmd = command()?;
        let id = NSString::from_str(ID);
        let previous = current().ok_or("Missing previous keyboard source.")?;
        if matches(previous.0, &id) {
            return Err("Expected a clean test login.");
        }
        let (mut source, already_enabled) = lookup(&id, false)?;
        println!("TIS source registered.");
        // SAFETY: the target is retained and both of its identifiers matched.
        if !already_enabled {
            status("enable", unsafe { TISEnableInputSource(source.0) })?;
        }
        // All fallible work after enabling must pass through restoration.
        let trial = (|| {
            if !already_enabled {
                // Refresh the handle rather than trusting cached properties
                // on the previously disabled entry.
                source = lookup(&id, true)?.0;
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
        if !already_enabled {
            status("disable", unsafe { TISDisableInputSource(source.0) })?;
        }
        trial
    }
}
