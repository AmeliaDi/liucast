use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

const PACKAGE_NAME: &str = "liucast";
const MAINTAINER: &str = "AmeliaDi <AmeliaDi@users.noreply.github.com>";
const HOMEPAGE: &str = "https://github.com/AmeliaDi/liucast";
const DESCRIPTION: &str = "portable streaming and recording studio base";
const LONG_DESCRIPTION: &str = " LiuCast is a portable streaming/recording studio foundation written in\n Blood, Rust and assembly with a zero-dependency workspace.\n";
const FIXED_MTIME: u64 = 1_704_067_200;
const MAX_BINARY_SIZE: u64 = 128 * 1024 * 1024;

struct PackageTarget {
    artifact_suffix: &'static str,
    env_key: &'static str,
    rust_target: &'static str,
    executable_name: &'static str,
    architecture: &'static str,
    depends: Option<&'static str>,
    magic: &'static [u8],
    blood_skip: bool,
}

const TARGETS: [PackageTarget; 4] = [
    PackageTarget {
        artifact_suffix: "amd64.deb",
        env_key: "LIOCAST_PACKAGE_LINUX_AMD64",
        rust_target: "x86_64-unknown-linux-gnu",
        executable_name: "liucast",
        architecture: "amd64",
        depends: Some("libc6 (>= 2.17)"),
        magic: b"\x7fELF",
        blood_skip: false,
    },
    PackageTarget {
        artifact_suffix: "arm64.deb",
        env_key: "LIOCAST_PACKAGE_LINUX_ARM64",
        rust_target: "aarch64-unknown-linux-musl",
        executable_name: "liucast",
        architecture: "arm64",
        depends: None,
        magic: b"\x7fELF",
        blood_skip: false,
    },
    PackageTarget {
        artifact_suffix: "windows_x64.exe",
        env_key: "LIOCAST_PACKAGE_WINDOWS_X64",
        rust_target: "x86_64-pc-windows-msvc",
        executable_name: "liucast.exe",
        architecture: "",
        depends: None,
        magic: b"MZ",
        blood_skip: false,
    },
    PackageTarget {
        artifact_suffix: "windows_arm64.exe",
        env_key: "LIOCAST_PACKAGE_WINDOWS_ARM64",
        rust_target: "aarch64-pc-windows-msvc",
        executable_name: "liucast.exe",
        architecture: "",
        depends: None,
        magic: b"MZ",
        blood_skip: false,
    },
];

pub fn command(arguments: &[String]) -> Result<(), String> {
    let output = match arguments {
        [] => None,
        [option, path] if option == "--output" => {
            if path.trim().is_empty() {
                return Err("--output requires a non-empty path".into());
            }
            Some(PathBuf::from(path))
        }
        _ => return Err("usage: cargo run -p xtask -- package [--output DIR]".into()),
    };
    let root = workspace_root();
    let version = workspace_version(&root)?;
    let output = output.unwrap_or_else(|| root.join("dist"));
    let license = fs::read(root.join("LICENSE"))
        .map_err(|error| format!("failed to read LICENSE: {error}"))?;
    let mut binaries = Vec::new();
    for target in &TARGETS {
        let bytes = binary_for(target, &root)?;
        validate_binary(target, &bytes)?;
        binaries.push(bytes);
    }
    package_binaries(&version, &license, &binaries, &output)?;
    Ok(())
}

fn workspace_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .and_then(Path::parent)
        .expect("xtask is inside <workspace>/crates/xtask")
        .to_path_buf()
}

fn workspace_version(root: &Path) -> Result<String, String> {
    let manifest = fs::read_to_string(root.join("Cargo.toml"))
        .map_err(|error| format!("failed to read Cargo.toml: {error}"))?;
    let mut in_workspace_package = false;
    for line in manifest.lines() {
        let line = line.trim();
        if line.starts_with('[') {
            in_workspace_package = line == "[workspace.package]";
            continue;
        }
        if in_workspace_package {
            if let Some(value) = line.strip_prefix("version") {
                if let Some(value) = value.split_once('=').map(|(_, value)| value.trim()) {
                    let version = value.trim_matches('"').to_string();
                    if version.is_empty()
                        || !version.bytes().all(|byte| {
                            byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'-' | b'+')
                        })
                    {
                        return Err(format!("invalid workspace version `{version}`"));
                    }
                    return Ok(version);
                }
            }
        }
    }
    Err("workspace.package.version was not found".into())
}

fn binary_for(target: &PackageTarget, root: &Path) -> Result<Vec<u8>, String> {
    if let Some(path) = env::var_os(target.env_key).filter(|value| !value.is_empty()) {
        let path = PathBuf::from(path);
        let metadata =
            fs::metadata(&path).map_err(|error| format!("{}: {error}", path.display()))?;
        if !metadata.is_file() || metadata.len() > MAX_BINARY_SIZE || metadata.len() == 0 {
            return Err(format!("{} is not a valid release binary", path.display()));
        }
        return fs::read(&path).map_err(|error| format!("read {}: {error}", path.display()));
    }

    let host = match env::var("HOST") {
        Ok(host) => host,
        Err(_) => rustc_host()?,
    };
    let windows_host = host.contains("windows");
    let mut command = if target.rust_target.contains("windows") && !windows_host {
        let mut command = Command::new("cargo");
        command.args(["xwin", "build"]);
        command
    } else {
        let mut command = Command::new("cargo");
        command.arg("build");
        command
    };
    command
        .args(["--locked", "--release", "-p", "liucast-app", "--target"])
        .arg(target.rust_target)
        .current_dir(root)
        .env("CARGO_INCREMENTAL", "0")
        .env("SOURCE_DATE_EPOCH", "0")
        .env("TZ", "UTC")
        .env("LC_ALL", "C")
        .env(
            "LIOCAST_BLOOD_SKIP_BUILD",
            if target.blood_skip { "1" } else { "0" },
        );
    let mut flags = vec![
        format!("--remap-path-prefix={}=.", root.display()),
        "-C".into(),
        "strip=symbols".into(),
        "-C".into(),
        "codegen-units=1".into(),
    ];
    if target.rust_target.contains("windows") {
        flags.push("-C".into());
        flags.push("link-arg=/Brepro".into());
    }
    if target.rust_target == "aarch64-unknown-linux-musl" && !windows_host {
        flags.push("-C".into());
        flags.push("linker=rust-lld".into());
        command.env("CARGO_TARGET_AARCH64_UNKNOWN_LINUX_MUSL_LINKER", "rust-lld");
    }
    command
        .env_remove("RUSTFLAGS")
        .env("CARGO_ENCODED_RUSTFLAGS", flags.join("\x1f"));
    println!(
        "package: building liucast {version} for {}",
        target.rust_target,
        version = workspace_version(root).unwrap_or_else(|_| "?".into())
    );
    let status = command
        .status()
        .map_err(|error| format!("failed to start cargo for {}: {error}", target.rust_target))?;
    if !status.success() {
        return Err(format!(
            "release build failed for {} with {status}; install the Rust target and toolchain prerequisites or provide {}",
            target.rust_target, target.env_key
        ));
    }
    let binary = root
        .join("target")
        .join(target.rust_target)
        .join("release")
        .join(target.executable_name);
    let metadata = fs::metadata(&binary)
        .map_err(|error| format!("missing release binary {}: {error}", binary.display()))?;
    if !metadata.is_file() || metadata.len() == 0 || metadata.len() > MAX_BINARY_SIZE {
        return Err(format!("release binary {} is invalid", binary.display()));
    }
    fs::read(&binary).map_err(|error| format!("read {}: {error}", binary.display()))
}

fn rustc_host() -> Result<String, String> {
    let output = Command::new("rustc")
        .arg("-vV")
        .output()
        .map_err(|error| format!("failed to run rustc: {error}"))?;
    if !output.status.success() {
        return Err("rustc -vV failed".into());
    }
    String::from_utf8_lossy(&output.stdout)
        .lines()
        .find_map(|line| line.strip_prefix("host: "))
        .map(str::to_owned)
        .ok_or_else(|| "rustc did not report a host target".into())
}

fn validate_binary(target: &PackageTarget, bytes: &[u8]) -> Result<(), String> {
    if bytes.is_empty() || bytes.len() as u64 > MAX_BINARY_SIZE {
        return Err(format!(
            "release binary for {} is empty or exceeds 128 MiB",
            target.rust_target
        ));
    }
    if !bytes.starts_with(target.magic) {
        return Err(format!(
            "release binary for {} does not have the expected executable header",
            target.rust_target
        ));
    }
    Ok(())
}

fn artifact_name(version: &str, target: &PackageTarget) -> String {
    format!("{PACKAGE_NAME}_{version}_{}", target.artifact_suffix)
}

fn package_binaries(
    version: &str,
    license: &[u8],
    binaries: &[Vec<u8>],
    output_dir: &Path,
) -> Result<(), String> {
    if binaries.len() != TARGETS.len() {
        return Err("four release binaries are required".into());
    }
    fs::create_dir_all(output_dir)
        .map_err(|error| format!("create {}: {error}", output_dir.display()))?;

    let mut artifacts = Vec::new();
    for (target, binary) in TARGETS.iter().zip(binaries) {
        validate_binary(target, binary)?;
        let (name, bytes) = if target.architecture.is_empty() {
            (artifact_name(version, target), binary.clone())
        } else {
            (
                artifact_name(version, target),
                build_deb(
                    version,
                    target.architecture,
                    target.depends,
                    binary,
                    license,
                )?,
            )
        };
        artifacts.push((name, bytes));
    }
    artifacts.sort_by(|left, right| left.0.cmp(&right.0));

    let mut sums = String::new();
    for (name, bytes) in &artifacts {
        sums.push_str(&format!("{}  {name}\n", hex(&sha256(bytes))));
    }
    artifacts.push(("SHA256SUMS.txt".into(), sums.into_bytes()));

    // Write all temporary files first, then rename so an interrupted package
    // run never leaves a mixed artifact set in the output directory.
    let nonce = std::process::id();
    let mut staged = Vec::new();
    for (name, bytes) in &artifacts {
        let temporary = output_dir.join(format!(".{name}.{nonce}.tmp"));
        fs::write(&temporary, bytes)
            .map_err(|error| format!("write {}: {error}", temporary.display()))?;
        staged.push((temporary, output_dir.join(name)));
    }
    for (temporary, destination) in staged {
        fs::rename(&temporary, &destination)
            .map_err(|error| format!("rename {}: {error}", destination.display()))?;
        println!(
            "package: {} ({} bytes)",
            destination.display(),
            fs::metadata(&destination)
                .map_err(|error| error.to_string())?
                .len()
        );
    }
    println!(
        "package: {} deterministic artifacts written",
        artifacts.len()
    );
    Ok(())
}

fn build_deb(
    version: &str,
    architecture: &str,
    depends: Option<&str>,
    binary: &[u8],
    license: &[u8],
) -> Result<Vec<u8>, String> {
    let installed_size = binary.len().div_ceil(1024) + license.len().div_ceil(1024);
    let mut control = format!(
        "Package: {PACKAGE_NAME}\nVersion: {version}\nSection: video\nPriority: optional\nArchitecture: {architecture}\nMaintainer: {MAINTAINER}\nInstalled-Size: {installed_size}\n"
    );
    if let Some(depends) = depends {
        control.push_str(&format!("Depends: {depends}\n"));
    }
    control.push_str(&format!(
        "Homepage: {HOMEPAGE}\nDescription: {DESCRIPTION}\n{LONG_DESCRIPTION}"
    ));
    let bin_md5 = md5_hex(binary);
    let license_md5 = md5_hex(license);
    let md5sums = format!(
        "{bin_md5}  usr/bin/{PACKAGE_NAME}\n{license_md5}  usr/share/doc/{PACKAGE_NAME}/copyright\n"
    );

    let control_entries = vec![
        TarEntry::directory("./"),
        TarEntry::file("./control", 0o644, control.as_bytes()),
        TarEntry::file("./md5sums", 0o644, md5sums.as_bytes()),
    ];
    let doc_dir = format!("./usr/share/doc/{PACKAGE_NAME}");
    let doc_dir_entry = format!("{doc_dir}/");
    let bin_path = format!("./usr/bin/{PACKAGE_NAME}");
    let copyright_path = format!("{doc_dir}/copyright");
    let data_entries = vec![
        TarEntry::directory("./"),
        TarEntry::directory("./usr/"),
        TarEntry::directory("./usr/bin/"),
        TarEntry::file(&bin_path, 0o755, binary),
        TarEntry::directory("./usr/share/"),
        TarEntry::directory("./usr/share/doc/"),
        TarEntry::directory(&doc_dir_entry),
        TarEntry::file(&copyright_path, 0o644, license),
    ];
    let control_tar = build_tar(&control_entries)?;
    let data_tar = build_tar(&data_entries)?;
    let control_gz = gzip_stored(&control_tar);
    let data_gz = gzip_stored(&data_tar);

    let mut deb = Vec::new();
    deb.extend_from_slice(b"!<arch>\n");
    ar_member(&mut deb, "debian-binary", b"2.0\n")?;
    ar_member(&mut deb, "control.tar.gz", &control_gz)?;
    ar_member(&mut deb, "data.tar.gz", &data_gz)?;
    Ok(deb)
}

struct TarEntry<'a> {
    path: &'a str,
    mode: u32,
    data: &'a [u8],
    directory: bool,
}

impl<'a> TarEntry<'a> {
    fn directory(path: &'a str) -> Self {
        Self {
            path,
            mode: 0o755,
            data: &[],
            directory: true,
        }
    }

    fn file(path: &'a str, mode: u32, data: &'a [u8]) -> Self {
        Self {
            path,
            mode,
            data,
            directory: false,
        }
    }
}

fn build_tar(entries: &[TarEntry<'_>]) -> Result<Vec<u8>, String> {
    let mut tar = Vec::new();
    for entry in entries {
        tar.extend_from_slice(&tar_header(entry)?);
        tar.extend_from_slice(entry.data);
        let padding = (512 - entry.data.len() % 512) % 512;
        tar.resize(tar.len() + padding, 0);
    }
    tar.resize(tar.len() + 1024, 0);
    Ok(tar)
}

fn tar_header(entry: &TarEntry<'_>) -> Result<[u8; 512], String> {
    if entry.path.is_empty() || entry.path.len() > 100 || !entry.path.is_ascii() {
        return Err(format!(
            "tar path `{}` is invalid or exceeds 100 bytes",
            entry.path
        ));
    }
    if entry.data.len() > 0o77_777_777_777 {
        return Err(format!(
            "tar entry `{}` exceeds the ustar size limit",
            entry.path
        ));
    }
    let mut header = [0_u8; 512];
    write_field(&mut header[0..100], entry.path.as_bytes())?;
    write_octal(&mut header[100..108], u64::from(entry.mode), 7)?;
    write_octal(&mut header[108..116], 0, 7)?;
    write_octal(&mut header[116..124], 0, 7)?;
    write_octal(&mut header[124..136], entry.data.len() as u64, 11)?;
    write_octal(&mut header[136..148], FIXED_MTIME, 11)?;
    header[148..156].fill(b' ');
    header[156] = if entry.directory { b'5' } else { b'0' };
    header[257..263].copy_from_slice(b"ustar\0");
    header[263..265].copy_from_slice(b"00");
    write_octal(&mut header[329..337], 0, 7)?;
    write_octal(&mut header[337..345], 0, 7)?;
    let checksum: u32 = header.iter().map(|byte| u32::from(*byte)).sum();
    let checksum = format!("{checksum:06o}\0 ");
    header[148..156].copy_from_slice(checksum.as_bytes());
    Ok(header)
}

fn write_field(slot: &mut [u8], value: &[u8]) -> Result<(), String> {
    if value.len() > slot.len() {
        return Err("tar field overflow".into());
    }
    slot[..value.len()].copy_from_slice(value);
    Ok(())
}

fn write_octal(slot: &mut [u8], value: u64, digits: usize) -> Result<(), String> {
    if slot.len() != digits + 1 || digits > 11 {
        return Err("invalid tar octal field".into());
    }
    let text = format!("{value:0digits$o}");
    if text.len() > digits {
        return Err("tar numeric value does not fit".into());
    }
    slot[..digits].copy_from_slice(text.as_bytes());
    slot[digits] = 0;
    Ok(())
}

fn ar_header(name: &str, size: usize) -> Result<[u8; 60], String> {
    if name.is_empty() || name.len() > 16 || !name.is_ascii() {
        return Err("invalid ar member name".into());
    }
    let mut header = [b' '; 60];
    header[..name.len()].copy_from_slice(name.as_bytes());
    header[16..28].copy_from_slice(b"0           ");
    header[28..34].copy_from_slice(b"0     ");
    header[34..40].copy_from_slice(b"0     ");
    header[40..48].copy_from_slice(b"100644  ");
    let size_text = format!("{size:<10}");
    if size_text.len() != 10 {
        return Err("ar member exceeds the classic size field".into());
    }
    header[48..58].copy_from_slice(size_text.as_bytes());
    header[58..60].copy_from_slice(b"`\n");
    Ok(header)
}

fn ar_member(archive: &mut Vec<u8>, name: &str, data: &[u8]) -> Result<(), String> {
    archive.extend_from_slice(&ar_header(name, data.len())?);
    archive.extend_from_slice(data);
    if data.len() % 2 == 1 {
        archive.push(b'\n');
    }
    Ok(())
}

fn gzip_stored(data: &[u8]) -> Vec<u8> {
    let mut output = vec![0x1f, 0x8b, 8, 0, 0, 0, 0, 0, 0, 3];
    let chunks = data.chunks(65_535);
    if data.is_empty() {
        output.extend_from_slice(&[1, 0, 0, 0xff, 0xff]);
    }
    let chunk_count = chunks.len();
    for (index, chunk) in chunks.enumerate() {
        let length = chunk.len() as u16;
        let final_block = index + 1 == chunk_count;
        output.push(u8::from(final_block));
        output.extend_from_slice(&length.to_le_bytes());
        output.extend_from_slice(&(!length).to_le_bytes());
        output.extend_from_slice(chunk);
    }
    output.extend_from_slice(&crc32(data).to_le_bytes());
    output.extend_from_slice(&(data.len() as u32).to_le_bytes());
    output
}

fn crc32(data: &[u8]) -> u32 {
    let mut crc = 0xffff_ffff_u32;
    for byte in data {
        crc ^= u32::from(*byte);
        for _ in 0..8 {
            let mask = (crc & 1).wrapping_neg();
            crc = (crc >> 1) ^ (0xedb8_8320 & mask);
        }
    }
    !crc
}

fn md5_hex(data: &[u8]) -> String {
    const SHIFT: [u32; 64] = [
        7, 12, 17, 22, 7, 12, 17, 22, 7, 12, 17, 22, 7, 12, 17, 22, 5, 9, 14, 20, 5, 9, 14, 20, 5,
        9, 14, 20, 5, 9, 14, 20, 4, 11, 16, 23, 4, 11, 16, 23, 4, 11, 16, 23, 4, 11, 16, 23, 6, 10,
        15, 21, 6, 10, 15, 21, 6, 10, 15, 21, 6, 10, 15, 21,
    ];
    const K: [u32; 64] = [
        0xd76aa478, 0xe8c7b756, 0x242070db, 0xc1bdceee, 0xf57c0faf, 0x4787c62a, 0xa8304613,
        0xfd469501, 0x698098d8, 0x8b44f7af, 0xffff5bb1, 0x895cd7be, 0x6b901122, 0xfd987193,
        0xa679438e, 0x49b40821, 0xf61e2562, 0xc040b340, 0x265e5a51, 0xe9b6c7aa, 0xd62f105d,
        0x02441453, 0xd8a1e681, 0xe7d3fbc8, 0x21e1cde6, 0xc33707d6, 0xf4d50d87, 0x455a14ed,
        0xa9e3e905, 0xfcefa3f8, 0x676f02d9, 0x8d2a4c8a, 0xfffa3942, 0x8771f681, 0x6d9d6122,
        0xfde5380c, 0xa4beea44, 0x4bdecfa9, 0xf6bb4b60, 0xbebfbc70, 0x289b7ec6, 0xeaa127fa,
        0xd4ef3085, 0x04881d05, 0xd9d4d039, 0xe6db99e5, 0x1fa27cf8, 0xc4ac5665, 0xf4292244,
        0x432aff97, 0xab9423a7, 0xfc93a039, 0x655b59c3, 0x8f0ccc92, 0xffeff47d, 0x85845dd1,
        0x6fa87e4f, 0xfe2ce6e0, 0xa3014314, 0x4e0811a1, 0xf7537e82, 0xbd3af235, 0x2ad7d2bb,
        0xeb86d391,
    ];
    let bit_length = (data.len() as u64).wrapping_mul(8);
    let mut padded = data.to_vec();
    padded.push(0x80);
    while padded.len() % 64 != 56 {
        padded.push(0);
    }
    padded.extend_from_slice(&bit_length.to_le_bytes());
    let mut state = [0x6745_2301_u32, 0xefcd_ab89, 0x98ba_dcfe, 0x1032_5476];
    for chunk in padded.as_chunks::<64>().0 {
        let mut words = [0_u32; 16];
        for (slot, word) in words.iter_mut().zip(chunk.as_chunks::<4>().0) {
            *slot = u32::from_le_bytes(*word);
        }
        let [mut a, mut b, mut c, mut d] = state;
        for index in 0..64 {
            let (mix, word_index) = match index {
                0..=15 => ((b & c) | (!b & d), index),
                16..=31 => ((d & b) | (!d & c), (5 * index + 1) % 16),
                32..=47 => (b ^ c ^ d, (3 * index + 5) % 16),
                _ => (c ^ (b | !d), (7 * index) % 16),
            };
            let next = b.wrapping_add(
                a.wrapping_add(mix)
                    .wrapping_add(K[index])
                    .wrapping_add(words[word_index])
                    .rotate_left(SHIFT[index]),
            );
            a = d;
            d = c;
            c = b;
            b = next;
        }
        for (slot, value) in state.iter_mut().zip([a, b, c, d]) {
            *slot = slot.wrapping_add(value);
        }
    }
    let mut output = [0_u8; 16];
    for (slot, value) in output.as_chunks_mut::<4>().0.iter_mut().zip(state) {
        slot.copy_from_slice(&value.to_le_bytes());
    }
    hex(&output)
}

fn sha256(data: &[u8]) -> [u8; 32] {
    const K: [u32; 64] = [
        0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4,
        0xab1c5ed5, 0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe,
        0x9bdc06a7, 0xc19bf174, 0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f,
        0x4a7484aa, 0x5cb0a9dc, 0x76f988da, 0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7,
        0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967, 0x27b70a85, 0x2e1b2138, 0x4d2c6dfc,
        0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85, 0xa2bfe8a1, 0xa81a664b,
        0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070, 0x19a4c116,
        0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3,
        0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7,
        0xc67178f2,
    ];
    let mut state = [
        0x6a09e667_u32,
        0xbb67ae85,
        0x3c6ef372,
        0xa54ff53a,
        0x510e527f,
        0x9b05688c,
        0x1f83d9ab,
        0x5be0cd19,
    ];
    let bit_length = (data.len() as u64).wrapping_mul(8);
    let mut padded = data.to_vec();
    padded.push(0x80);
    while padded.len() % 64 != 56 {
        padded.push(0);
    }
    padded.extend_from_slice(&bit_length.to_be_bytes());
    for chunk in padded.as_chunks::<64>().0 {
        let mut schedule = [0_u32; 64];
        for (slot, word) in schedule.iter_mut().take(16).zip(chunk.as_chunks::<4>().0) {
            *slot = u32::from_be_bytes(*word);
        }
        for index in 16..64 {
            let s0 = schedule[index - 15].rotate_right(7)
                ^ schedule[index - 15].rotate_right(18)
                ^ (schedule[index - 15] >> 3);
            let s1 = schedule[index - 2].rotate_right(17)
                ^ schedule[index - 2].rotate_right(19)
                ^ (schedule[index - 2] >> 10);
            schedule[index] = schedule[index - 16]
                .wrapping_add(s0)
                .wrapping_add(schedule[index - 7])
                .wrapping_add(s1);
        }
        let [mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut h] = state;
        for index in 0..64 {
            let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
            let choose = (e & f) ^ ((!e) & g);
            let temp1 = h
                .wrapping_add(s1)
                .wrapping_add(choose)
                .wrapping_add(K[index])
                .wrapping_add(schedule[index]);
            let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
            let majority = (a & b) ^ (a & c) ^ (b & c);
            let temp2 = s0.wrapping_add(majority);
            h = g;
            g = f;
            f = e;
            e = d.wrapping_add(temp1);
            d = c;
            c = b;
            b = a;
            a = temp1.wrapping_add(temp2);
        }
        for (slot, value) in state.iter_mut().zip([a, b, c, d, e, f, g, h]) {
            *slot = slot.wrapping_add(value);
        }
    }
    let mut output = [0_u8; 32];
    for (slot, value) in output.as_chunks_mut::<4>().0.iter_mut().zip(state) {
        slot.copy_from_slice(&value.to_be_bytes());
    }
    output
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_binaries() -> Vec<Vec<u8>> {
        vec![
            b"\x7fELF-fixture-amd64".to_vec(),
            b"\x7fELF-fixture-arm64".to_vec(),
            b"MZ-fixture-x64".to_vec(),
            b"MZ-fixture-arm64".to_vec(),
        ]
    }

    #[test]
    fn checksum_primitives_match_standard_vectors() {
        assert_eq!(
            hex(&sha256(b"abc")),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        assert_eq!(md5_hex(b"abc"), "900150983cd24fb0d6963f7d28e17f72");
        assert_eq!(crc32(b"123456789"), 0xcbf4_3926);
    }

    #[test]
    fn gzip_stored_round_trips_multiple_blocks() {
        let data = vec![0x5a; 131_073];
        let gzip = gzip_stored(&data);
        assert_eq!(&gzip[..10], &[0x1f, 0x8b, 8, 0, 0, 0, 0, 0, 0, 3]);
        let trailer = &gzip[gzip.len() - 8..];
        assert_eq!(&trailer[..4], &crc32(&data).to_le_bytes());
        assert_eq!(&trailer[4..], &(data.len() as u32).to_le_bytes());
        let mut position = 10_usize;
        let mut recovered = Vec::new();
        while position < gzip.len() - 8 {
            let block = &gzip[position..];
            let length = u16::from_le_bytes([block[1], block[2]]);
            assert_eq!(
                u16::from_le_bytes([block[3], block[4]]),
                !length,
                "stored block complement"
            );
            recovered.extend_from_slice(&block[5..5 + length as usize]);
            position += 5 + length as usize;
            if block[0] & 1 != 0 {
                break;
            }
        }
        assert_eq!(recovered, data);
    }

    #[test]
    fn deb_archive_is_exact_and_fixed_metadata() {
        let binaries = sample_binaries();
        let license = b"GPL-3.0-only\n";
        let first = build_deb(
            "0.1.0",
            "amd64",
            Some("libc6 (>= 2.17)"),
            &binaries[0],
            license,
        )
        .unwrap();
        let second = build_deb(
            "0.1.0",
            "amd64",
            Some("libc6 (>= 2.17)"),
            &binaries[0],
            license,
        )
        .unwrap();
        assert_eq!(first, second);
        assert!(first.starts_with(b"!<arch>\n"));
        assert!(first.windows(13).any(|window| window == b"debian-binary"));
        assert!(first.windows(14).any(|window| window == b"control.tar.gz"));
        assert!(first.windows(11).any(|window| window == b"data.tar.gz"));
        let text = String::from_utf8_lossy(&first);
        assert!(text.contains("Package: liucast\n"));
        assert!(text.contains("Architecture: amd64\n"));
        assert!(text.contains("Maintainer: AmeliaDi <AmeliaDi@users.noreply.github.com>\n"));
        let arm = build_deb("0.1.0", "arm64", None, &binaries[1], license).unwrap();
        let arm_text = String::from_utf8_lossy(&arm);
        assert!(arm_text.contains("Architecture: arm64\n"));
        assert!(!arm_text.contains("Depends:"));
    }

    #[test]
    fn package_writes_deterministic_artifacts_and_sorted_sha256sums() {
        let directory = env::temp_dir().join(format!(
            "liucast-xtask-package-test-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default()
                .as_nanos()
        ));
        let binaries = sample_binaries();
        let license = b"license";
        package_binaries("9.8.7", license, &binaries, &directory).unwrap();
        let expected = [
            "liucast_9.8.7_amd64.deb",
            "liucast_9.8.7_arm64.deb",
            "liucast_9.8.7_windows_arm64.exe",
            "liucast_9.8.7_windows_x64.exe",
            "SHA256SUMS.txt",
        ];
        let mut snapshot = Vec::new();
        for name in expected {
            let path = directory.join(name);
            snapshot.push(fs::read(&path).unwrap());
        }
        let sums = String::from_utf8(snapshot[4].clone()).unwrap();
        let lines = sums.lines().collect::<Vec<_>>();
        assert_eq!(lines.len(), 4);
        let names = lines
            .iter()
            .map(|line| line.split_once("  ").unwrap().1)
            .collect::<Vec<_>>();
        assert_eq!(
            names,
            vec![
                "liucast_9.8.7_amd64.deb",
                "liucast_9.8.7_arm64.deb",
                "liucast_9.8.7_windows_arm64.exe",
                "liucast_9.8.7_windows_x64.exe",
            ]
        );
        for (line, artifact) in lines.iter().zip(&snapshot[..4]) {
            let (digest, _) = line.split_once("  ").unwrap();
            assert_eq!(digest, hex(&sha256(artifact)));
        }
        package_binaries("9.8.7", license, &binaries, &directory).unwrap();
        for (name, expected_bytes) in expected.iter().zip(snapshot) {
            assert_eq!(fs::read(directory.join(name)).unwrap(), expected_bytes);
        }
        let _ = fs::remove_dir_all(directory);
    }

    #[test]
    fn rejects_bad_binary_headers_and_invalid_versions() {
        let target = &TARGETS[0];
        assert!(validate_binary(target, b"MZwrong").is_err());
        assert!(validate_binary(target, b"\x7fELF").is_ok());
        let root =
            env::temp_dir().join(format!("liucast-xtask-version-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).unwrap();
        fs::write(
            root.join("Cargo.toml"),
            "[workspace.package]\nversion = \"1.2.3\"\n",
        )
        .unwrap();
        assert_eq!(workspace_version(&root).unwrap(), "1.2.3");
        fs::write(
            root.join("Cargo.toml"),
            "[workspace.package]\nversion = \"bad version\"\n",
        )
        .unwrap();
        assert!(workspace_version(&root).is_err());
        let _ = fs::remove_dir_all(root);
    }
}
