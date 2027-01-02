mod loc;
mod package;
mod windows_dll;

use std::env;
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode};

const TARGETS: &[&str] = &[
    "x86_64-unknown-linux-gnu",
    "aarch64-unknown-linux-gnu",
    "x86_64-pc-windows-msvc",
    "aarch64-pc-windows-msvc",
];

fn main() -> ExitCode {
    let arguments: Vec<String> = env::args().skip(1).collect();
    let result = match arguments.as_slice() {
        [] => {
            print_help();
            Ok(())
        }
        [command] if command == "help" || command == "--help" || command == "-h" => {
            print_help();
            Ok(())
        }
        [command] if command == "verify" => verify(),
        [command] if command == "loc" => loc::command(&workspace_root(), false),
        [command, option] if command == "loc" && option == "--require-half" => {
            loc::command(&workspace_root(), true)
        }
        [command] if command == "matrix" => matrix(false),
        [command, option] if command == "matrix" && option == "--allow-missing" => matrix(true),
        [command, rest @ ..] if command == "package" => package::command(rest),
        [command, rest @ ..] if command == "windows-dll" => windows_dll::command(rest),
        [command] => Err(format!("unknown command `{command}`; run `xtask help`")),
        _ => Err("too many arguments; run `xtask help`".into()),
    };

    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("xtask: {error}");
            ExitCode::FAILURE
        }
    }
}

fn print_help() {
    println!(
        "LiuCast repository tasks\n\
\n\
Usage:\n\
  cargo run -p xtask -- verify               Run all host checks\n\
  cargo run -p xtask -- loc                  Measure production Rust/Blood/Assembly\n\
  cargo run -p xtask -- loc --require-half   Fail if production Blood is below 50%\n\
  cargo run -p xtask -- matrix               Check all four Rust targets\n\
  cargo run -p xtask -- matrix --allow-missing\n\
                                             Skip targets whose Rust std is absent\n\
  cargo run -p xtask -- package [--output DIR]\n\
                                             Build and write deterministic release artifacts\n\
  cargo run -p xtask -- windows-dll [--target TRIPLE] [--release] [--no-build]\n\
                                             Build and validate the Windows Blood DLL (PE exports)\n"
    );
}

fn verify() -> Result<(), String> {
    let root = workspace_root();
    run("cargo", ["fmt", "--all", "--", "--check"], &root, &[])?;
    run(
        "cargo",
        [
            "clippy",
            "--workspace",
            "--all-targets",
            "--",
            "-D",
            "warnings",
        ],
        &root,
        &[],
    )?;
    run(
        "cargo",
        ["test", "--workspace", "--", "--test-threads=1"],
        &root,
        &[],
    )?;
    run(
        "cargo",
        ["run", "-q", "-p", "liucast-app", "--", "self-test"],
        &root,
        &[],
    )?;

    let blood = blood_binary()?;
    for package in [
        "blood/probe",
        "blood/probe-win",
        "blood/core",
        "blood/engine",
    ] {
        let directory = root.join(package);
        for command in ["check", "test", "lint"] {
            run_path(&blood, [OsString::from(command)], &directory, &[])?;
        }
    }
    println!("verify: all checks passed");
    Ok(())
}

fn matrix(allow_missing: bool) -> Result<(), String> {
    let root = workspace_root();
    let host = rustc_host()?;
    let installed = installed_targets()?;
    let mut missing = Vec::new();
    let mut failed = Vec::new();

    for target in TARGETS {
        if !installed.iter().any(|installed| installed == target) {
            println!("matrix: {target}: SKIP (Rust standard library not installed)");
            missing.push(*target);
            continue;
        }
        let environment = blood_build_environment(target, &host);
        println!("matrix: {target}: checking");
        let result = run(
            "cargo",
            ["check", "--workspace", "--all-targets", "--target", target],
            &root,
            &environment,
        )
        .and_then(|()| {
            run(
                "cargo",
                [
                    "clippy",
                    "--workspace",
                    "--all-targets",
                    "--target",
                    target,
                    "--",
                    "-D",
                    "warnings",
                ],
                &root,
                &environment,
            )
        });
        if let Err(error) = result {
            eprintln!("matrix: {target}: FAIL ({error})");
            failed.push(*target);
        } else {
            println!(
                "matrix: {target}: PASS (cargo check + clippy -D warnings, not runtime tests)"
            );
        }
    }

    if !missing.is_empty() {
        eprintln!(
            "matrix: missing targets: {}; install with `rustup target add {}`",
            missing.join(", "),
            missing.join(" ")
        );
    }
    if !failed.is_empty() {
        return Err(format!("targets failed: {}", failed.join(", ")));
    }
    if !missing.is_empty() && !allow_missing {
        return Err("one or more Rust targets are not installed".into());
    }
    println!(
        "matrix: {} of {} targets checked; runtime tests only ran on the host target",
        TARGETS.len() - missing.len(),
        TARGETS.len()
    );
    Ok(())
}

fn blood_target_supported(target: &str) -> bool {
    matches!(
        target,
        "x86_64-unknown-linux-gnu"
            | "aarch64-unknown-linux-gnu"
            | "aarch64-unknown-linux-musl"
            | "x86_64-pc-windows-msvc"
            | "aarch64-pc-windows-msvc"
    )
}

fn blood_build_environment<'a>(target: &str, host: &str) -> Vec<(&'a str, &'a str)> {
    if target == host || blood_target_supported(target) {
        Vec::new()
    } else {
        vec![("LIOCAST_BLOOD_SKIP_BUILD", "1")]
    }
}

fn workspace_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .and_then(Path::parent)
        .expect("xtask is inside <workspace>/crates/xtask")
        .to_path_buf()
}

fn blood_binary() -> Result<PathBuf, String> {
    if let Some(path) = env::var_os("BLOOD") {
        return Ok(PathBuf::from(path));
    }
    if let Some(home) = env::var_os("HOME").or_else(|| env::var_os("USERPROFILE")) {
        let candidate = PathBuf::from(home).join(".blood/bin/blood");
        if candidate.is_file() {
            return Ok(candidate);
        }
    }
    Ok(PathBuf::from("blood"))
}

fn rustc_host() -> Result<String, String> {
    let output = Command::new("rustc")
        .arg("-vV")
        .output()
        .map_err(|error| format!("failed to run rustc: {error}"))?;
    if !output.status.success() {
        return Err("rustc -vV failed".into());
    }
    let text = String::from_utf8_lossy(&output.stdout);
    text.lines()
        .find_map(|line| line.strip_prefix("host: "))
        .map(str::to_owned)
        .ok_or_else(|| "rustc did not report a host target".into())
}

fn installed_targets() -> Result<Vec<String>, String> {
    let output = Command::new("rustup")
        .args(["target", "list", "--installed"])
        .output()
        .map_err(|error| format!("failed to run rustup: {error}"))?;
    if !output.status.success() {
        return Err("rustup target list --installed failed".into());
    }
    Ok(String::from_utf8_lossy(&output.stdout)
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .map(str::to_owned)
        .collect())
}

fn run<const N: usize>(
    program: &str,
    arguments: [&str; N],
    directory: &Path,
    environment: &[(&str, &str)],
) -> Result<(), String> {
    run_path(
        Path::new(program),
        arguments.map(OsString::from),
        directory,
        environment,
    )
}

fn run_path<const N: usize>(
    program: &Path,
    arguments: [OsString; N],
    directory: &Path,
    environment: &[(&str, &str)],
) -> Result<(), String> {
    println!(
        "xtask: (cd {} && {})",
        directory.display(),
        std::iter::once(program.as_os_str())
            .chain(arguments.iter().map(OsString::as_os_str))
            .map(|part| part.to_string_lossy())
            .collect::<Vec<_>>()
            .join(" ")
    );
    let mut command = Command::new(program);
    command
        .args(arguments)
        .current_dir(directory)
        .envs(environment.iter().copied());
    let status = command
        .status()
        .map_err(|error| format!("failed to start {}: {error}", program.display()))?;
    if status.success() {
        Ok(())
    } else {
        Err(format!("{} exited with {status}", program.display()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn matrix_contains_each_required_target_once() {
        assert_eq!(TARGETS.len(), 4);
        for target in TARGETS {
            assert_eq!(
                TARGETS
                    .iter()
                    .filter(|candidate| *candidate == target)
                    .count(),
                1
            );
        }
    }

    #[test]
    fn workspace_root_contains_the_manifest() {
        assert!(workspace_root().join("Cargo.toml").is_file());
    }

    #[test]
    fn supported_cross_targets_build_the_real_blood_runtime() {
        let host = rustc_host().unwrap();
        for target in TARGETS {
            if *target == host {
                assert!(blood_build_environment(target, &host).is_empty());
            } else if blood_target_supported(target) {
                assert!(
                    blood_build_environment(target, &host).is_empty(),
                    "{target} should compile the real Blood runtime"
                );
            } else {
                assert_eq!(
                    blood_build_environment(target, &host),
                    vec![("LIOCAST_BLOOD_SKIP_BUILD", "1")]
                );
            }
        }
    }
}
