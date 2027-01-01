//! Windows gives a main thread 1 MiB of stack by default, too little for the compiler on large
//! sources; `crates/cli/build.rs` says why. Other systems give 8 MiB.

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    const BYTES: u32 = 64 * 1024 * 1024;
    let target = |name: &str| std::env::var(name).unwrap_or_default();
    if target("CARGO_CFG_TARGET_OS") != "windows" {
        return;
    }
    if target("CARGO_CFG_TARGET_ENV") == "msvc" {
        println!("cargo:rustc-link-arg=/STACK:{BYTES}");
    } else {
        println!("cargo:rustc-link-arg=-Wl,--stack,{BYTES}");
    }
}
