//! macOS: the libraries for https certificates and proxy settings start at their first use. Loaded at once they cost each
//! start of the program 2.4 MB and 1 ms, also for pages that need neither.
fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("macos") { return }
    for l in ["Security", "SystemConfiguration", "CoreFoundation"] { println!("cargo:rustc-link-arg-bins=-Wl,-delay_framework,{l}"); }
    println!("cargo:rustc-link-arg-bins=-Wl,-delay-lobjc");
}
