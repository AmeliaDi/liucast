use super::{
    compile, preflight, Body, DagMedia, Definition, Error, Input, Kernel, Link, Output, Plan,
};
use liucast_encoding::{parse_json, to_json, JsonValue};
use std::collections::{btree_map::Entry, BTreeMap};
use std::num::NonZeroU8;

const HEADER: &str = "LIUCAST-TYPED-DAG 1\n";
const MAX_BYTES: usize = 8 * 1024 * 1024;

#[derive(Debug, Eq, PartialEq)]
pub enum ArchiveError {
    Format,
    Bounds,
    Graph(Error),
}

impl std::fmt::Display for ArchiveError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Format => f.write_str("archivo de DAG tipado: formato invalido"),
            Self::Bounds => f.write_str("archivo de DAG tipado: limites excedidos"),
            Self::Graph(error) => write!(f, "archivo de DAG tipado: {error:?}"),
        }
    }
}

impl std::error::Error for ArchiveError {}

/// A strict graph and its reusable macro library, independent of Studio layout.
#[derive(Debug, Default, Eq, PartialEq)]
pub struct Archive {
    pub root: Body,
    pub definitions: BTreeMap<u32, Definition>,
}

impl Archive {
    pub fn has_header(text: &str) -> bool {
        text.starts_with(HEADER)
    }

    pub fn compile(&self) -> Result<Plan, Error> {
        preflight(&self.root, &self.definitions)?;
        compile(&self.root, &self.definitions)
    }

    pub fn encode(&self) -> Result<String, ArchiveError> {
        if self.definitions.len() > 4096 {
            return Err(ArchiveError::Bounds);
        }
        let definitions = self
            .definitions
            .iter()
            .map(|(&id, def)| {
                if def.inputs.len() > 256 || def.outputs.len() > 256 {
                    return Err(ArchiveError::Bounds);
                }
                Ok(JsonValue::Array(vec![
                    number(id),
                    encode_body(&def.body)?,
                    JsonValue::Array(
                        def.inputs
                            .iter()
                            .map(|&media| number(media_code(media)))
                            .collect(),
                    ),
                    JsonValue::Array(
                        def.outputs
                            .iter()
                            .map(|&(media, source)| {
                                JsonValue::Array(vec![
                                    number(media_code(media)),
                                    encode_output(source),
                                ])
                            })
                            .collect(),
                    ),
                ]))
            })
            .collect::<Result<Vec<_>, _>>()?;
        let value = JsonValue::Array(vec![
            encode_body(&self.root)?,
            JsonValue::Array(definitions),
        ]);
        let text = to_json(&value).map_err(|_| ArchiveError::Format)?;
        if HEADER.len() + text.len() + 1 > MAX_BYTES {
            return Err(ArchiveError::Bounds);
        }
        Ok(format!("{HEADER}{text}\n"))
    }

    /// Compiles instantiated definitions before returning a usable archive.
    /// Also checks references and recursion in unused definitions; their media
    /// connections are validated when instantiated.
    pub fn decode(text: &str) -> Result<(Self, Plan), ArchiveError> {
        if text.len() > MAX_BYTES {
            return Err(ArchiveError::Bounds);
        }
        let text = text.strip_prefix(HEADER).ok_or(ArchiveError::Format)?;
        let value = parse_json(text).map_err(|_| ArchiveError::Format)?;
        let [root, definitions] = tuple(&value)?;
        let definitions = map_entries(array(definitions, 4096)?, |row| {
            let [id, body, inputs, outputs] = tuple(row)?;
            let inputs = array(inputs, 256)?
                .iter()
                .map(decode_media)
                .collect::<Result<_, _>>()?;
            let outputs = array(outputs, 256)?
                .iter()
                .map(|row| {
                    let [media, source] = tuple(row)?;
                    Ok((decode_media(media)?, decode_output(source)?))
                })
                .collect::<Result<_, _>>()?;
            Ok((
                word(id)?,
                Definition {
                    body: decode_body(body)?,
                    inputs,
                    outputs,
                },
            ))
        })?;
        let archive = Self {
            root: decode_body(root)?,
            definitions,
        };
        let plan = archive.compile().map_err(ArchiveError::Graph)?;
        Ok((archive, plan))
    }
}

fn encode_body(body: &Body) -> Result<JsonValue, ArchiveError> {
    if body.nodes.len() > 4096 || body.instances.len() > 4096 || body.links.len() > 65536 {
        return Err(ArchiveError::Bounds);
    }
    let nodes = body
        .nodes
        .iter()
        .map(|(&id, &kernel)| {
            let opcode = kernel
                .opcode()
                .map_err(|error| ArchiveError::Graph(Error::Plan(error)))?;
            let channels = match kernel {
                Kernel::AudioMix { channels, .. } => u32::from(channels.get()),
                _ => 0,
            };
            Ok(words([id, opcode, channels]))
        })
        .collect::<Result<_, _>>()?;
    let instances = body
        .instances
        .iter()
        .map(|(&id, &definition)| words([id, definition]))
        .collect();
    let links = body
        .links
        .iter()
        .map(|link| {
            let input = match link.to {
                Input::Node { id, port } => words([0, id, u32::from(port)]),
                Input::Instance { id, port } => words([2, id, u32::from(port)]),
            };
            JsonValue::Array(vec![encode_output(link.from), input])
        })
        .collect();
    Ok(JsonValue::Array(vec![
        JsonValue::Array(nodes),
        JsonValue::Array(instances),
        JsonValue::Array(links),
    ]))
}

fn decode_body(value: &JsonValue) -> Result<Body, ArchiveError> {
    let [nodes, instances, links] = tuple(value)?;
    let nodes = map_entries(array(nodes, 4096)?, |row| {
        let [id, opcode, channels] = tuple(row)?;
        Ok((word(id)?, decode_kernel(word(opcode)?, byte(channels)?)?))
    })?;
    let instances = map_entries(array(instances, 4096)?, |row| {
        let [id, definition] = tuple(row)?;
        Ok((word(id)?, word(definition)?))
    })?;
    let links = array(links, 65536)?
        .iter()
        .map(|row| {
            let [from, to] = tuple(row)?;
            let [kind, id, port] = tuple(to)?;
            let (id, port) = (word(id)?, byte(port)?);
            let to = match word(kind)? {
                0 => Input::Node { id, port },
                2 => Input::Instance { id, port },
                _ => return Err(ArchiveError::Format),
            };
            Ok(Link {
                from: decode_output(from)?,
                to,
            })
        })
        .collect::<Result<_, _>>()?;
    Ok(Body {
        nodes,
        instances,
        links,
    })
}

fn decode_kernel(code: u32, channels: u8) -> Result<Kernel, ArchiveError> {
    use Kernel::*;
    if (20..=27).contains(&code) {
        return Ok(AudioMix {
            inputs: NonZeroU8::new((code - 19) as u8).ok_or(ArchiveError::Format)?,
            channels: NonZeroU8::new(channels).ok_or(ArchiveError::Format)?,
        });
    }
    if channels != 0 {
        return Err(ArchiveError::Format);
    }
    Ok(match code {
        0 => VideoSource,
        1 => AudioSource,
        2 => MatteSource,
        3 => Transform,
        4 => Filter,
        5 => Lut1d,
        6 => Lut3d,
        7 => ChromaKey,
        8 => LumaKey,
        9 => Mask,
        10 => GpuTransition,
        11 => AudioBus,
        12 => EncodeVideo,
        13 => EncodeAudio,
        14 => Muxer,
        15 => Output,
        16 => Replay,
        17 => SceneVideo,
        18 => KeyAlpha,
        28..=33 => Boundary(media_from_code(code - 27)?),
        _ => return Err(ArchiveError::Format),
    })
}

fn encode_output(source: Output) -> JsonValue {
    match source {
        Output::Node(id) => words([0, id, 0]),
        Output::Input(port) => words([1, 0, u32::from(port)]),
        Output::Instance { id, port } => words([2, id, u32::from(port)]),
    }
}

fn decode_output(value: &JsonValue) -> Result<Output, ArchiveError> {
    let [kind, id, port] = tuple(value)?;
    let (id, port) = (word(id)?, byte(port)?);
    match word(kind)? {
        0 if port == 0 => Ok(Output::Node(id)),
        1 if id == 0 => Ok(Output::Input(port)),
        2 => Ok(Output::Instance { id, port }),
        _ => Err(ArchiveError::Format),
    }
}

fn media_code(media: DagMedia) -> u32 {
    match media {
        DagMedia::Video => 1,
        DagMedia::Audio => 2,
        DagMedia::Matte => 3,
        DagMedia::EncodedVideo => 4,
        DagMedia::EncodedAudio => 5,
        DagMedia::Muxed => 6,
    }
}

fn media_from_code(code: u32) -> Result<DagMedia, ArchiveError> {
    Ok(match code {
        1 => DagMedia::Video,
        2 => DagMedia::Audio,
        3 => DagMedia::Matte,
        4 => DagMedia::EncodedVideo,
        5 => DagMedia::EncodedAudio,
        6 => DagMedia::Muxed,
        _ => return Err(ArchiveError::Format),
    })
}

fn decode_media(value: &JsonValue) -> Result<DagMedia, ArchiveError> {
    media_from_code(word(value)?)
}

fn number(value: u32) -> JsonValue {
    JsonValue::Number(f64::from(value))
}

fn words<const N: usize>(values: [u32; N]) -> JsonValue {
    JsonValue::Array(values.into_iter().map(number).collect())
}

fn word(value: &JsonValue) -> Result<u32, ArchiveError> {
    crate::json_u64(value)
        .and_then(|n| u32::try_from(n).ok())
        .ok_or(ArchiveError::Format)
}

fn byte(value: &JsonValue) -> Result<u8, ArchiveError> {
    u8::try_from(word(value)?).map_err(|_| ArchiveError::Format)
}

fn array(value: &JsonValue, max: usize) -> Result<&[JsonValue], ArchiveError> {
    match value {
        JsonValue::Array(values) if values.len() <= max => Ok(values),
        JsonValue::Array(_) => Err(ArchiveError::Bounds),
        _ => Err(ArchiveError::Format),
    }
}

fn tuple<const N: usize>(value: &JsonValue) -> Result<&[JsonValue; N], ArchiveError> {
    array(value, usize::MAX)?
        .try_into()
        .map_err(|_| ArchiveError::Format)
}

fn map_entries<T>(
    rows: &[JsonValue],
    read: impl Fn(&JsonValue) -> Result<(u32, T), ArchiveError>,
) -> Result<BTreeMap<u32, T>, ArchiveError> {
    let mut map = BTreeMap::new();
    for row in rows {
        let (id, value) = read(row)?;
        match map.entry(id) {
            Entry::Vacant(entry) => {
                entry.insert(value);
            }
            Entry::Occupied(_) => return Err(ArchiveError::Format),
        }
    }
    Ok(map)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn small_archive_rejects_excessive_expansion_of_empty_macros() {
        let mut archive = Archive::default();
        for id in 0..12 {
            let mut body = Body::default();
            if id > 0 {
                body.instances.extend([(0, id - 1), (1, id - 1)]);
            }
            archive.definitions.insert(
                id,
                Definition {
                    body,
                    inputs: vec![],
                    outputs: vec![],
                },
            );
        }
        archive.root.instances.insert(0, 11);
        assert!(archive.compile().is_ok()); // root + 4095 bodies
        archive.root.instances.insert(1, 0);
        assert_eq!(
            Archive::decode(&archive.encode().unwrap()).unwrap_err(),
            ArchiveError::Graph(Error::Bounds)
        );
    }

    #[test]
    fn archive_rejects_dangling_and_recursive_dependencies_in_unused_templates() {
        let missing = format!("{HEADER}[[[],[],[]],[[1,[[],[[10,2]],[]],[],[]]]]");
        assert_eq!(
            Archive::decode(&missing).unwrap_err(),
            ArchiveError::Graph(Error::UnknownDefinition(2))
        );
        let recursive =
            format!("{HEADER}[[[],[],[]],[[1,[[],[[10,2]],[]],[],[]],[2,[[],[[10,1]],[]],[],[]]]]");
        assert_eq!(
            Archive::decode(&recursive).unwrap_err(),
            ArchiveError::Graph(Error::RecursiveLibrary)
        );

        let reused = format!(
            "{HEADER}[[[],[],[]],[[1,[[],[[10,2],[11,2]],[]],[],[]],[2,[[],[],[]],[],[]]]]"
        );
        assert!(Archive::decode(&reused).is_ok());
    }

    #[test]
    fn archive_preserves_mixer_channels_and_rejects_duplicate_node_ids() {
        let text = format!("{HEADER}[[[[1,1,0],[2,20,6]],[],[[[0,1,0],[0,2,0]]]],[]]");
        let (archive, plan) = Archive::decode(&text).unwrap();
        assert_eq!(
            plan.steps()[1].kernel,
            Kernel::AudioMix {
                inputs: NonZeroU8::new(1).unwrap(),
                channels: NonZeroU8::new(6).unwrap(),
            }
        );
        assert_eq!(archive.encode().unwrap().trim_end(), text);
        let duplicate = format!("{HEADER}[[[[1,1,0],[1,1,0]],[],[]],[]]");
        assert_eq!(
            Archive::decode(&duplicate).unwrap_err(),
            ArchiveError::Format
        );
    }
}
