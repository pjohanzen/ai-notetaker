use std::{path::PathBuf, process::Command};

fn main() {
    link_compiler_runtime();
    compile_swift_bridge();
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

/// Compiles the Apple Speech (`SpeechAnalyzer`) bridge into a static archive. The object is
/// built against a macOS 14.2 deployment target so `Speech.framework` is weak-linked and the
/// app still launches on older macOS, where the C entry point reports `RequiresMacos26`.
fn compile_swift_bridge() {
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("macos") {
        return;
    }
    println!("cargo:rerun-if-changed=swift/SpeechAnalyzerBridge.swift");

    let out_dir = PathBuf::from(std::env::var("OUT_DIR").expect("OUT_DIR is set"));
    let sdk_output = Command::new("xcrun")
        .arg("--show-sdk-path")
        .output()
        .expect("xcrun is required to build the Apple Speech bridge");
    assert!(
        sdk_output.status.success(),
        "xcrun --show-sdk-path failed: {}",
        String::from_utf8_lossy(&sdk_output.stderr)
    );
    let sdk = String::from_utf8(sdk_output.stdout)
        .expect("a UTF-8 SDK path")
        .trim()
        .to_owned();

    let arch = match std::env::var("CARGO_CFG_TARGET_ARCH").as_deref() {
        Ok("aarch64") | Ok("arm64") => "arm64",
        Ok("x86_64") => "x86_64",
        other => panic!("unsupported macOS target architecture for the Swift bridge: {other:?}"),
    };
    let target_triple = format!("{arch}-apple-macosx14.2");
    let object = out_dir.join("speech_analyzer_bridge.o");
    let archive = out_dir.join("libspeech_analyzer_bridge.a");

    let swift_status = Command::new("swiftc")
        .args([
            "-emit-object",
            "-parse-as-library",
            "-O",
            "-target",
            &target_triple,
            "-sdk",
            &sdk,
            "-o",
            object.to_str().expect("a UTF-8 output path"),
            "swift/SpeechAnalyzerBridge.swift",
        ])
        .status()
        .expect("swiftc is required to build the Apple Speech bridge");
    assert!(
        swift_status.success(),
        "swiftc failed to compile swift/SpeechAnalyzerBridge.swift"
    );

    let _ = std::fs::remove_file(&archive);
    let ar_status = Command::new("ar")
        .args([
            "rcs",
            archive.to_str().expect("a UTF-8 archive path"),
            object.to_str().expect("a UTF-8 object path"),
        ])
        .status()
        .expect("ar is required to archive the Apple Speech bridge");
    assert!(
        ar_status.success(),
        "ar failed to archive the Apple Speech bridge"
    );

    println!("cargo:rustc-link-search=native={}", out_dir.display());
    println!("cargo:rustc-link-lib=static=speech_analyzer_bridge");
    println!("cargo:rustc-link-search=native=/usr/lib/swift");
    println!("cargo:rustc-link-arg=-Wl,-rpath,/usr/lib/swift");
    println!("cargo:rustc-link-arg=-Wl,-weak_framework,Speech");
    println!("cargo:rustc-link-lib=framework=AVFoundation");
    println!("cargo:rustc-link-lib=framework=CoreMedia");
    println!("cargo:rustc-link-lib=framework=Foundation");
}
