//! Exact fragment subset; unsupported syntax is never sent to a driver.

use liucast_blood::{BloodError, FragmentLanguage};

pub(crate) fn compile(language: &str, source: &str) -> Result<Vec<u32>, String> {
    if source.len() > 256 {
        return Err("shader exceeds 256 bytes".into());
    }
    let language = match language {
        "liucast" => FragmentLanguage::LiuCast,
        "wgsl" => FragmentLanguage::Wgsl,
        "glsl" => FragmentLanguage::Glsl,
        _ => return Err("unknown shader language".into()),
    };
    liucast_blood::compile_fragment(language, source).map_err(|error| match error {
        BloodError::BloodStatus(4) if language == FragmentLanguage::LiuCast => {
            "invalid shader instruction".into()
        }
        BloodError::BloodStatus(4) => "unsupported fragment signature or expression".into(),
        BloodError::BloodStatus(5) => "shader exceeds 8 instructions".into(),
        BloodError::BloodStatus(6) => "opacity must be 0..255".into(),
        error => format!("Blood fragment compiler: {error}"),
    })
}

#[cfg(test)]
mod tests {
    use super::compile;

    #[test]
    fn liucast_program_preserves_opacity_and_instruction_boundaries() {
        assert_eq!(
            compile("liucast", " invert; opacity\u{a0}+0255; gray; opacity 0 "),
            Ok(vec![0, 511, 1, 256])
        );
        assert_eq!(compile("liucast", &["gray"; 8].join(";")), Ok(vec![1; 8]));
        for source in [
            "invert;",
            "gray; ;invert",
            "opacity255",
            "opacity 2 55",
            "opacity -1",
            "opacity +",
            "opacity 256",
            "invert gray",
        ] {
            assert!(compile("liucast", source).is_err(), "{source}");
        }
        assert_eq!(
            compile("liucast", &["gray"; 9].join(";")),
            Err("shader exceeds 8 instructions".into())
        );
    }

    #[test]
    fn fragment_subset_compiles_only_exact_safe_expressions() {
        assert_eq!(
            compile("wgsl", "fn shade(p: vec4f) -> vec4f { return p.bgra; }"),
            Ok(vec![2])
        );
        assert_eq!(
            compile(
                "glsl",
                "vec4 shade(vec4 p) { return vec4(vec3(1.0) - p.rgb, p.a); }"
            ),
            Ok(vec![0])
        );
        assert_eq!(
            compile("wgsl", "\tfn shade(p:vec4f)->vec4f{return p;}\n"),
            Ok(vec![])
        );
        for source in [
            "f n shade(p: vec4f) -> vec4f { return p; }",
            "fn shade(p: vec4f) - > vec4f { return p; }",
            "fn shade(p: vec4f) -> vec4f { loop {} return p; }",
            "fn shade(p: vec4f) -> vec4f { return sample(p); }",
            "fn shade(p: vec4f) -> vec4f { return vec4f(vec3f(1 . 0)-p.rgb,p.a); }",
            "fnshade(p: vec4f) -> vec4f { return p; }",
            "fn shade(p: vec4f) -> vec4f { returnp; }",
            "fn shade(p: vec4f) -> vec4f { return p; } extra",
        ] {
            assert!(compile("wgsl", source).is_err(), "{source}");
        }
    }
}
