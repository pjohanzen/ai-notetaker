use std::process::Command;

fn main() {
    link_compiler_runtime();
    tauri_build::build()
}

/// whisper.cpp's Metal code checks the macOS version at runtime, which calls into clang's
/// runtime library. rustc does not link that by itself.
fn link_compiler_runtime() {
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("macos") {
        return;
    }
    let output = Command::new("cc")
        .arg("-print-resource-dir")
        .output()
        .expect("the Xcode command line tools are required");
    let dir = String::from_utf8(output.stdout).expect("a UTF-8 path");
    println!("cargo:rustc-link-search=native={}/lib/darwin", dir.trim());
    println!("cargo:rustc-link-lib=static=clang_rt.osx");
}
