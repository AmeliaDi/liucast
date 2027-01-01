use std::{collections::BTreeMap, fs, path::Path};

fn mask(source: &str) -> Vec<u8> {
    let bytes = source.as_bytes();
    let mut result = bytes.to_vec();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i..].starts_with(b"//") {
            while i < bytes.len() && bytes[i] != b'\n' {
                result[i] = b' ';
                i += 1;
            }
        } else if bytes[i..].starts_with(b"/*") {
            let mut depth = 1;
            result[i..i + 2].fill(b' ');
            i += 2;
            while i < bytes.len() && depth > 0 {
                if bytes[i..].starts_with(b"/*") {
                    depth += 1;
                    result[i..i + 2].fill(b' ');
                    i += 2;
                } else if bytes[i..].starts_with(b"*/") {
                    depth -= 1;
                    result[i..i + 2].fill(b' ');
                    i += 2;
                } else {
                    if bytes[i] != b'\n' {
                        result[i] = b' ';
                    }
                    i += 1;
                }
            }
        } else if bytes[i] == b'"' {
            i += 1;
            while i < bytes.len() {
                if bytes[i] == b'"' {
                    i += 1;
                    break;
                }
                if bytes[i] == b'\\' {
                    result[i] = b' ';
                    i += 1;
                }
                if i < bytes.len() {
                    if bytes[i] != b'\n' {
                        result[i] = b' ';
                    }
                    i += 1;
                }
            }
        } else {
            i += 1;
        }
    }
    result
}

fn count(source: &str) -> usize {
    let mut bytes = mask(source);
    let mut offset = 0;
    let mut ranges = Vec::new();
    for line in source.split_inclusive('\n') {
        let text = line.trim_start();
        if text.starts_with("#[cfg(test)]")
            || text.starts_with("#[cfg(any(test, feature = \"test-support\"))]")
            || text.starts_with("#[test]")
            || text.starts_with("test \"")
        {
            let start = if text.starts_with("test \"") {
                offset
            } else {
                offset + line.len()
            };
            let tail = &bytes[start.min(bytes.len())..];
            let brace = tail.iter().position(|c| *c == b'{');
            let semicolon = tail.iter().position(|c| *c == b';');
            if semicolon.is_some_and(|end| brace.is_none_or(|begin| end < begin)) {
                ranges.push((offset, start + semicolon.unwrap() + 1));
            } else if let Some(begin) = brace {
                let mut depth = 0;
                for (end, byte) in bytes.iter().enumerate().skip(start + begin) {
                    match byte {
                        b'{' => depth += 1,
                        b'}' => depth -= 1,
                        _ => {}
                    }
                    if depth == 0 {
                        ranges.push((offset, end + 1));
                        break;
                    }
                }
            }
        }
        offset += line.len();
    }
    for (start, end) in ranges {
        for c in &mut bytes[start..end] {
            if *c != b'\n' {
                *c = b' ';
            }
        }
    }
    bytes
        .split(|c| *c == b'\n')
        .filter(|line| line.iter().any(|c| !c.is_ascii_whitespace()))
        .count()
}

fn walk(path: &Path, totals: &mut BTreeMap<&'static str, usize>) -> Result<(), String> {
    for entry in fs::read_dir(path).map_err(|error| format!("{}: {error}", path.display()))? {
        let entry = entry.map_err(|error| error.to_string())?;
        let name = entry.file_name();
        let name = name.to_string_lossy();
        if [
            "target",
            "tests",
            "benches",
            "examples",
            "generated",
            "vendor",
            ".ok",
        ]
        .contains(&name.as_ref())
        {
            continue;
        }
        let kind = entry.file_type().map_err(|error| error.to_string())?;
        if kind.is_symlink() {
            continue;
        }
        let path = entry.path();
        if kind.is_dir() {
            walk(&path, totals)?;
            continue;
        }
        if name == "package.blood"
            || name == "workspace.blood"
            || name.ends_with("_tests.blood")
            || name.ends_with("_spec.blood")
        {
            continue;
        }
        let language = match path.extension().and_then(|ext| ext.to_str()) {
            Some("rs") => "Rust",
            Some("blood") => "Blood",
            Some("s" | "S" | "asm") => "Assembly",
            _ => continue,
        };
        let source =
            fs::read_to_string(&path).map_err(|error| format!("{}: {error}", path.display()))?;
        *totals.entry(language).or_default() += count(&source);
    }
    Ok(())
}

pub fn command(root: &Path, require_half: bool) -> Result<(), String> {
    let mut totals = BTreeMap::new();
    for folder in ["crates", "blood"] {
        walk(&root.join(folder), &mut totals)?;
    }
    let all: usize = totals.values().sum();
    let blood = totals.get("Blood").copied().unwrap_or(0);
    if all == 0 {
        return Err("no production source found".into());
    }
    for language in ["Rust", "Blood", "Assembly"] {
        println!(
            "{language}: {} production lines",
            totals.get(language).copied().unwrap_or(0)
        );
    }
    println!(
        "Blood: {:.6}% (target >= 50%; lexical count, not AST certification)",
        blood as f64 * 100.0 / all as f64
    );
    println!("Excludes tests, manifests, generated/vendor directories and symlinks; only crates/ and blood/ are traversed.");
    let replace = all.div_ceil(2).saturating_sub(blood);
    println!(
        "At constant total size, replace at least {replace} non-Blood production lines with Blood."
    );
    if require_half && replace != 0 {
        return Err("Blood production share is below 50%".into());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn comments_and_nested_test_modules_are_excluded() {
        assert_eq!(count("// comment\nfn live() {}\n#[cfg(test)]\nmod tests {\n #[test]\n fn check() {}\n}\n"), 1);
        assert_eq!(
            count("/* outer /* inner */ end */\nfn live() {\n let text = \"{not code}\";\n}\n"),
            3
        );
    }
    #[test]
    fn test_only_import_does_not_hide_production_function() {
        assert_eq!(count("#[cfg(test)]\nuse test_util;\nfn live() {}\n"), 1);
        assert_eq!(count("#[cfg(any(test, feature = \"test-support\"))]\npub fn fixture() {}\nfn live() {}\n"), 1);
        assert_eq!(
            count("namespace x\ntest \"a\" {\n assert true\n}\npub fn live() {}\n"),
            2
        );
    }
}
