use std::path::Path;

use liucast_graph::{BranchPlan, Graph, NodeKind, WidgetNodeKind};
use liucast_widget::reactive::{read_document, EventBatch, Kind, Profile};

pub(crate) fn validate_bindings(graph: &Graph, profile: &Profile) -> Result<(), String> {
    for definition in profile.definitions() {
        let matches = graph.node(definition.node).is_some_and(|node| {
            matches!(
                (definition.kind, node.kind),
                (Kind::Chat, NodeKind::Widget(WidgetNodeKind::Chat))
                    | (Kind::Alert, NodeKind::Widget(WidgetNodeKind::Alert))
                    | (
                        Kind::Goal,
                        NodeKind::Widget(WidgetNodeKind::Donation | WidgetNodeKind::Metrics)
                    )
                    | (
                        Kind::Label | Kind::Overlay,
                        NodeKind::Widget(WidgetNodeKind::Text)
                    )
            )
        });
        if !matches {
            return Err(format!(
                "widget node {} is missing or has the wrong kind",
                definition.node
            ));
        }
    }
    Ok(())
}

pub(crate) fn load_profile(path: &Path, graph: &Graph) -> Result<Profile, String> {
    let profile = Profile::parse(&read_document(path).map_err(|error| error.to_string())?)
        .map_err(|error| format!("{}: {error}", path.display()))?;
    validate_bindings(graph, &profile)?;
    Ok(profile)
}

pub(crate) fn load_events(path: &Path) -> Result<EventBatch, String> {
    EventBatch::parse(&read_document(path).map_err(|error| error.to_string())?)
        .map_err(|error| format!("{}: {error}", path.display()))
}

/// Only resolved, active connections count; a muted/bypassed or merely present node is not an overlay.
pub(crate) fn widget_for_output(plan: &BranchPlan, output: u64) -> Option<u64> {
    let branch = plan
        .branches
        .iter()
        .find(|branch| branch.active && branch.output_node == Some(output))?;
    let step = branch.steps.iter().find(|step| step.node == output)?;
    let (node, _) = step.inputs.get(2)?.from?;
    plan.active_order.contains(&node).then_some(node)
}

pub(crate) fn widget_sources(
    graph: &Graph,
    plan: &BranchPlan,
    output: u64,
) -> Result<Vec<u64>, String> {
    Ok(overlay_steps(graph, plan, output)?
        .into_iter()
        .filter_map(|(id, kind, _)| {
            (!matches!(kind, WidgetNodeKind::Stack | WidgetNodeKind::Effect)).then_some(id)
        })
        .collect())
}

pub(crate) fn validate_shaders(graph: &Graph, plan: &BranchPlan) -> Result<(), String> {
    for output in [4, 6] {
        for (id, kind, _) in overlay_steps(graph, plan, output)? {
            if kind != WidgetNodeKind::Effect {
                continue;
            }
            let Some(node) = graph.node(id) else {
                continue;
            };
            let Some(source) = node.param("shader") else {
                continue;
            };
            crate::widget_shader::compile(
                node.param("shader_language").unwrap_or("liucast"),
                source,
            )
            .map_err(|error| format!("preflight/widgets: shader on node {id}: {error}"))?;
        }
    }
    Ok(())
}

type OverlayStep = (u64, WidgetNodeKind, [Option<u64>; 2]);

fn overlay_steps(
    graph: &Graph,
    plan: &BranchPlan,
    output: u64,
) -> Result<Vec<OverlayStep>, String> {
    let Some(root) = widget_for_output(plan, output) else {
        return Ok(Vec::new());
    };
    let Some(branch) = plan
        .branches
        .iter()
        .find(|branch| branch.output_node == Some(output) && branch.active)
    else {
        return Ok(Vec::new());
    };
    let active: std::collections::BTreeSet<_> = plan.active_order.iter().copied().collect();
    let mut candidates = Vec::new();
    for step in branch
        .steps
        .iter()
        .filter(|step| active.contains(&step.node))
    {
        let Some(NodeKind::Widget(kind)) = graph.node(step.node).map(|node| node.kind) else {
            continue;
        };
        let mut inputs = [None; 2];
        if matches!(kind, WidgetNodeKind::Stack | WidgetNodeKind::Effect) {
            for (input, connected) in inputs.iter_mut().zip(&step.inputs) {
                *input = connected
                    .from
                    .and_then(|(id, port)| (port == 0).then_some(id));
            }
        }
        candidates.push((step.node, kind, inputs));
    }
    let slots = candidates
        .iter()
        .enumerate()
        .map(|(i, &(id, _, _))| u32::try_from(i).map(|slot| (id, slot)))
        .collect::<Result<std::collections::BTreeMap<_, _>, _>>()
        .map_err(|error| format!("output {output}: widget slot overflow: {error}"))?;
    let Some(&root) = slots.get(&root) else {
        return Ok(Vec::new());
    };
    let inputs: Vec<_> = candidates
        .iter()
        .map(|&(_, _, ports)| ports.map(|port| port.and_then(|id| slots.get(&id).copied())))
        .collect();
    let selected = liucast_blood::widget_branch(root, &inputs)
        .map_err(|error| format!("output {output}: widget branch: {error}"))?;
    Ok(candidates
        .into_iter()
        .zip(selected)
        .filter(|(_, keep)| *keep)
        .map(|((id, kind, ports), _)| {
            (
                id,
                kind,
                ports.map(|port| port.filter(|id| slots.contains_key(id))),
            )
        })
        .collect())
}

#[cfg(target_os = "linux")]
mod live {
    use super::*;
    use std::collections::BTreeMap;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::{Arc, Mutex};
    use std::thread;
    use std::time::{Duration, Instant};

    use liucast_codec::{PixelFormat, RawVideoFrame};
    use liucast_graph::{NodeThumbnail, THUMBNAIL_HEIGHT, THUMBNAIL_WIDTH};
    use liucast_widget::reactive::{Panel, State};

    const TICK: Duration = Duration::from_millis(50);

    #[derive(Clone)]
    struct Layer {
        rgba: RawVideoFrame,
        bgra: RawVideoFrame,
        x: i32,
        y: i32,
        opacity: u8,
    }

    impl Layer {
        fn solid_label() -> Self {
            Self {
                rgba: liucast_video::solid_frame(32, 16, PixelFormat::Rgba8, [255, 255, 255, 255]),
                bgra: liucast_video::solid_frame(32, 16, PixelFormat::Bgra8, [255, 255, 255, 255]),
                x: 8,
                y: 8,
                opacity: 255,
            }
        }

        fn transform(&mut self, shader: &[u32], masks: Option<&[Arc<Layer>]>) {
            let width = self.rgba.width as usize;
            if !shader.is_empty() {
                // One transactional invocation: an invalid reply leaves the input unchanged.
                if let Err(error) =
                    liucast_blood::shade_rgba(shader, self.rgba.data.as_chunks_mut::<4>().0)
                {
                    liucast_log::warn!("app::widget", "shader execution bypassed: {error}");
                }
            }
            if let Some(masks) = masks {
                let pixels = self.rgba.data.as_chunks_mut::<4>().0;
                if let Err(error) = liucast_blood::mask_rgba(masks.len(), pixels, |plane, index| {
                    let x = self.x + (index % width) as i32;
                    let y = self.y + (index / width) as i32;
                    masks[plane].alpha_at(x, y)
                }) {
                    liucast_log::warn!("app::widget", "mask rejected; layer hidden: {error}");
                    for pixel in pixels {
                        pixel[3] = 0;
                    }
                }
            }
            for (rgba, bgra) in self
                .rgba
                .data
                .as_chunks::<4>()
                .0
                .iter()
                .zip(self.bgra.data.as_chunks_mut::<4>().0)
            {
                bgra.copy_from_slice(&[rgba[2], rgba[1], rgba[0], rgba[3]]);
            }
        }

        fn alpha_at(&self, x: i32, y: i32) -> u8 {
            let (x, y) = (x - self.x, y - self.y);
            if x < 0 || y < 0 || x as u32 >= self.rgba.width || y as u32 >= self.rgba.height {
                return 0;
            }
            multiply(
                self.rgba.data[y as usize * self.rgba.stride + x as usize * 4 + 3],
                self.opacity,
            )
        }
        fn raster(panel: Panel<'_>) -> Result<Self, liucast_blood::BloodError> {
            let width = panel.definition.width;
            let (height, pixels) = liucast_ui::raster_widget_panel(&panel)?;
            let make_frame = |format: PixelFormat| RawVideoFrame {
                width,
                height: height as u32,
                format,
                stride: width as usize * 4,
                pts: 0,
                dts: 0,
                timebase_num: 1,
                timebase_den: 1,
                data: pixels
                    .iter()
                    .flat_map(|pixel| {
                        let [_, r, g, b] = pixel.to_be_bytes();
                        if format.is_blue_first() {
                            [b, g, r, 255]
                        } else {
                            [r, g, b, 255]
                        }
                    })
                    .collect(),
            };
            Ok(Self {
                rgba: make_frame(PixelFormat::Rgba8),
                bgra: make_frame(PixelFormat::Bgra8),
                x: panel.definition.x,
                y: panel.definition.y,
                opacity: panel.opacity,
            })
        }

        fn composite(&self, frame: &mut RawVideoFrame) -> Result<(), liucast_video::VideoError> {
            let layer = if frame.format.is_blue_first() {
                &self.bgra
            } else {
                &self.rgba
            };
            liucast_video::blend_layer_into(layer, self.opacity, self.x, self.y, frame)
        }
    }

    fn multiply(a: u8, b: u8) -> u8 {
        ((u16::from(a) * u16::from(b) + 127) / 255) as u8
    }

    type Layers = Vec<Arc<Layer>>;
    type Program = Vec<(u64, OverlayOp, [Option<u64>; 2])>;
    enum OverlayOp {
        Source,
        Stack,
        Effect(Vec<u32>),
    }

    fn evaluate(program: &Program, sources: &BTreeMap<u64, Arc<Layer>>) -> Layers {
        evaluate_nodes(program, sources).1
    }

    fn evaluate_nodes(
        program: &Program,
        sources: &BTreeMap<u64, Arc<Layer>>,
    ) -> (BTreeMap<u64, Layers>, Layers) {
        const MAX_LAYERS: usize = 16;
        let mut values = BTreeMap::<u64, Layers>::new();
        let mut remaining_work = 4_000_000usize;
        for &(id, ref op, inputs) in program {
            let input = |slot: usize| {
                inputs[slot]
                    .and_then(|id| values.get(&id))
                    .map_or(&[][..], Vec::as_slice)
            };
            let layers = match op {
                OverlayOp::Source => sources.get(&id).cloned().into_iter().collect(),
                OverlayOp::Stack => input(0)
                    .iter()
                    .chain(input(1))
                    .take(MAX_LAYERS)
                    .cloned()
                    .collect(),
                OverlayOp::Effect(shader) => {
                    let masks = inputs[1].map(|_| input(1));
                    let cost = input(0)
                        .iter()
                        .map(|layer| layer.rgba.data.len() / 4)
                        .sum::<usize>()
                        * (1 + shader.len() + masks.map_or(0, <[_]>::len));
                    if let Some(budget) = remaining_work.checked_sub(cost) {
                        remaining_work = budget;
                        input(0)
                            .iter()
                            .map(|layer| {
                                if shader.is_empty() && masks.is_none() {
                                    return layer.clone();
                                }
                                let mut layer = (**layer).clone();
                                layer.transform(shader, masks);
                                Arc::new(layer)
                            })
                            .collect()
                    } else {
                        // Keep masks fail-closed when there is no budget to evaluate them.
                        if masks.is_some() {
                            Vec::new()
                        } else {
                            input(0).to_vec()
                        }
                    }
                }
            };
            values.insert(id, layers);
        }
        let output = program
            .last()
            .and_then(|(id, _, _)| values.get(id).cloned())
            .unwrap_or_default();
        (values, output)
    }

    fn thumbnail(seq: u64, layers: &[Arc<Layer>]) -> Option<NodeThumbnail> {
        let left = layers.iter().map(|layer| layer.x).min()?;
        let top = layers.iter().map(|layer| layer.y).min()?;
        let right = layers
            .iter()
            .map(|layer| layer.x + layer.rgba.width as i32)
            .max()?;
        let bottom = layers
            .iter()
            .map(|layer| layer.y + layer.rgba.height as i32)
            .max()?;
        let mut pixels = Vec::with_capacity((THUMBNAIL_WIDTH * THUMBNAIL_HEIGHT) as usize);
        for row in 0..THUMBNAIL_HEIGHT as i32 {
            let y = top + row * (bottom - top) / THUMBNAIL_HEIGHT as i32;
            for col in 0..THUMBNAIL_WIDTH as i32 {
                let x = left + col * (right - left) / THUMBNAIL_WIDTH as i32;
                let mut rgb = [26u8; 3];
                for layer in layers {
                    let alpha = layer.alpha_at(x, y);
                    if alpha != 0 {
                        let idx =
                            (y - layer.y) as usize * layer.rgba.stride + (x - layer.x) as usize * 4;
                        for (channel, dst) in rgb.iter_mut().enumerate() {
                            *dst = multiply(layer.rgba.data[idx + channel], alpha)
                                .saturating_add(multiply(*dst, 255 - alpha));
                        }
                    }
                }
                pixels
                    .push((u32::from(rgb[0]) << 16) | (u32::from(rgb[1]) << 8) | u32::from(rgb[2]));
            }
        }
        NodeThumbnail::new(seq, THUMBNAIL_WIDTH, THUMBNAIL_HEIGHT, pixels)
    }

    #[derive(Default)]
    struct Snapshot {
        layers: [Layers; 2],
        thumbnails: Arc<BTreeMap<u64, NodeThumbnail>>,
        degraded: bool,
        expires: Option<Instant>,
    }

    pub(crate) struct OverlayWorker {
        slot: Arc<Mutex<Arc<Snapshot>>>,
        last: Arc<Snapshot>,
        stop: Arc<AtomicBool>,
        bypassed: Arc<AtomicBool>,
    }

    /// Atomic file replacements change identity even when timestamps and sizes collide;
    /// compare bounded contents instead of depending on filesystem time granularity.
    fn reload<T>(
        path: &Path,
        previous: &mut Option<Result<String, String>>,
        parse: impl FnOnce(&str) -> Result<T, String>,
    ) -> Option<Result<T, String>> {
        let current = read_document(path).map_err(|error| error.to_string());
        if previous.as_ref() == Some(&current) {
            return None;
        }
        let result = match &current {
            Ok(text) => parse(text),
            Err(error) => Err(error.clone()),
        };
        *previous = Some(current);
        Some(result)
    }

    impl OverlayWorker {
        pub(crate) fn start(
            profile: Option<PathBuf>,
            events: Option<PathBuf>,
            graph: Graph,
            plan: &BranchPlan,
            inspect: bool,
        ) -> std::io::Result<Self> {
            let shader_degraded = std::cell::Cell::new(false);
            let programs = [4, 6].map(|output| {
                let steps = overlay_steps(&graph, plan, output).map_err(std::io::Error::other)?;
                if steps.len() > 32 {
                    return Err(std::io::Error::new(
                        std::io::ErrorKind::InvalidInput,
                        "widget DAG exceeds 32 nodes per output",
                    ));
                }
                Ok(steps
                    .into_iter()
                    .map(|(id, kind, inputs)| {
                        let op = match kind {
                            WidgetNodeKind::Stack => OverlayOp::Stack,
                            WidgetNodeKind::Effect => OverlayOp::Effect(
                                graph
                                    .node(id)
                                    .and_then(|node| {
                                        node.param("shader").map(|source| {
                                            (
                                                node.param("shader_language").unwrap_or("liucast"),
                                                source,
                                            )
                                        })
                                    })
                                    .map_or_else(Vec::new, |(language, shader)| {
                                        match crate::widget_shader::compile(language, shader) {
                                            Ok(program) => program,
                                            Err(error) => {
                                                shader_degraded.set(true);
                                                liucast_log::warn!(
                                                    "app::widget",
                                                    "node {id}: shader bypassed: {error}"
                                                );
                                                Vec::new()
                                            }
                                        }
                                    }),
                            ),
                            _ => OverlayOp::Source,
                        };
                        (id, op, inputs)
                    })
                    .collect::<Program>())
            });
            let [horizontal, vertical] = programs;
            let programs = [horizontal?, vertical?];
            let shader_degraded = shader_degraded.get();
            let graph_source_ids: Vec<u64> = [4, 6]
                .into_iter()
                .flat_map(|output| widget_sources(&graph, plan, output).unwrap_or_default())
                .collect();
            let slot = Arc::new(Mutex::new(Arc::new(Snapshot::default())));
            let stop = Arc::new(AtomicBool::new(false));
            let shared = Arc::clone(&slot);
            let cancel = Arc::clone(&stop);
            let bypassed = Arc::new(AtomicBool::new(false));
            let report = Arc::clone(&bypassed);
            thread::Builder::new()
                .name("liucast-widget".into())
                .spawn(move || {
                    let origin = Instant::now();
                    let mut state = State::default();
                    let mut previous_profile = None;
                    let mut previous_events = None;
                    let mut layers = [Layers::new(), Layers::new()];
                    let mut thumbnails = Arc::default();
                    let mut seq = 0u64;
                    let mut profile_degraded = false;
                    let mut event_degraded = false;
                    let mut raster_degraded = false;
                    let mut animating = false;
                    let mut has_profile = profile.is_none();
                    let mut reported = false;
                    let mut dirty = profile.is_none();
                    while !cancel.load(Ordering::Acquire) {
                        let now = origin.elapsed().as_millis() as u64;
                        if report.swap(false, Ordering::AcqRel) && !reported {
                            reported = true;
                            liucast_log::warn!(
                                "app::widget",
                                "overlay skipped: unsupported or invalid packed frame"
                            );
                        }
                        if let Some(profile_path) = profile.as_ref() {
                            if let Some(result) =
                                reload(profile_path, &mut previous_profile, |text| {
                                    let parsed =
                                        Profile::parse(text).map_err(|error| error.to_string())?;
                                    validate_bindings(&graph, &parsed)?;
                                    Ok(parsed)
                                })
                            {
                                match result {
                                    Ok(loaded) => {
                                        profile_degraded = false;
                                        state.replace(loaded);
                                        has_profile = true;
                                        dirty = true;
                                    }
                                    Err(error) => {
                                        profile_degraded = true;
                                        if profile_path.metadata().is_err_and(|error| {
                                            error.kind() == std::io::ErrorKind::NotFound
                                        }) {
                                            state = State::default();
                                            has_profile = false;
                                            previous_events = None;
                                            event_degraded = false;
                                            dirty = true;
                                        }
                                        liucast_log::warn!(
                                            "app::widget",
                                            "profile rejected: {error}"
                                        );
                                    }
                                }
                            }
                        }
                        if let Some(path) = events.as_ref().filter(|_| has_profile) {
                            if let Some(result) = reload(path, &mut previous_events, |text| {
                                let events =
                                    EventBatch::parse(text).map_err(|error| error.to_string())?;
                                state.ingest(events, now).map_err(|error| error.to_string())
                            }) {
                                match result {
                                    Ok(changed) => {
                                        event_degraded = false;
                                        dirty |= changed;
                                    }
                                    Err(error) => {
                                        event_degraded = true;
                                        liucast_log::warn!(
                                        "app::widget",
                                        "events rejected: {error}"
                                        );
                                    }
                                }
                            }
                        }
                        let active_animation = state.has_alert(now);
                        if dirty || animating || active_animation {
                            raster_degraded = false;
                            let sources = if profile.is_none() {
                                graph_source_ids
                                    .iter()
                                    .copied()
                                    .map(|id| (id, Arc::new(Layer::solid_label())))
                                    .collect::<BTreeMap<_, _>>()
                            } else {
                                match state.panels(now) {
                                    Ok(panels) => panels
                                        .filter_map(|panel| {
                                            let node = panel.definition.node;
                                            match Layer::raster(panel) {
                                                Ok(layer) => Some((node, Arc::new(layer))),
                                                Err(error) => {
                                                    raster_degraded = true;
                                                    liucast_log::warn!("app::widget", "node {node}: raster failed; layer hidden: {error}");
                                                    None
                                                }
                                            }
                                        })
                                        .collect(),
                                    Err(error) => {
                                        raster_degraded = true;
                                        liucast_log::warn!(
                                            "app::widget",
                                            "widget metrics unavailable; overlays hidden: {error}"
                                        );
                                        layers = [Vec::new(), Vec::new()];
                                        thumbnails = Arc::default();
                                        dirty = false;
                                        continue;
                                    }
                                }
                            };
                            let mut images = BTreeMap::new();
                            seq = seq.wrapping_add(1).max(1);
                            layers = programs.each_ref().map(|program| {
                                if !inspect {
                                    return evaluate(program, &sources);
                                }
                                let (values, output) = evaluate_nodes(program, &sources);
                                for (id, layers) in values {
                                    if let Some(image) = thumbnail(seq, &layers) {
                                        images.insert(id, image);
                                    }
                                }
                                output
                            });
                            thumbnails = Arc::new(images);
                            dirty = false;
                        }
                        animating = active_animation;
                        let snapshot = Arc::new(Snapshot {
                            layers: layers.clone(),
                            thumbnails: Arc::clone(&thumbnails),
                            degraded: !has_profile || profile_degraded || event_degraded || shader_degraded || raster_degraded,
                            expires: Some(Instant::now() + 4 * TICK),
                        });
                        if let Ok(mut slot) = shared.try_lock() {
                            *slot = snapshot;
                        }
                        thread::sleep(TICK);
                    }
                })?;
            Ok(Self {
                slot,
                last: Arc::new(Snapshot::default()),
                stop,
                bypassed,
            })
        }

        fn refresh(&mut self) -> bool {
            if let Ok(slot) = self.slot.try_lock() {
                self.last = Arc::clone(&slot);
            }
            self.last
                .expires
                .is_some_and(|deadline| deadline > Instant::now())
        }

        pub(crate) fn thumbnails(&mut self) -> Arc<BTreeMap<u64, NodeThumbnail>> {
            if self.refresh() {
                Arc::clone(&self.last.thumbnails)
            } else {
                Arc::default()
            }
        }

        /// True when the overlay is missing, stale or partially bypassed.
        pub(crate) fn composite(&mut self, frame: &mut RawVideoFrame, portrait: bool) -> bool {
            if !self.refresh() {
                return true;
            }
            for layer in &self.last.layers[usize::from(portrait)] {
                if layer.composite(frame).is_err() {
                    self.bypassed.store(true, Ordering::Release);
                    return true;
                }
            }
            self.last.degraded
        }
    }

    impl Drop for OverlayWorker {
        fn drop(&mut self) {
            self.stop.store(true, Ordering::Release);
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn graph_compiles_widget_stack_mask_and_fanout() {
            let mut graph = Graph::preset_local_mkv_1min();
            let mut add = |kind| {
                graph
                    .add_node(NodeKind::Widget(kind), 0, 0, Some(1))
                    .unwrap()
            };
            let next = add(WidgetNodeKind::Text);
            let stack = add(WidgetNodeKind::Stack);
            let effect = add(WidgetNodeKind::Effect);
            assert!(graph.disconnect(5, 0, 4, 2));
            graph.connect(5, 0, stack, 0).unwrap();
            graph.connect(next, 0, stack, 1).unwrap();
            graph.connect(stack, 0, effect, 0).unwrap();
            graph.connect(next, 0, effect, 1).unwrap();
            graph.connect(effect, 0, 4, 2).unwrap();
            graph.connect(stack, 0, 6, 2).unwrap();
            graph = Graph::from_lcg(&graph.to_lcg().unwrap()).unwrap();
            let plan = graph
                .compile_with_availability(|_| liucast_graph::NodeAvailability::Live)
                .unwrap();
            assert_eq!(widget_sources(&graph, &plan, 4).unwrap(), [5, next]);
            assert_eq!(widget_sources(&graph, &plan, 6).unwrap(), [5, next]);
            graph
                .set_node_param(effect, "shader_language", "wgsl")
                .unwrap();
            graph
                .set_node_param(
                    effect,
                    "shader",
                    "fn shade(p: vec4f) -> vec4f { return p.bgra; }",
                )
                .unwrap();
            assert!(validate_shaders(&graph, &plan).is_ok());
            graph
                .set_node_param(effect, "shader", "fn shade(p: vec4f) -> vec4f { loop {} }")
                .unwrap();
            assert!(validate_shaders(&graph, &plan)
                .unwrap_err()
                .contains(&format!("node {effect}")));
            assert_eq!(
                overlay_steps(&graph, &plan, 4).unwrap().last(),
                Some(&(effect, WidgetNodeKind::Effect, [Some(stack), Some(next)]))
            );
            assert_eq!(
                overlay_steps(&graph, &plan, 6).unwrap().last(),
                Some(&(stack, WidgetNodeKind::Stack, [Some(5), Some(next)]))
            );
        }

        #[test]
        fn bounded_shader_and_mask_change_only_the_receiving_branch() {
            let compile_shader = |source: &str| crate::widget_shader::compile("liucast", source);
            let layer = |x, color| {
                Arc::new(Layer {
                    rgba: liucast_video::solid_frame(2, 1, PixelFormat::Rgba8, color),
                    bgra: liucast_video::solid_frame(
                        2,
                        1,
                        PixelFormat::Bgra8,
                        [color[2], color[1], color[0], color[3]],
                    ),
                    x,
                    y: 0,
                    opacity: 255,
                })
            };
            let sources = BTreeMap::from([
                (1, layer(0, [255, 0, 0, 255])),
                (2, layer(1, [0, 255, 0, 255])),
            ]);
            let masked = evaluate(
                &vec![
                    (1, OverlayOp::Source, [None; 2]),
                    (2, OverlayOp::Source, [None; 2]),
                    (
                        3,
                        OverlayOp::Effect(compile_shader("invert;opacity 128").unwrap()),
                        [Some(1), Some(2)],
                    ),
                ],
                &sources,
            );
            assert_eq!(masked[0].rgba.data, [0, 255, 255, 0, 0, 255, 255, 128]);
            assert_eq!(sources[&1].rgba.data, [255, 0, 0, 255, 255, 0, 0, 255]);
            let mut rejected = (*sources[&1]).clone();
            rejected.transform(&[3], Some(&[sources[&2].clone()]));
            assert_eq!(rejected.rgba.data, [255, 0, 0, 0, 255, 0, 0, 255]);
            assert!(compile_shader("opacity 256").is_err());
            assert!(compile_shader("invert;loop").is_err());
            assert!(compile_shader(&["gray"; 9].join(";")).is_err());
            let mut swizzled = (*sources[&1]).clone();
            let program = crate::widget_shader::compile(
                "wgsl",
                "fn shade(p: vec4f) -> vec4f { return p.bgra; }",
            )
            .unwrap();
            swizzled.transform(&program, None);
            assert_eq!(swizzled.rgba.data, [0, 0, 255, 255, 0, 0, 255, 255]);
        }

        #[test]
        fn overlay_worker_keeps_last_good_profile_on_corruption_and_never_waits_for_slot() {
            let tmp = std::env::temp_dir().join(format!(
                "liucast-widget-{}-{}",
                std::process::id(),
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .unwrap()
                    .as_nanos()
            ));
            std::fs::create_dir(&tmp).unwrap();
            struct Cleanup(PathBuf);
            impl Drop for Cleanup {
                fn drop(&mut self) {
                    let _ = std::fs::remove_file(self.0.join("profile.json"));
                    let _ = std::fs::remove_dir(&self.0);
                }
            }
            let _cleanup = Cleanup(tmp.clone());
            let path = tmp.join("profile.json");
            let config = |accent: &str| {
                format!(
                    r##"{{"schema_version":1,"theme":{{"foreground":"#ffffff","background":"#101010","accent":"{accent}"}},"nodes":[{{"node":5,"kind":"overlay","x":0,"y":0,"width":48,"text":"LIVE"}}]}}"##
                )
            };
            crate::replace_ui_layout(&path, &config("#ff0000")).unwrap();
            let graph = Graph::preset_local_mkv_1min();
            let plan = graph
                .compile_with_availability(|_| liucast_graph::NodeAvailability::Live)
                .unwrap();
            assert_eq!(widget_for_output(&plan, 4), Some(5));
            let mut muted = graph.clone();
            muted.set_node_muted(5, true).unwrap();
            assert_eq!(
                widget_for_output(
                    &muted
                        .compile_with_availability(|_| liucast_graph::NodeAvailability::Live)
                        .unwrap(),
                    4
                ),
                None
            );
            let mut worker =
                OverlayWorker::start(Some(path.clone()), None, graph, &plan, true).unwrap();
            let sample = |worker: &mut OverlayWorker| {
                let mut frame =
                    liucast_video::solid_frame(64, 48, PixelFormat::Bgrx8, [0, 0, 0, 255]);
                let degraded = worker.composite(&mut frame, false);
                (<[u8; 4]>::try_from(&frame.data[..4]).unwrap(), degraded)
            };
            let pixel = |worker: &mut OverlayWorker| sample(worker).0;
            let wait = |worker: &mut OverlayWorker, expected| {
                let end = Instant::now() + Duration::from_secs(3);
                while pixel(worker) != expected {
                    assert!(Instant::now() < end, "overlay did not reach {expected:?}");
                    thread::sleep(Duration::from_millis(10));
                }
            };
            wait(&mut worker, [0, 0, 255, 255]);
            crate::replace_ui_layout(
                &path,
                &config("#00ff00").replace(r#""text":"LIVE""#, r#""ttl_ms":500,"text":"LIVE""#),
            )
            .unwrap();
            let deadline = Instant::now() + Duration::from_secs(3);
            loop {
                let (pixel, degraded) = sample(&mut worker);
                assert_eq!(pixel, [0, 0, 255, 255]);
                if degraded {
                    break;
                }
                assert!(
                    Instant::now() < deadline,
                    "invalid binding was not reported"
                );
                thread::sleep(Duration::from_millis(10));
            }
            crate::replace_ui_layout(&path, "{broken").unwrap();
            thread::sleep(3 * TICK);
            assert_eq!(pixel(&mut worker), [0, 0, 255, 255]);
            let slot = worker.slot.clone();
            {
                let _guard = slot.lock().unwrap();
                assert_eq!(pixel(&mut worker), [0, 0, 255, 255]);
            }
            for i in 0..100 {
                let color = if i % 2 == 0 { "#ff0000" } else { "#00ff00" };
                crate::replace_ui_layout(&path, &config(color)).unwrap();
            }
            wait(&mut worker, [0, 255, 0, 255]);
            assert_eq!(worker.thumbnails()[&5].pixel_at(0, 0), Some(0x00ff00));
            crate::replace_ui_layout(
                &path,
                &config("#00ff00").replace(
                    r#"{"node":5,"kind":"overlay","x":0,"y":0,"width":48,"text":"LIVE"}"#,
                    "",
                ),
            )
            .unwrap();
            wait(&mut worker, [0, 0, 0, 255]);
            assert!(worker.thumbnails().is_empty());
            crate::replace_ui_layout(&path, &config("#ff0000")).unwrap();
            wait(&mut worker, [0, 0, 255, 255]);
            std::fs::remove_file(&path).unwrap();
            wait(&mut worker, [0, 0, 0, 255]);
            assert!(worker.thumbnails().is_empty());
        }
    }
}

#[cfg(target_os = "linux")]
pub(crate) use live::OverlayWorker;
