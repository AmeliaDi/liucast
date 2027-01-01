//! Reusable, typed subgraphs expanded on the control thread.
use super::{DagMedia, DagOrderError, Kernel, NodeId, Plan, Wire};
use std::collections::BTreeMap;

mod archive;
pub use archive::{Archive, ArchiveError};

#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub enum Output {
    Node(u32),
    Input(u8),
    Instance { id: u32, port: u8 },
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Input {
    Node { id: u32, port: u8 },
    Instance { id: u32, port: u8 },
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Link {
    pub from: Output,
    pub to: Input,
}

#[derive(Debug, Default, Eq, PartialEq)]
pub struct Body {
    pub nodes: BTreeMap<u32, Kernel>,
    /// Local instance ID -> reusable definition ID.
    pub instances: BTreeMap<u32, u32>,
    pub links: Vec<Link>,
}

#[derive(Debug, Eq, PartialEq)]
pub struct Definition {
    pub body: Body,
    /// Index is the public port number. Inputs can fan out inside the macro.
    pub inputs: Vec<DagMedia>,
    pub outputs: Vec<(DagMedia, Output)>,
}

#[derive(Debug, Eq, PartialEq)]
pub enum Error {
    UnknownDefinition(u32),
    RecursiveDefinition(u32),
    RecursiveLibrary,
    Bounds,
    Plan(DagOrderError),
}

/// Checks the entire library without expanding instances. Unused templates
/// must not reference missing or recursive definitions either.
fn ordered_library(definitions: &BTreeMap<u32, Definition>) -> Result<Vec<u32>, Error> {
    if definitions.len() > 4096 {
        return Err(Error::Bounds);
    }
    let slots: BTreeMap<_, _> = definitions.keys().copied().zip(0u32..).collect();
    let mut edges = Vec::new();
    for (&id, definition) in definitions {
        // Many instances can share a template; record each dependency once.
        let templates: std::collections::BTreeSet<_> =
            definition.body.instances.values().copied().collect();
        for template in templates {
            let from = *slots
                .get(&template)
                .ok_or(Error::UnknownDefinition(template))?;
            if edges.len() == 65536 {
                return Err(Error::Bounds);
            }
            edges.push((from, slots[&id]));
        }
    }
    if edges.is_empty() {
        return Ok(slots.into_keys().collect());
    }
    let ids: Vec<_> = slots.into_keys().collect();
    liucast_blood::dag_order(ids.len(), &edges)
        .map(|order| order.into_iter().map(|slot| ids[slot as usize]).collect())
        .map_err(|error| match error {
            DagOrderError::Cycle => Error::RecursiveLibrary,
            DagOrderError::Bounds => Error::Bounds,
            error => Error::Plan(error),
        })
}

fn preflight(root: &Body, definitions: &BTreeMap<u32, Definition>) -> Result<(), Error> {
    let order = ordered_library(definitions)?;
    let slots: BTreeMap<_, _> = order.iter().copied().zip(0u32..).collect();
    let mut counts = Vec::with_capacity(order.len() + 1);
    let mut instances = 0usize;
    for (body, inputs, outputs) in order
        .iter()
        .map(|id| {
            let def = &definitions[id];
            (&def.body, def.inputs.len(), def.outputs.len())
        })
        .chain(std::iter::once((root, 0, 0)))
    {
        if inputs > 256 || outputs > 256 || body.nodes.len() > 4096 || body.links.len() > 65536 {
            return Err(Error::Bounds);
        }
        instances = instances
            .checked_add(body.instances.len())
            .ok_or(Error::Bounds)?;
        if instances > 65536 {
            return Err(Error::Bounds);
        }
        let children = body
            .instances
            .values()
            .map(|id| slots.get(id).copied().ok_or(Error::UnknownDefinition(*id)))
            .collect::<Result<Vec<_>, _>>()?;
        counts.push((
            (body.nodes.len() + inputs + outputs) as u32,
            (body.links.len() + outputs) as u32,
            children,
        ));
    }
    let request: Vec<_> = counts
        .iter()
        .map(|(nodes, wires, children)| (*nodes, *wires, children.as_slice()))
        .collect();
    liucast_blood::dag_macro_budget(&request).map_err(|error| match error {
        DagOrderError::Bounds => Error::Bounds,
        error => Error::Plan(error),
    })
}

/// Expands macro instances with isolated IDs. Blood validates the flattened
/// topology, including declared boundary types and cycles crossing instances.
pub fn compile(root: &Body, definitions: &BTreeMap<u32, Definition>) -> Result<Plan, Error> {
    let mut expansion = Expansion {
        definitions,
        nodes: BTreeMap::new(),
        wires: Vec::new(),
        remaining: 4096,
    };
    expansion.body(root, None, &mut Vec::new(), &mut Vec::new())?;
    Plan::compile(&expansion.nodes, &expansion.wires).map_err(Error::Plan)
}

/// Resolve a public output to the producer ID used by the inspection API.
pub fn exposed_output(instance_path: &[u32], port: u8) -> NodeId {
    qualified(instance_path, (1 << 33) + u64::from(port))
}

fn exposed_input(path: &[u32], port: u8) -> NodeId {
    qualified(path, (1 << 32) + u64::from(port))
}

fn qualified(path: &[u32], local: u64) -> NodeId {
    NodeId {
        scene: path.to_vec(),
        local,
    }
}

struct Expansion<'a> {
    definitions: &'a BTreeMap<u32, Definition>,
    nodes: BTreeMap<NodeId, Kernel>,
    wires: Vec<Wire>,
    remaining: usize,
}

impl Expansion<'_> {
    fn node(&mut self, id: NodeId, kernel: Kernel) -> Result<(), Error> {
        if self.nodes.len() == 4096 {
            return Err(Error::Bounds);
        }
        self.nodes.insert(id, kernel);
        Ok(())
    }

    fn wire(&mut self, from: NodeId, to: NodeId, port: u8) -> Result<(), Error> {
        if self.wires.len() == 65536 {
            return Err(Error::Bounds);
        }
        self.wires.push(Wire { from, to, port });
        Ok(())
    }

    fn body(
        &mut self,
        body: &Body,
        definition: Option<&Definition>,
        path: &mut Vec<u32>,
        stack: &mut Vec<u32>,
    ) -> Result<(), Error> {
        self.remaining = self.remaining.checked_sub(1).ok_or(Error::Bounds)?;
        for (&id, &kernel) in &body.nodes {
            self.node(qualified(path, id.into()), kernel)?;
        }
        if let Some(definition) = definition {
            if definition.inputs.len() > 256 || definition.outputs.len() > 256 {
                return Err(Error::Bounds);
            }
            for (port, &media) in definition.inputs.iter().enumerate() {
                self.node(exposed_input(path, port as u8), Kernel::Boundary(media))?;
            }
            for (port, &(media, producer)) in definition.outputs.iter().enumerate() {
                let output = exposed_output(path, port as u8);
                self.node(output.clone(), Kernel::Boundary(media))?;
                self.wire(resolve_output(path, producer), output, 0)?;
            }
        }
        for (&id, &template) in &body.instances {
            if stack.contains(&template) {
                return Err(Error::RecursiveDefinition(template));
            }
            if path.len() == 32 {
                return Err(Error::Bounds);
            }
            let definition = self
                .definitions
                .get(&template)
                .ok_or(Error::UnknownDefinition(template))?;
            path.push(id);
            stack.push(template);
            self.body(&definition.body, Some(definition), path, stack)?;
            stack.pop();
            path.pop();
        }
        for link in &body.links {
            let from = resolve_output(path, link.from);
            let (to, port) = match link.to {
                Input::Node { id, port } => (qualified(path, id.into()), port),
                Input::Instance { id, port } => (child_port(path, id, port, exposed_input), 0),
            };
            self.wire(from, to, port)?;
        }
        Ok(())
    }
}

fn child_port(path: &[u32], id: u32, port: u8, endpoint: fn(&[u32], u8) -> NodeId) -> NodeId {
    let mut child = path.to_vec();
    child.push(id);
    endpoint(&child, port)
}

fn resolve_output(path: &[u32], output: Output) -> NodeId {
    match output {
        Output::Node(id) => qualified(path, id.into()),
        Output::Input(port) => exposed_input(path, port),
        Output::Instance { id, port } => child_port(path, id, port, exposed_output),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::realtime::{Backend, Inspect, Prepared, Step};

    fn passthrough(media: DagMedia) -> Definition {
        Definition {
            body: Body::default(),
            inputs: vec![media],
            outputs: vec![(media, Output::Input(0))],
        }
    }

    fn instance(id: u32) -> Output {
        Output::Instance { id, port: 0 }
    }

    #[test]
    fn nested_reusable_macro_exports_inspectable_handles_without_backend_calls() {
        let mut outer = passthrough(DagMedia::Video);
        outer.body.instances.insert(4, 1);
        outer.body.links.push(Link {
            from: Output::Input(0),
            to: Input::Instance { id: 4, port: 0 },
        });
        outer.outputs[0].1 = instance(4);
        let definitions = BTreeMap::from([(1, passthrough(DagMedia::Video)), (2, outer)]);
        let root = Body {
            nodes: BTreeMap::from([(1, Kernel::VideoSource)]),
            instances: BTreeMap::from([(1, 2), (2, 2)]),
            links: (1..=2)
                .map(|id| Link {
                    from: Output::Node(1),
                    to: Input::Instance { id, port: 0 },
                })
                .collect(),
        };
        struct Source(u32);
        impl Backend<u64, ()> for Source {
            fn evaluate(
                &mut self,
                pts: u64,
                step: &Step,
                _: &[Option<u64>],
            ) -> Result<Option<u64>, ()> {
                assert_eq!(step.kernel, Kernel::VideoSource);
                self.0 += 1;
                Ok(Some(pts))
            }
        }
        let archive = Archive { root, definitions };
        let encoded = archive.encode().unwrap();
        let (decoded, plan) = Archive::decode(&encoded).unwrap();
        assert_eq!(decoded, archive);
        assert_eq!(decoded.encode().unwrap(), encoded);
        let mut prepared = Prepared::new(plan);
        let mut backend = Source(0);
        for path in [[1, 4], [2, 4]] {
            prepared
                .set_inspect(Some(Inspect::Output(&exposed_output(&path, 0))))
                .unwrap();
            let sample = prepared.tick(41, &mut backend).unwrap();
            assert_eq!((sample.media, sample.value), (DagMedia::Video, 41));
        }
        assert_eq!(backend.0, 2);
    }

    #[test]
    fn macro_boundaries_reject_cycles_and_incompatible_media() {
        let incoming = |from, id| Link {
            from,
            to: Input::Instance { id, port: 0 },
        };
        let mut root = Body {
            nodes: BTreeMap::from([(5, Kernel::AudioSource)]),
            instances: BTreeMap::from([(1, 1), (2, 1)]),
            links: vec![incoming(Output::Node(5), 1), incoming(instance(1), 2)],
        };
        let mut definitions = BTreeMap::from([(1, passthrough(DagMedia::Video))]);
        assert_eq!(
            compile(&root, &definitions).unwrap_err(),
            Error::Plan(DagOrderError::Ports)
        );
        root.links[0] = incoming(instance(2), 1);
        assert_eq!(
            compile(&root, &definitions).unwrap_err(),
            Error::Plan(DagOrderError::Cycle)
        );
        definitions.get_mut(&1).unwrap().body.instances.insert(3, 1);
        assert_eq!(
            compile(&root, &definitions).unwrap_err(),
            Error::RecursiveDefinition(1)
        );
        let archive = Archive { root, definitions };
        assert_eq!(
            Archive::decode(&archive.encode().unwrap()).unwrap_err(),
            ArchiveError::Graph(Error::RecursiveLibrary)
        );
    }
}
