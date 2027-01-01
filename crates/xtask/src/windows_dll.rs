use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

const DLL_NAME: &str = "liucast_blood_probe.dll";
const REQUIRED_EXPORTS: &[&str] = &[
    "liucast_blood_probe_pure",
    "liucast_blood_studio_layout_v1",
    "liucast_blood_video_pacing_v1",
    "liucast_blood_dag_order_v1",
    "blood_thread_enter",
    "blood_thread_leave",
    "blood_last_trap_code",
    "blood_last_trap_msg",
    "blood_cdylib_last_trap",
];
const MACHINE_X64: u16 = 0x8664;
const MACHINE_ARM64: u16 = 0xAA64;
const MAX_EXPORT_NAMES: usize = 4096;
const MAX_EXPORT_NAME_LENGTH: usize = 512;

pub fn command(arguments: &[String]) -> Result<(), String> {
    let mut target: Option<String> = None;
    let mut release = false;
    let mut no_build = false;
    let mut arguments = arguments.iter();
    while let Some(argument) = arguments.next() {
        match argument.as_str() {
            "--target" => {
                let value = arguments
                    .next()
                    .ok_or_else(|| "--target requires a target triple".to_string())?;
                target = Some(value.clone());
            }
            "--release" => release = true,
            "--no-build" => no_build = true,
            other => {
                return Err(format!(
                    "unknown windows-dll option `{other}`; run `xtask help`"
                ));
            }
        }
    }

    let host = host_target();
    let target = target.unwrap_or_else(|| {
        if host.contains("windows") {
            host.clone()
        } else {
            "x86_64-pc-windows-msvc".to_string()
        }
    });
    let expected_machine = machine_for(&target)
        .ok_or_else(|| format!("unsupported Windows target `{target}`; use *-pc-windows-msvc"))?;
    let root = workspace_root();
    let profile = if release { "release" } else { "debug" };
    let dll_path = root
        .join("target")
        .join(&target)
        .join(profile)
        .join(DLL_NAME);

    if !no_build {
        let mut command = Command::new("cargo");
        if !host.contains("windows") {
            command.arg("xwin");
        }
        command
            .arg("build")
            .arg("-p")
            .arg("liucast-blood")
            .arg("--target")
            .arg(&target);
        if release {
            command.arg("--release");
        }
        command
            .current_dir(&root)
            .env("LIOCAST_BLOOD_SKIP_BUILD", "0");
        println!(
            "windows-dll: building {DLL_NAME} for {target} ({profile}){}",
            if host.contains("windows") {
                ""
            } else {
                " with cargo-xwin"
            }
        );
        let status = command
            .status()
            .map_err(|error| format!("failed to start cargo: {error}"))?;
        if !status.success() {
            return Err(format!("cargo build failed for liucast-blood ({target})"));
        }
    }

    if !dll_path.is_file() {
        return Err(format!(
            "missing {}; the build script skips the DLL when MSVC import libraries are unavailable. \
             Install cargo-xwin or run from a Visual Studio developer prompt so LIB is set, then retry \
             (or force a rebuild with `cargo clean -p liucast-blood`)",
            dll_path.display()
        ));
    }

    let bytes =
        fs::read(&dll_path).map_err(|error| format!("read {}: {error}", dll_path.display()))?;
    let info = parse_pe(&bytes)?;
    if info.machine != expected_machine {
        return Err(format!(
            "{} targets machine {:#06x}, expected {:#06x} for {target}",
            dll_path.display(),
            info.machine,
            expected_machine
        ));
    }
    let missing = missing_exports(&info.exports);
    if !missing.is_empty() {
        return Err(format!(
            "{} is missing required exports: {}",
            dll_path.display(),
            missing.join(", ")
        ));
    }

    let symbol_count = info.export_count();
    println!(
        "windows-dll: {} ({}, machine {:#06x}, {symbol_count} exported names)",
        dll_path.display(),
        target,
        info.machine
    );
    println!(
        "windows-dll: required exports present: {}",
        REQUIRED_EXPORTS.join(", ")
    );
    println!(
        "windows-dll: ship `{DLL_NAME}` next to `liucast.exe` (build.rs already copies it to target/{target}/{profile}/)"
    );
    Ok(())
}

fn workspace_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .and_then(Path::parent)
        .expect("xtask is inside <workspace>/crates/xtask")
        .to_path_buf()
}

fn host_target() -> String {
    Command::new("rustc")
        .arg("-vV")
        .output()
        .ok()
        .and_then(|output| {
            if !output.status.success() {
                return None;
            }
            String::from_utf8_lossy(&output.stdout)
                .lines()
                .find_map(|line| line.strip_prefix("host: ").map(str::to_owned))
        })
        .unwrap_or_else(|| env::consts::ARCH.to_string())
}

fn machine_for(target: &str) -> Option<u16> {
    if !target.contains("windows") {
        return None;
    }
    if target.starts_with("x86_64") {
        Some(MACHINE_X64)
    } else if target.starts_with("aarch64") {
        Some(MACHINE_ARM64)
    } else {
        None
    }
}

fn missing_exports(exports: &[String]) -> Vec<&'static str> {
    REQUIRED_EXPORTS
        .iter()
        .copied()
        .filter(|required| !exports.iter().any(|name| name == required))
        .collect()
}

struct PeInfo {
    machine: u16,
    exports: Vec<String>,
}

impl PeInfo {
    fn export_count(&self) -> usize {
        self.exports.len()
    }
}

struct Section {
    virtual_address: u32,
    virtual_size: u32,
    raw_size: u32,
    raw_pointer: u32,
}

fn parse_pe(bytes: &[u8]) -> Result<PeInfo, String> {
    if bytes.len() < 0x40 || &bytes[..2] != b"MZ" {
        return Err("not a PE file: missing MZ header".into());
    }
    let pe_offset =
        usize::try_from(read_u32(bytes, 0x3C)?).map_err(|_| "PE offset overflow".to_string())?;
    let signature = bytes
        .get(pe_offset..pe_offset + 4)
        .ok_or_else(|| "PE signature is out of range".to_string())?;
    if signature != b"PE\0\0" {
        return Err("not a PE file: missing PE signature".into());
    }
    let coff = pe_offset + 4;
    let machine = read_u16(bytes, coff)?;
    let section_count = usize::from(read_u16(bytes, coff + 2)?);
    let optional_size = usize::from(read_u16(bytes, coff + 16)?);
    let optional = coff + 20;
    let magic = read_u16(bytes, optional)?;
    let data_directory = match magic {
        0x10B => optional + 96,
        0x20B => optional + 112,
        other => return Err(format!("unknown PE optional header magic {other:#06x}")),
    };
    let export_rva = read_u32(bytes, data_directory)?;
    let export_size = read_u32(bytes, data_directory + 4)?;
    let section_table = optional + optional_size;
    let mut sections = Vec::with_capacity(section_count);
    for index in 0..section_count {
        let header = section_table
            .checked_add(index * 40)
            .ok_or_else(|| "section table overflow".to_string())?;
        sections.push(Section {
            virtual_size: read_u32(bytes, header + 8)?,
            virtual_address: read_u32(bytes, header + 12)?,
            raw_size: read_u32(bytes, header + 16)?,
            raw_pointer: read_u32(bytes, header + 20)?,
        });
    }
    if export_rva == 0 || export_size == 0 {
        return Ok(PeInfo {
            machine,
            exports: Vec::new(),
        });
    }
    let export_offset = rva_to_offset(&sections, export_rva, bytes.len())?;
    let name_count = usize::try_from(read_u32(bytes, export_offset + 24)?)
        .map_err(|_| "export name count overflow".to_string())?;
    if name_count > MAX_EXPORT_NAMES {
        return Err(format!(
            "PE export name count {name_count} exceeds the internal limit"
        ));
    }
    let names_array = rva_to_offset(&sections, read_u32(bytes, export_offset + 32)?, bytes.len())?;
    let mut exports = Vec::with_capacity(name_count);
    for index in 0..name_count {
        let entry = names_array
            .checked_add(index * 4)
            .ok_or_else(|| "export name table overflow".to_string())?;
        let name_offset = rva_to_offset(&sections, read_u32(bytes, entry)?, bytes.len())?;
        exports.push(read_c_string(bytes, name_offset)?);
    }
    Ok(PeInfo { machine, exports })
}

fn rva_to_offset(sections: &[Section], rva: u32, file_len: usize) -> Result<usize, String> {
    for section in sections {
        let span = section.virtual_size.max(section.raw_size);
        let end = section
            .virtual_address
            .checked_add(span)
            .ok_or_else(|| "section virtual range overflow".to_string())?;
        if rva >= section.virtual_address && rva < end {
            let delta = rva - section.virtual_address;
            if delta >= section.raw_size {
                return Err(format!("RVA {rva:#x} points to uninitialized section data"));
            }
            let offset = section
                .raw_pointer
                .checked_add(delta)
                .ok_or_else(|| "RVA file offset overflow".to_string())?;
            let offset = usize::try_from(offset).map_err(|_| "RVA offset overflow".to_string())?;
            if offset >= file_len {
                return Err(format!("RVA {rva:#x} maps past the end of the file"));
            }
            return Ok(offset);
        }
    }
    Err(format!("RVA {rva:#x} is not mapped by any PE section"))
}

fn read_c_string(bytes: &[u8], offset: usize) -> Result<String, String> {
    if offset >= bytes.len() {
        return Err("export name offset is out of range".into());
    }
    let limit = (offset + MAX_EXPORT_NAME_LENGTH).min(bytes.len());
    let slice = &bytes[offset..limit];
    let end = slice
        .iter()
        .position(|byte| *byte == 0)
        .ok_or_else(|| "unterminated export name".to_string())?;
    Ok(String::from_utf8_lossy(&slice[..end]).into_owned())
}

fn read_u16(bytes: &[u8], offset: usize) -> Result<u16, String> {
    let slice = bytes
        .get(offset..offset + 2)
        .ok_or_else(|| format!("read past end of file at {offset:#x}"))?;
    Ok(u16::from_le_bytes([slice[0], slice[1]]))
}

fn read_u32(bytes: &[u8], offset: usize) -> Result<u32, String> {
    let slice = bytes
        .get(offset..offset + 4)
        .ok_or_else(|| format!("read past end of file at {offset:#x}"))?;
    Ok(u32::from_le_bytes([slice[0], slice[1], slice[2], slice[3]]))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn minimal_pe(exports: &[&str]) -> Vec<u8> {
        let mut bytes = vec![0u8; 0x800];
        bytes[..2].copy_from_slice(b"MZ");
        bytes[0x3C..0x40].copy_from_slice(&0x80u32.to_le_bytes());
        let pe = 0x80usize;
        bytes[pe..pe + 4].copy_from_slice(b"PE\0\0");
        let coff = pe + 4;
        bytes[coff..coff + 2].copy_from_slice(&MACHINE_X64.to_le_bytes());
        bytes[coff + 2..coff + 4].copy_from_slice(&1u16.to_le_bytes());
        bytes[coff + 16..coff + 18].copy_from_slice(&0xF0u16.to_le_bytes());
        let optional = coff + 20;
        bytes[optional..optional + 2].copy_from_slice(&0x20Bu16.to_le_bytes());
        let data_directory = optional + 112;
        bytes[data_directory..data_directory + 4].copy_from_slice(&0x1000u32.to_le_bytes());
        bytes[data_directory + 4..data_directory + 8].copy_from_slice(&0x400u32.to_le_bytes());
        let section = optional + 0xF0;
        bytes[section..section + 6].copy_from_slice(b".edata");
        bytes[section + 8..section + 12].copy_from_slice(&0x400u32.to_le_bytes());
        bytes[section + 12..section + 16].copy_from_slice(&0x1000u32.to_le_bytes());
        bytes[section + 16..section + 20].copy_from_slice(&0x400u32.to_le_bytes());
        bytes[section + 20..section + 24].copy_from_slice(&0x400u32.to_le_bytes());
        let raw = 0x400usize;
        bytes[raw + 24..raw + 28].copy_from_slice(&(exports.len() as u32).to_le_bytes());
        bytes[raw + 32..raw + 36].copy_from_slice(&0x1040u32.to_le_bytes());
        let mut string_cursor = 0x80usize;
        for (index, name) in exports.iter().enumerate() {
            let name_rva = 0x1000 + string_cursor as u32;
            let entry = raw + 0x40 + index * 4;
            bytes[entry..entry + 4].copy_from_slice(&name_rva.to_le_bytes());
            let name_raw = raw + string_cursor;
            bytes[name_raw..name_raw + name.len()].copy_from_slice(name.as_bytes());
            string_cursor += name.len() + 1;
        }
        bytes
    }

    #[test]
    fn rejects_non_pe_and_truncated_files() {
        assert!(parse_pe(b"not a pe").is_err());
        assert!(parse_pe(&minimal_pe(&[])[..0x100]).is_err());
    }

    #[test]
    fn parses_machine_and_export_names() {
        let bytes = minimal_pe(&["liucast_blood_probe_pure", "blood_thread_enter"]);
        let info = parse_pe(&bytes).expect("valid synthetic PE");
        assert_eq!(info.machine, MACHINE_X64);
        assert_eq!(
            info.exports,
            vec![
                "liucast_blood_probe_pure".to_string(),
                "blood_thread_enter".to_string()
            ]
        );
    }

    #[test]
    fn reports_missing_required_exports() {
        let exports = vec!["liucast_blood_probe_pure".to_string()];
        let missing = missing_exports(&exports);
        assert!(!missing.contains(&"liucast_blood_probe_pure"));
        assert!(missing.contains(&"blood_thread_enter"));
        assert!(missing_exports(
            &REQUIRED_EXPORTS
                .iter()
                .map(|name| (*name).to_string())
                .collect::<Vec<_>>()
        )
        .is_empty());
    }

    #[test]
    fn maps_only_x86_64_and_aarch64_windows_targets() {
        assert_eq!(machine_for("x86_64-pc-windows-msvc"), Some(MACHINE_X64));
        assert_eq!(machine_for("aarch64-pc-windows-msvc"), Some(MACHINE_ARM64));
        assert_eq!(machine_for("x86_64-unknown-linux-gnu"), None);
    }
}
