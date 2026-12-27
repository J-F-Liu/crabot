// build.rs — Embed assets/images/icon.ico in the crabot Windows executable.

use std::env;

fn main() {
    if env::var("CARGO_CFG_TARGET_OS").unwrap() != "windows" {
        return;
    }

    println!("cargo:rerun-if-changed=assets/images/icon.ico");
    // GPUI debug view construction overflows Windows' 1 MB main stack; match Unix's 8 MB.
    if env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("msvc") {
        println!("cargo:rustc-link-arg-bins=/STACK:8388608");
    }
    let mut res = winresource::WindowsResource::new();
    res.set_icon("assets/images/icon.ico");
    res.compile_for("crabot").unwrap();
}
