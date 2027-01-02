use std::env;
use std::path::{Path, PathBuf};
use std::process::Command;

fn main() {
    println!("cargo:rerun-if-changed=../../blood/engine/dag.blood");
    println!("cargo:rerun-if-changed=../../blood/engine/ebml.blood");
    println!("cargo:rerun-if-changed=../../blood/engine/isobmff.blood");
    println!("cargo:rerun-if-changed=../../blood/engine/pacing.blood");
    println!("cargo:rerun-if-changed=../../blood/engine/package.blood");
    println!("cargo:rerun-if-changed=../../blood/core/design.blood");
    println!("cargo:rerun-if-changed=../../blood/core/theme.blood");
    println!("cargo:rerun-if-changed=../../blood/core/tokens.blood");
    println!("cargo:rerun-if-changed=../../blood/core/catalog.blood");
    println!("cargo:rerun-if-changed=../../blood/core/tools.blood");
    println!("cargo:rerun-if-changed=../../blood/core/graph.blood");
    println!("cargo:rerun-if-changed=../../blood/core/nodes.blood");
    println!("cargo:rerun-if-changed=../../blood/core/config.blood");
    println!("cargo:rerun-if-changed=../../blood/core/presets.blood");
    println!("cargo:rerun-if-changed=../../blood/engine/flv.blood");
    println!("cargo:rerun-if-changed=../../blood/engine/scale.blood");
    println!("cargo:rerun-if-changed=../../blood/engine/stream.blood");
    println!("cargo:rerun-if-changed=../../blood/engine/detect.blood");
    println!("cargo:rerun-if-changed=../../blood/engine/adts.blood");
    println!("cargo:rerun-if-changed=../../blood/engine/rtmp.blood");
    println!("cargo:rustc-check-cfg=cfg(blood_stub)");
    println!("cargo:rustc-check-cfg=cfg(blood_skip_build)");
    println!("cargo:rerun-if-env-changed=BLOOD");
    println!("cargo:rerun-if-env-changed=PROFILE");
    println!("cargo:rerun-if-env-changed=LIOCAST_BLOOD_SKIP_BUILD");
    println!("cargo:rerun-if-env-changed=LIB");
    println!("cargo:rerun-if-env-changed=XWIN_CACHE_DIR");
    println!("cargo:rerun-if-changed=../../blood/probe/probe.blood");
    println!("cargo:rerun-if-changed=../../blood/probe/package.blood");
    println!("cargo:rerun-if-changed=../../blood/probe-win/probe.blood");
    println!("cargo:rerun-if-changed=../../blood/probe-win/package.blood");
    println!("cargo:rerun-if-changed=../../blood/core/core.blood");
    println!("cargo:rerun-if-changed=../../blood/core/studio.blood");
    println!("cargo:rerun-if-changed=../../blood/core/package.blood");
    println!("cargo:rerun-if-changed=../../blood/workspace.blood");

    let manifest_dir = PathBuf::from(env::var_os("CARGO_MANIFEST_DIR").expect("manifest dir"));
    let out_dir = PathBuf::from(env::var_os("OUT_DIR").expect("OUT_DIR"));
    let target = env::var("TARGET").expect("TARGET");
    let host = env::var("HOST").expect("HOST");
    let cross = target != host;
    let windows = target.contains("windows");

    let skip_build = blood_skip_requested();

    if skip_build {
        // LIOCAST_BLOOD_SKIP_BUILD is the single cross-compilation escape hatch.
        // Linux targets get an explicit stub when the Blood compiler/linker is
        // unavailable. Windows keeps compiling its dynamic loader; without the
        // flag the DLL is built with the `blood/probe-win` import-free export.
        if windows {
            println!("cargo:rustc-cfg=blood_skip_build");
            println!(
                "cargo:warning=Blood DLL build skipped for Windows; only the optional dynamic loader is compiled. liucast probe will report Blood unavailable at runtime unless liucast_blood_probe.dll is built separately"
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

    let (blood_target, emit, entry, library_name, package_dir) = match target.as_str() {
        "x86_64-unknown-linux-gnu" => (
            "linux-x64",
            "staticlib",
            "liucast_blood_probe.probe",
            "libliucast_blood_probe.a",
            manifest_dir.join("../../blood/probe"),
        ),
        "aarch64-unknown-linux-gnu" | "aarch64-unknown-linux-musl" => (
            "linux-arm64",
            "staticlib",
            "liucast_blood_probe.probe",
            "libliucast_blood_probe.a",
            manifest_dir.join("../../blood/probe"),
        ),
        "x86_64-pc-windows-msvc" => (
            "windows-x64",
            "cdylib",
            "liucast_blood_probe_win.probe_pure",
            "liucast_blood_probe.dll",
            manifest_dir.join("../../blood/probe-win"),
        ),
        "aarch64-pc-windows-msvc" => (
            "windows-arm64",
            "cdylib",
            "liucast_blood_probe_win.probe_pure",
            "liucast_blood_probe.dll",
            manifest_dir.join("../../blood/probe-win"),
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

    let mut command = Command::new(blood_binary());
    command
        .current_dir(&package_dir)
        .arg("build")
        .arg(entry)
        .arg("--target")
        .arg(blood_target)
        .arg("--emit")
        .arg(emit)
        .arg("--emit-header")
        .arg(out_dir.join("liucast_blood_probe.h"));
    // Match the Blood staticlib/DLL optimization to the Cargo profile so
    // release callers are not measured against an unoptimized Blood image.
    if env::var("PROFILE").ok().as_deref() == Some("release") {
        command.arg("--release");
    }

    if windows {
        // `blood build --target windows-*` drives lld-link, which resolves the
        // MSVC/UCRT import libraries from `LIB`. In a cross build we borrow the
        // libraries unpacked by cargo-xwin; on a native Windows host a pre-set
        // `LIB` (Developer Command Prompt) is respected as-is.
        if let Some(lib_path) = windows_link_lib_path(&target) {
            command.env("LIB", lib_path);
        } else {
            println!(
                "cargo:warning=Blood DLL build skipped for {target}: no MSVC import libraries (LIB) or cargo-xwin cache found. Install cargo-xwin or run from a Visual Studio developer prompt"
            );
            println!("cargo:rustc-cfg=blood_skip_build");
            println!("cargo:rustc-env=LIOCAST_BLOOD_LIBRARY=");
            return;
        }
    }

    let library = out_dir.join(library_name);
    command.arg("-o").arg(&library);
    let status = command
        .status()
        .unwrap_or_else(|error| panic!("failed to run blood: {error}"));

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
    } else {
        // Place the DLL next to the built executable (`target/<triple>/<profile>`)
        // so `liucast.exe` finds it through `current_exe().parent()`.
        if let Some(profile_dir) = profile_directory(&out_dir) {
            let destination = profile_dir.join(library_name);
            if let Err(error) = std::fs::copy(&library, &destination) {
                println!(
                    "cargo:warning=could not copy {library_name} to {}: {error}",
                    destination.display()
                );
            }
        }
    }
}

/// Returns the `;`-separated MSVC/UCRT import library directories for a
/// Windows target, preferring `LIB` from the environment and falling back to
/// the cargo-xwin cache (`XWIN_CACHE_DIR`, `XDG_CACHE_HOME` or `~/.cache`).
fn windows_link_lib_path(target: &str) -> Option<String> {
    if let Some(existing) = env::var_os("LIB").filter(|value| !value.is_empty()) {
        return Some(existing.to_string_lossy().into_owned());
    }
    let arch = if target.starts_with("aarch64") {
        "aarch64"
    } else {
        "x86_64"
    };
    let cache_roots: Vec<PathBuf> = [
        env::var_os("XWIN_CACHE_DIR").map(PathBuf::from),
        env::var_os("XDG_CACHE_HOME").map(|base| PathBuf::from(base).join("cargo-xwin")),
        env::var_os("HOME").map(|home| PathBuf::from(home).join(".cache/cargo-xwin")),
        env::var_os("LOCALAPPDATA").map(|base| PathBuf::from(base).join("cargo-xwin")),
    ]
    .into_iter()
    .flatten()
    .collect();
    for root in cache_roots {
        let xwin = root.join("xwin");
        let candidates = [
            xwin.join("crt/lib").join(arch),
            xwin.join("sdk/lib/um").join(arch),
            xwin.join("sdk/lib/ucrt").join(arch),
        ];
        if candidates.iter().all(|path| path.is_dir()) {
            return Some(
                candidates
                    .iter()
                    .map(|path| path.display().to_string())
                    .collect::<Vec<_>>()
                    .join(";"),
            );
        }
    }
    None
}

/// `OUT_DIR` is `<target>/<profile>/build/<pkg>/<hash>/out`; walking four
/// levels up yields `<target>/<profile>`.
fn profile_directory(out_dir: &Path) -> Option<PathBuf> {
    out_dir
        .parent()
        .and_then(Path::parent)
        .and_then(Path::parent)
        .and_then(Path::parent)
        .map(Path::to_path_buf)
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
