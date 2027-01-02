#[cfg(target_os = "macos")]
mod ghost;

#[cfg(target_os = "macos")]
mod native;

#[cfg(target_os = "macos")]
fn main() {
    native::run();
}

#[cfg(not(target_os = "macos"))]
fn main() {
    eprintln!("Tsugu IME requires macOS.");
    std::process::exit(1);
}

// The shared panel ownership rules do not depend on the AppKit ABI.
#[cfg(all(test, not(target_os = "macos")))]
#[path = "native/panel.rs"]
mod panel;

#[cfg(all(test, not(target_os = "macos")))]
#[path = "native/registrations.rs"]
mod registrations;

#[cfg(all(test, not(target_os = "macos")))]
#[path = "native/warmup.rs"]
mod warmup;
