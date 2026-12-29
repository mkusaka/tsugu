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
