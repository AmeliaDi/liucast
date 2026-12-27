use std::env;
use std::path::PathBuf;
use std::process::Command;

fn main() {
    println!("cargo:rustc-check-cfg=cfg(blood_stub)");
    println!("cargo:rustc-check-cfg=cfg(blood_skip_build)");
    println!("cargo:rerun-if-env-changed=BLOOD");
    println!("cargo:rerun-if-env-changed=LIOCAST_BLOOD_SKIP_BUILD");
    println!("cargo:rerun-if-changed=../../blood/probe/probe.blood");
    println!("cargo:rerun-if-changed=../../blood/probe/package.blood");

    let manifest_dir = PathBuf::from(env::var_os("CARGO_MANIFEST_DIR").expect("manifest dir"));
    let blood_package = manifest_dir.join("../../blood/probe");
    let out_dir = PathBuf::from(env::var_os("OUT_DIR").expect("OUT_DIR"));
    let target = env::var("TARGET").expect("TARGET");
    let host = env::var("HOST").expect("HOST");
    let cross = target != host;

    let skip_build = blood_skip_requested();

    if skip_build {
        // LIOCAST_BLOOD_SKIP_BUILD is the single cross-compilation escape hatch.
        // Linux targets get an explicit stub when the Blood compiler/linker is
        // unavailable. Windows keeps compiling its dynamic loader, but the Blood
        // DLL itself cannot be linked until Blood has native Windows linking and
        // can resolve the Rust host-callback import (liucast_host_emit).
        if target.contains("windows") {
            println!("cargo:rustc-cfg=blood_skip_build");
            println!(
                "cargo:warning=Blood DLL build skipped for Windows; only the optional dynamic loader is compiled. liucast probe will report Blood unavailable at runtime until native DLL linking is available"
            );
        } else {
            println!("cargo:rustc-cfg=blood_stub");
            println!(
                "cargo:warning=Blood runtime build skipped for {target}; using explicit Rust stub (liucast probe will report Blood unavailable)"
            );
        }
        println!("cargo:rustc-env=LIOCAST_BLOOD_LIBRARY=");
        return;
    }

    let (blood_target, emit, entry, library_name) = match target.as_str() {
        "x86_64-unknown-linux-gnu" => (
            "linux-x64",
            "staticlib",
            "liucast_blood_probe.probe",
            "libliucast_blood_probe.a",
        ),
        "aarch64-unknown-linux-gnu" | "aarch64-unknown-linux-musl" => (
            "linux-arm64",
            "staticlib",
            "liucast_blood_probe.probe",
            "libliucast_blood_probe.a",
        ),
        "x86_64-pc-windows-msvc" => (
            "windows-x64",
            "cdylib",
            "liucast_blood_probe.probe_pure",
            "liucast_blood_probe.dll",
        ),
        "aarch64-pc-windows-msvc" => (
            "windows-arm64",
            "cdylib",
            "liucast_blood_probe.probe_pure",
            "liucast_blood_probe.dll",
        ),
        other => {
            if cross {
                println!("cargo:rustc-cfg=blood_stub");
                println!("cargo:warning=Unsupported Blood target {other}; using explicit stub");
                println!("cargo:rustc-env=LIOCAST_BLOOD_LIBRARY=");
                return;
            }
            panic!("unsupported host target for Blood: {other}");
        }
    };

    let library = out_dir.join(library_name);
    let header = out_dir.join("liucast_blood_probe.h");
    let blood = blood_binary();
    let status = Command::new(&blood)
        .current_dir(&blood_package)
        .arg("build")
        .arg(entry)
        .arg("--target")
        .arg(blood_target)
        .arg("--emit")
        .arg(emit)
        .arg("--emit-header")
        .arg(&header)
        .arg("-o")
        .arg(&library)
        .status()
        .unwrap_or_else(|error| panic!("failed to run {}: {error}", blood.display()));

    if !status.success() {
        panic!("Blood runtime build failed for {target} with {status}");
    }

    println!(
        "cargo:rustc-env=LIOCAST_BLOOD_LIBRARY={}",
        library.display()
    );
    if emit == "staticlib" {
        println!("cargo:rustc-link-search=native={}", out_dir.display());
        println!("cargo:rustc-link-lib=static=liucast_blood_probe");
    }
}

fn blood_skip_requested() -> bool {
    let Some(value) = env::var_os("LIOCAST_BLOOD_SKIP_BUILD") else {
        return false;
    };
    let value = value.to_string_lossy();
    match value.trim().to_ascii_lowercase().as_str() {
        "1" | "true" | "yes" | "on" => true,
        "" | "0" | "false" | "no" | "off" => false,
        other => panic!(
            "invalid LIOCAST_BLOOD_SKIP_BUILD={other:?}; use 1 to skip the Blood build or 0/omit it to build normally"
        ),
    }
}

fn blood_binary() -> PathBuf {
    if let Some(path) = env::var_os("BLOOD") {
        return PathBuf::from(path);
    }
    let home = env::var_os("HOME").or_else(|| env::var_os("USERPROFILE"));
    if let Some(home) = home {
        let candidate = PathBuf::from(home).join(".blood/bin/blood");
        if candidate.exists() {
            return candidate;
        }
    }
    PathBuf::from("blood")
}
