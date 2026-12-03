// build.rs — Embed assets/images/icon.ico in the crabot Windows executable.

use std::env;

fn main() {
    if env::var("CARGO_CFG_TARGET_OS").unwrap() != "windows" {
        return;
    }

    println!("cargo:rerun-if-changed=assets/images/icon.ico");
    let mut res = winresource::WindowsResource::new();
    res.set_icon("assets/images/icon.ico");
    res.compile_for("crabot").unwrap();
}
