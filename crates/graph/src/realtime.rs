//! Typed execution plan, independent of project layout, device and output workers.
use std::collections::BTreeMap;
use std::num::NonZeroU8;
use std::ptr;
use std::sync::atomic::{AtomicPtr, Ordering};
use std::sync::Arc;
use std::sync::{Mutex, TryLockError};

pub use liucast_blood::{DagMedia, DagOrderError};
pub mod macros;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Kernel {
    VideoSource,
    AudioSource,
    MatteSource,
    Transform,
    Filter,
    Lut1d,
    Lut3d,
    ChromaKey,
    LumaKey,
    Mask,
    GpuTransition,
    AudioBus,
    EncodeVideo,
    EncodeAudio,
    Muxer,
    Output,
    Replay,
    SceneVideo,
    /// Fused chroma/luma key producing straight-alpha video rather than a matte.
    KeyAlpha,
    /// A typed macro boundary, forwarded without calling the media backend.
    Boundary(DagMedia),
    AudioMix {
        inputs: NonZeroU8,
        channels: NonZeroU8,
    },
}

impl Kernel {
    fn opcode(self) -> Result<u32, DagOrderError> {
        Ok(match self {
            Self::VideoSource => 0,
            Self::AudioSource => 1,
            Self::MatteSource => 2,
            Self::Transform => 3,
            Self::Filter => 4,
            Self::Lut1d => 5,
            Self::Lut3d => 6,
            Self::ChromaKey => 7,
            Self::LumaKey => 8,
            Self::Mask => 9,
            Self::GpuTransition => 10,
            Self::AudioBus => 11,
            Self::EncodeVideo => 12,
            Self::EncodeAudio => 13,
            Self::Muxer => 14,
            Self::Output => 15,
            Self::Replay => 16,
            Self::SceneVideo => 17,
            Self::KeyAlpha => 18,
            Self::Boundary(media) => match media {
                DagMedia::Video => 28,
                DagMedia::Audio => 29,
                DagMedia::Matte => 30,
                DagMedia::EncodedVideo => 31,
                DagMedia::EncodedAudio => 32,
                DagMedia::Muxed => 33,
            },
            Self::AudioMix { inputs, .. } if inputs.get() <= 8 => 19 + u32::from(inputs.get()),
            Self::AudioMix { .. } => return Err(DagOrderError::Ports),
        })
    }
}

/// A scene instance path plus a local ID provides stable names without aliases.
/// Cross-scene wires refer to exported values after instance expansion.
#[derive(Clone, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub struct NodeId {
    pub scene: Vec<u32>,
    pub local: u64,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Wire {
    pub from: NodeId,
    pub to: NodeId,
    pub port: u8,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Rewire {
    Unchanged,
    ReusedOrder,
    Recompiled,
}

#[derive(Clone, Debug)]
pub struct Step {
    pub node: NodeId,
    pub kernel: Kernel,
    /// Upstream step indices in ascending input-port order.
    pub inputs: Box<[usize]>,
    pub output: Option<DagMedia>,
    dry_input: Option<usize>,
}

#[derive(Clone, Debug)]
pub struct Plan(Box<[Step]>, Arc<BTreeMap<NodeId, usize>>);

impl Plan {
    /// Replaces occupied inputs on a control-thread candidate. Reuses the
    /// current schedule if every replacement remains forward in that order.
    /// Rejected edits leave the candidate unchanged.
    pub fn rewire(&mut self, replacements: &[Wire]) -> Result<Rewire, DagOrderError> {
        if replacements.is_empty() {
            return Ok(Rewire::Unchanged);
        }
        if replacements.len() > 32768 {
            return Err(DagOrderError::Bounds);
        }
        let mut edits = Vec::with_capacity(replacements.len());
        for wire in replacements {
            let from = *self.1.get(&wire.from).ok_or(DagOrderError::Bounds)?;
            let to = *self.1.get(&wire.to).ok_or(DagOrderError::Bounds)?;
            let previous = *self.0[to]
                .inputs
                .get(usize::from(wire.port))
                .ok_or(DagOrderError::Ports)?;
            edits.push((from as u32, to as u32, wire.port, previous as u32));
        }
        let ops = self
            .0
            .iter()
            .map(|step| step.kernel.opcode())
            .collect::<Result<Vec<_>, _>>()?;
        use liucast_blood::DagRewireMode;
        let mode = liucast_blood::dag_classify_rewires(&ops, &edits)?;
        if mode == DagRewireMode::Unchanged {
            return Ok(Rewire::Unchanged);
        }
        if mode == DagRewireMode::Recompile {
            let edits: BTreeMap<_, _> = edits
                .into_iter()
                .map(|(from, to, port, _)| ((to as usize, usize::from(port)), from as usize))
                .collect();
            let steps = &self.0;
            let nodes = steps
                .iter()
                .map(|step| (step.node.clone(), step.kernel))
                .collect();
            let wires = steps
                .iter()
                .enumerate()
                .flat_map(|(to, step)| {
                    let edits = &edits;
                    step.inputs
                        .iter()
                        .enumerate()
                        .map(move |(port, &previous)| {
                            let from = edits.get(&(to, port)).copied().unwrap_or(previous);
                            Wire {
                                from: steps[from].node.clone(),
                                to: step.node.clone(),
                                port: port as u8,
                            }
                        })
                })
                .collect::<Vec<_>>();
            *self = Self::compile(&nodes, &wires)?;
            return Ok(Rewire::Recompiled);
        }
        for (from, to, port, _) in edits {
            self.0[to as usize].inputs[usize::from(port)] = from as usize;
        }
        Ok(Rewire::ReusedOrder)
    }

    /// Control thread only. Rejects unknown nodes, incompatible or unfilled
    /// ports, and all cycles, including wires crossing scene boundaries.
    pub fn compile(
        nodes: &BTreeMap<NodeId, Kernel>,
        wires: &[Wire],
    ) -> Result<Self, DagOrderError> {
        if nodes.len() > 4096 || wires.len() > 65536 {
            return Err(DagOrderError::Bounds);
        }
        let ids: Vec<_> = nodes.keys().collect();
        let ops = nodes
            .values()
            .map(|kernel| kernel.opcode())
            .collect::<Result<Vec<_>, _>>()?;
        let mut edges = Vec::with_capacity(wires.len());
        for wire in wires {
            let from = ids
                .binary_search(&&wire.from)
                .map_err(|_| DagOrderError::Bounds)?;
            let to = ids
                .binary_search(&&wire.to)
                .map_err(|_| DagOrderError::Bounds)?;
            edges.push((from as u32, to as u32, wire.port));
        }
        let steps: Box<[_]> = liucast_blood::dag_plan(&ops, &edges)?
            .into_iter()
            .map(|step| {
                let index = step.node as usize;
                Step {
                    node: ids[index].clone(),
                    kernel: nodes[ids[index]],
                    inputs: step.inputs,
                    output: step.output,
                    dry_input: step.dry_input,
                }
            })
            .collect();
        let slots = steps
            .iter()
            .enumerate()
            .map(|(slot, step)| (step.node.clone(), slot))
            .collect();
        Ok(Self(steps, Arc::new(slots)))
    }
}

/// A wire has one producer output; input inspection uses that same value.
#[derive(Clone, Copy, Debug)]
pub enum Inspect<'a> {
    Output(&'a NodeId),
    Input { node: &'a NodeId, port: u8 },
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum EditError {
    UnknownNode,
    UnknownInput,
    NoOutput,
    NoDryInput,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum NodeStatus<E> {
    Ready,
    Bypassed,
    MissingInput,
    Failed { error: E, dry: bool },
}

pub struct Sample<V> {
    pub media: DagMedia,
    pub value: V,
}

/// Prepared on the control thread. A value must be a Copy handle whose
/// backing storage remains valid until the backend reuses it.
#[derive(Clone, Debug)]
pub struct Prepared<V, E> {
    plan: Plan,
    slots: Box<[Option<V>]>,
    statuses: Box<[NodeStatus<E>]>,
    bypass: Box<[bool]>,
    inspect: Option<(usize, Option<usize>, DagMedia)>,
}

impl<V: Copy, E: Copy> Prepared<V, E> {
    pub fn new(plan: Plan) -> Self {
        let count = plan.steps().len();
        Self {
            plan,
            slots: vec![None; count].into_boxed_slice(),
            statuses: vec![NodeStatus::MissingInput; count].into_boxed_slice(),
            bypass: vec![false; count].into_boxed_slice(),
            inspect: None,
        }
    }

    pub fn steps(&self) -> &[Step] {
        self.plan.steps()
    }

    /// Rewires a control-thread candidate without losing bypasses or the
    /// inspected endpoint. An input pin follows that input's new producer.
    pub fn rewire(&mut self, replacements: &[Wire]) -> Result<Rewire, DagOrderError> {
        let previous = Arc::clone(&self.plan.1);
        let result = self.plan.rewire(replacements)?;
        if result == Rewire::Recompiled {
            let mut bypass = vec![false; self.bypass.len()].into_boxed_slice();
            let mut inspect = self.inspect;
            for (new, step) in self.plan.steps().iter().enumerate() {
                let old = previous[&step.node];
                bypass[new] = self.bypass[old];
                if let Some((slot, port, media)) = self.inspect {
                    if slot == old {
                        inspect = Some((new, port, media));
                    }
                }
            }
            self.bypass = bypass;
            self.inspect = inspect;
        }
        if result != Rewire::Unchanged {
            self.slots.fill(None);
            self.statuses.fill(NodeStatus::MissingInput);
        }
        Ok(result)
    }

    fn slot(&self, node: &NodeId) -> Result<usize, EditError> {
        self.plan.1.get(node).copied().ok_or(EditError::UnknownNode)
    }

    pub fn set_bypass(&mut self, node: &NodeId, bypass: bool) -> Result<(), EditError> {
        let slot = self.slot(node)?;
        if bypass && self.plan.0[slot].dry_input.is_none() {
            return Err(EditError::NoDryInput);
        }
        self.bypass[slot] = bypass;
        Ok(())
    }

    pub fn set_inspect(&mut self, inspect: Option<Inspect<'_>>) -> Result<(), EditError> {
        let (slot, port) = match inspect {
            None => {
                self.inspect = None;
                return Ok(());
            }
            Some(Inspect::Output(id)) => (self.slot(id)?, None),
            Some(Inspect::Input { node, port }) => (self.slot(node)?, Some(usize::from(port))),
        };
        let source = match port {
            Some(port) => *self.plan.0[slot]
                .inputs
                .get(port)
                .ok_or(EditError::UnknownInput)?,
            None => slot,
        };
        let media = self.plan.0[source].output.ok_or(EditError::NoOutput)?;
        self.inspect = Some((slot, port, media));
        Ok(())
    }

    /// No allocation, deallocation, I/O or locks by the scheduler. The
    /// backend must obey the same constraints and must not mutate upstream
    /// media while writing an output, including before returning an error.
    pub fn tick(&mut self, pts_ns: u64, backend: &mut impl Backend<V, E>) -> Option<Sample<V>> {
        for (index, step) in self.plan.0.iter().enumerate() {
            let (upstream, current) = self.slots.split_at_mut(index);
            let dry = step.dry_input.and_then(|port| upstream[step.inputs[port]]);
            let (value, status) = if self.bypass[index] {
                (
                    dry,
                    if dry.is_some() {
                        NodeStatus::Bypassed
                    } else {
                        NodeStatus::MissingInput
                    },
                )
            } else if step.inputs.iter().any(|&input| upstream[input].is_none()) {
                (None, NodeStatus::MissingInput)
            } else if matches!(step.kernel, Kernel::Boundary(_)) {
                (upstream[step.inputs[0]], NodeStatus::Ready)
            } else {
                match backend.evaluate(pts_ns, step, upstream) {
                    Ok(value) => (value, NodeStatus::Ready),
                    Err(error) => (
                        dry,
                        NodeStatus::Failed {
                            error,
                            dry: dry.is_some(),
                        },
                    ),
                }
            };
            current[0] = value;
            self.statuses[index] = status;
        }
        let (slot, port, media) = self.inspect?;
        let source = port.map_or(slot, |port| self.plan.0[slot].inputs[port]);
        Some(Sample {
            media,
            value: self.slots[source]?,
        })
    }

    pub fn diagnostics(&self) -> impl Iterator<Item = (&Step, NodeStatus<E>)> {
        self.plan.steps().iter().zip(self.statuses.iter().copied())
    }
}

/// One producer and one frame owner. Both directions have a single slot; a
/// full retirement slot defers adoption until the control thread drains it.
pub fn live_plan<V: Copy + Send, E: Copy + Send>(
    initial: Prepared<V, E>,
) -> (PlanControl<V, E>, FramePlan<V, E>) {
    let (control, frames) = frame_exchange(initial);
    (control, FramePlan(frames))
}

/// Single-producer publication of a prepared frame state and its resources.
pub fn frame_exchange<T: Send>(initial: T) -> (FrameControl<T>, FrameState<T>) {
    let exchange = Arc::new(Exchange {
        pending: AtomicPtr::new(ptr::null_mut()),
        retired: AtomicPtr::new(ptr::null_mut()),
    });
    (
        FrameControl(Arc::clone(&exchange)),
        FrameState {
            exchange,
            active: Box::new(initial),
        },
    )
}

struct Exchange<T: Send> {
    pending: AtomicPtr<T>,
    retired: AtomicPtr<T>,
}

fn take_box<T>(slot: &AtomicPtr<T>) -> Option<Box<T>> {
    let raw = slot.swap(ptr::null_mut(), Ordering::AcqRel);
    if raw.is_null() {
        return None;
    }
    // SAFETY: every published pointer comes from Box::into_raw; only the
    // thread that removes it from the slot acquires the Box.
    Some(unsafe { Box::from_raw(raw) })
}

impl<T: Send> Drop for Exchange<T> {
    fn drop(&mut self) {
        take_box(&self.pending);
        take_box(&self.retired);
    }
}

pub type PlanControl<V, E> = FrameControl<Prepared<V, E>>;

pub struct FrameControl<T: Send>(Arc<Exchange<T>>);

impl<T: Send> FrameControl<T> {
    /// Only this producer can fill the pending slot; the frame owner can
    /// only empty it. A true result remains valid until the next publish.
    pub fn can_publish(&self) -> bool {
        self.0.pending.load(Ordering::Acquire).is_null()
    }

    /// Reclaims the retired plan on the calling thread. If publication is
    /// backpressured, returns the candidate unchanged for retry or coalescing.
    pub fn publish(&mut self, candidate: Box<T>) -> Result<(), Box<T>> {
        self.reclaim();
        let raw = Box::into_raw(candidate);
        if self
            .0
            .pending
            .compare_exchange(ptr::null_mut(), raw, Ordering::Release, Ordering::Relaxed)
            .is_ok()
        {
            Ok(())
        } else {
            // SAFETY: the failed exchange did not publish the pointer.
            Err(unsafe { Box::from_raw(raw) })
        }
    }

    pub fn reclaim(&mut self) -> bool {
        take_box(&self.0.retired).is_some()
    }
}

/// Destroy outside the frame loop (shutdown may reclaim heap storage).
pub struct FrameState<T: Send> {
    exchange: Arc<Exchange<T>>,
    active: Box<T>,
}

impl<T: Send> FrameState<T> {
    /// Adopt at most one candidate, returning whether the frame state changed.
    pub fn begin_frame(&mut self) -> bool {
        if self.exchange.retired.load(Ordering::Acquire).is_null() {
            if let Some(next) = take_box(&self.exchange.pending) {
                let old = std::mem::replace(&mut self.active, next);
                self.exchange
                    .retired
                    .store(Box::into_raw(old), Ordering::Release);
                return true;
            }
        }
        false
    }

    pub fn active_mut(&mut self) -> &mut T {
        &mut self.active
    }
}

pub struct FramePlan<V: Send, E: Send>(FrameState<Prepared<V, E>>);

impl<V: Copy + Send, E: Copy + Send> FramePlan<V, E> {
    pub fn tick(&mut self, pts_ns: u64, backend: &mut impl Backend<V, E>) -> Option<Sample<V>> {
        self.0.begin_frame();
        self.0.active_mut().tick(pts_ns, backend)
    }

    pub fn diagnostics(&self) -> impl Iterator<Item = (&Step, NodeStatus<E>)> {
        self.0.active.diagnostics()
    }
}

impl Plan {
    pub fn steps(&self) -> &[Step] {
        &self.0
    }

    /// Single owner; no locks, allocation, retries or I/O in the executor.
    /// A backend must only perform bounded compute, nonblocking GPU submission
    /// and handoff. File/network I/O and fence waits belong on workers.
    /// On error, scratch is incomplete and must not be published as a frame.
    pub fn tick<V: Copy, E>(
        &self,
        pts_ns: u64,
        backend: &mut impl Backend<V, E>,
        slots: &mut [Option<V>],
    ) -> Result<(), TickError<E>> {
        if slots.len() != self.0.len() {
            return Err(TickError::SlotCount);
        }
        for (index, step) in self.0.iter().enumerate() {
            let (upstream, current) = slots.split_at_mut(index);
            if matches!(step.kernel, Kernel::Boundary(_)) {
                current[0] = upstream[step.inputs[0]];
                continue;
            }
            current[0] =
                backend
                    .evaluate(pts_ns, step, upstream)
                    .map_err(|source| TickError::Backend {
                        step: index,
                        source,
                    })?;
        }
        Ok(())
    }
}

#[derive(Debug, Eq, PartialEq)]
pub enum TickError<E> {
    SlotCount,
    Backend { step: usize, source: E },
}

pub trait Backend<V, E> {
    /// `None` means no sample for this tick (or terminal). Return an error
    /// for failed evaluation. Values should be lightweight pool handles.
    fn evaluate(
        &mut self,
        pts_ns: u64,
        step: &Step,
        upstream: &[Option<V>],
    ) -> Result<Option<V>, E>;
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Depth {
    Double,
    Triple,
}

#[derive(Debug, Eq, PartialEq)]
pub enum Offer<T> {
    Accepted,
    Evicted(T),
    Busy(T),
    Poisoned(T),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PollError {
    Busy,
    Poisoned,
}

/// Preallocated mailbox for raw frame handles. Drop-oldest when full; report
/// contention immediately. An evicted handle is returned for explicit recycle.
/// Do not feed encoded interframes through this mailbox: use the stream worker
/// queue with its discontinuity/keyframe contract instead.
pub struct FrameMailbox<T> {
    state: Mutex<FrameQueue<T>>,
    capacity: usize,
}

struct FrameQueue<T> {
    slots: [Option<T>; 3],
    start: usize,
    used: usize,
}

impl<T> FrameMailbox<T> {
    pub fn new(depth: Depth) -> Self {
        Self {
            state: Mutex::new(FrameQueue {
                slots: std::array::from_fn(|_| None),
                start: 0,
                used: 0,
            }),
            capacity: match depth {
                Depth::Double => 2,
                Depth::Triple => 3,
            },
        }
    }

    pub fn offer(&self, frame: T) -> Offer<T> {
        let mut state = match self.state.try_lock() {
            Ok(state) => state,
            Err(TryLockError::WouldBlock) => return Offer::Busy(frame),
            Err(TryLockError::Poisoned(_)) => return Offer::Poisoned(frame),
        };
        let FrameQueue { slots, start, used } = &mut *state;
        let at = (*start + *used) % self.capacity;
        let evicted = slots[at].replace(frame);
        if *used == self.capacity {
            *start = (*start + 1) % self.capacity;
        } else {
            *used += 1;
        }
        evicted.map_or(Offer::Accepted, Offer::Evicted)
    }

    pub fn poll(&self) -> Result<Option<T>, PollError> {
        let mut state = self.state.try_lock().map_err(|error| match error {
            TryLockError::WouldBlock => PollError::Busy,
            TryLockError::Poisoned(_) => PollError::Poisoned,
        })?;
        let FrameQueue { slots, start, used } = &mut *state;
        if *used == 0 {
            return Ok(None);
        }
        let value = slots[*start].take();
        *start = (*start + 1) % self.capacity;
        *used -= 1;
        Ok(value)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn node(scene: &[u32], local: u64) -> NodeId {
        NodeId {
            scene: scene.to_vec(),
            local,
        }
    }

    fn wire(from: &NodeId, to: &NodeId, port: u8) -> Wire {
        Wire {
            from: from.clone(),
            to: to.clone(),
            port,
        }
    }

    #[derive(Default)]
    struct SignalBackend {
        calls: [usize; 8],
        fail_lut: bool,
        fail_mask: bool,
        program: Option<u64>,
        clip: Option<u64>,
    }

    impl Backend<u64, &'static str> for SignalBackend {
        fn evaluate(
            &mut self,
            pts: u64,
            step: &Step,
            upstream: &[Option<u64>],
        ) -> Result<Option<u64>, &'static str> {
            self.calls[step.node.local as usize] += 1;
            let input = |port: usize| upstream[step.inputs[port]].unwrap();
            Ok(match step.kernel {
                Kernel::VideoSource => Some(pts),
                Kernel::MatteSource => Some(2),
                Kernel::Lut3d if self.fail_lut => return Err("broken LUT"),
                Kernel::Lut3d => Some(input(0) + 100),
                Kernel::Mask if self.fail_mask => return Err("broken matte"),
                Kernel::Mask => Some(input(0) * input(1)),
                Kernel::EncodeVideo => {
                    if step.node.local == 5 {
                        self.program = Some(input(0));
                    } else {
                        self.clip = Some(input(0));
                    }
                    Some(input(0))
                }
                _ => panic!("unexpected kernel"),
            })
        }
    }

    #[test]
    fn pinning_a_wire_never_reexecutes_capture_or_changes_program_and_failures_stay_local() {
        let id = |i| node(&[], i);
        let nodes = BTreeMap::from([
            (id(1), Kernel::VideoSource),
            (id(2), Kernel::MatteSource),
            (id(3), Kernel::Lut3d),
            (id(4), Kernel::Mask),
            (id(5), Kernel::EncodeVideo),
            (id(6), Kernel::EncodeVideo),
        ]);
        let link = |a, b, port| wire(&id(a), &id(b), port);
        let wires = [
            link(1, 3, 0),
            link(1, 4, 0),
            link(2, 4, 1),
            link(3, 5, 0),
            link(4, 6, 0),
        ];
        let mut prepared = Prepared::new(Plan::compile(&nodes, &wires).unwrap());
        let mut backend = SignalBackend::default();
        assert!(prepared.tick(7, &mut backend).is_none());
        prepared
            .set_inspect(Some(Inspect::Input {
                node: &id(5),
                port: 0,
            }))
            .unwrap();
        let tap = prepared.tick(7, &mut backend).unwrap();
        assert_eq!((tap.media, tap.value), (DagMedia::Video, 107));
        assert_eq!(
            (backend.calls[1], backend.program, backend.clip),
            (2, Some(107), Some(14))
        );

        assert_eq!(
            prepared.set_bypass(&id(4), true),
            Err(EditError::NoDryInput)
        );
        backend.fail_lut = true;
        backend.fail_mask = true;
        assert_eq!(prepared.tick(8, &mut backend).unwrap().value, 8);
        assert_eq!((backend.program, backend.calls[6]), (Some(8), 2));
        assert!(prepared
            .diagnostics()
            .any(|(step, status)| step.node == id(3)
                && status
                    == NodeStatus::Failed {
                        error: "broken LUT",
                        dry: true
                    }));
        assert!(prepared
            .diagnostics()
            .any(|(step, status)| step.node == id(6) && status == NodeStatus::MissingInput));

        prepared.set_bypass(&id(3), true).unwrap();
        assert_eq!(prepared.tick(9, &mut backend).unwrap().value, 9);
        assert_eq!(backend.calls[3], 3);
        prepared.set_inspect(Some(Inspect::Output(&id(4)))).unwrap();
        assert!(prepared.tick(10, &mut backend).is_none());
    }

    #[test]
    fn hot_swap_keeps_active_plan_on_cycle_and_adopts_valid_wires_at_next_tick() {
        let id = |i| node(&[], i);
        let nodes = BTreeMap::from([
            (id(1), Kernel::VideoSource),
            (id(3), Kernel::Lut3d),
            (id(5), Kernel::EncodeVideo),
        ]);
        let link = |a, b| wire(&id(a), &id(b), 0);
        let initial = Prepared::new(Plan::compile(&nodes, &[link(1, 3), link(3, 5)]).unwrap());
        let (mut control, mut frames) = live_plan(initial);
        let mut backend = SignalBackend::default();
        frames.tick(10, &mut backend);
        assert_eq!(backend.program, Some(110));

        assert_eq!(
            Plan::compile(&nodes, &[link(3, 3), link(3, 5)]).unwrap_err(),
            DagOrderError::Cycle
        );
        frames.tick(11, &mut backend);
        assert_eq!(backend.program, Some(111));

        let mut edited = Plan::compile(&nodes, &[link(1, 3), link(3, 5)]).unwrap();
        assert_eq!(edited.rewire(&[link(1, 5)]), Ok(Rewire::ReusedOrder));
        let candidate = Prepared::new(edited);
        control.publish(Box::new(candidate.clone())).unwrap();
        let pending = control.publish(Box::new(candidate)).unwrap_err();
        assert_eq!(backend.program, Some(111));
        std::thread::scope(|scope| {
            scope
                .spawn(|| frames.tick(12, &mut backend))
                .join()
                .unwrap();
        });
        assert_eq!(backend.program, Some(12));
        assert!(control.reclaim());
        assert!(!control.reclaim());
        control.publish(pending).unwrap();
        frames.tick(13, &mut backend);
        assert_eq!(backend.program, Some(13));
    }

    #[test]
    fn prepared_rewire_preserves_bypass_and_moves_input_pin_at_frame_boundary() {
        let id = |i| node(&[], i);
        let nodes = BTreeMap::from([
            (id(1), Kernel::VideoSource),
            (id(3), Kernel::Lut3d),
            (id(4), Kernel::Lut3d),
            (id(5), Kernel::EncodeVideo),
        ]);
        let link = |a, b| wire(&id(a), &id(b), 0);
        let mut initial =
            Prepared::new(Plan::compile(&nodes, &[link(1, 3), link(3, 4), link(4, 5)]).unwrap());
        initial.set_bypass(&id(3), true).unwrap();
        initial
            .set_inspect(Some(Inspect::Input {
                node: &id(5),
                port: 0,
            }))
            .unwrap();
        let mut candidate = initial.clone();
        let (mut control, mut frames) = live_plan(initial);
        let mut backend = SignalBackend::default();
        assert_eq!(frames.tick(10, &mut backend).unwrap().value, 110);

        assert_eq!(candidate.rewire(&[link(3, 5)]), Ok(Rewire::ReusedOrder));
        control.publish(Box::new(candidate.clone())).unwrap();
        assert_eq!(backend.program, Some(110));
        assert_eq!(frames.tick(11, &mut backend).unwrap().value, 11);
        assert_eq!(backend.program, Some(11));
        assert!(control.reclaim());

        candidate
            .set_inspect(Some(Inspect::Input {
                node: &id(3),
                port: 0,
            }))
            .unwrap();
        assert_eq!(candidate.rewire(&[link(4, 3)]), Err(DagOrderError::Cycle));
        assert_eq!(candidate.tick(12, &mut backend).unwrap().value, 12);
        assert_eq!(
            candidate.rewire(&[link(1, 4), link(4, 3)]),
            Ok(Rewire::Recompiled)
        );
        control.publish(Box::new(candidate)).unwrap();
        assert_eq!(backend.program, Some(12));
        let tap = frames.tick(13, &mut backend).unwrap();
        assert_eq!(
            (tap.media, tap.value, backend.program),
            (DagMedia::Video, 113, Some(113))
        );
        assert_eq!(backend.calls[3], 0);
        assert_eq!(backend.calls[1], 4);
    }

    #[test]
    fn incremental_rewire_rejects_invalid_batches_and_reorders_when_required() {
        let id = |i| node(&[], i);
        let nodes = BTreeMap::from([
            (id(1), Kernel::VideoSource),
            (id(2), Kernel::AudioSource),
            (id(3), Kernel::Lut3d),
            (id(4), Kernel::Transform),
        ]);
        let link = |a, b| wire(&id(a), &id(b), 0);
        let mut plan = Plan::compile(&nodes, &[link(1, 3), link(3, 4)]).unwrap();
        assert_eq!(
            plan.rewire(&[link(1, 4), link(2, 3)]),
            Err(DagOrderError::Ports)
        );
        assert_eq!(plan.steps()[3].inputs.as_ref(), [2]);
        assert_eq!(plan.rewire(&[link(4, 3)]), Err(DagOrderError::Cycle));
        assert_eq!(
            plan.rewire(&[link(4, 3), link(1, 4)]),
            Ok(Rewire::Recompiled)
        );
        assert_eq!(plan.steps()[2].node, id(4));
        assert_eq!(plan.steps()[3].inputs.as_ref(), [2]);
    }

    #[test]
    fn nested_transition_is_deterministic_and_evaluates_fanout_once() {
        let source = node(&[4, 2], 1);
        let export = node(&[4], 1);
        let transition = node(&[], 1);
        let nodes = BTreeMap::from([
            (source.clone(), Kernel::VideoSource),
            (export.clone(), Kernel::SceneVideo),
            (transition.clone(), Kernel::GpuTransition),
        ]);
        let mut wires = [
            wire(&export, &transition, 0),
            wire(&source, &transition, 1),
            wire(&source, &export, 0),
        ];
        let plan = Plan::compile(&nodes, &wires).unwrap();
        wires.reverse();
        let alternate = Plan::compile(&nodes, &wires).unwrap();
        assert_eq!(
            plan.steps()
                .iter()
                .map(|step| &step.node)
                .collect::<Vec<_>>(),
            [&source, &export, &transition]
        );
        assert_eq!(plan.steps()[2].inputs.as_ref(), [1, 0]);
        assert_eq!(plan.steps()[2].inputs, alternate.steps()[2].inputs);

        struct TestBackend(usize);
        impl Backend<u64, ()> for TestBackend {
            fn evaluate(
                &mut self,
                pts: u64,
                step: &Step,
                upstream: &[Option<u64>],
            ) -> Result<Option<u64>, ()> {
                self.0 += 1;
                Ok(Some(
                    step.inputs
                        .iter()
                        .map(|&i| upstream[i].unwrap())
                        .fold(pts, |a, b| a * 10 + b),
                ))
            }
        }
        let mut backend = TestBackend(0);
        let mut slots = [None; 3];
        plan.tick(1, &mut backend, &mut slots).unwrap();
        assert_eq!(slots, [Some(1), Some(11), Some(211)]);
        assert_eq!(backend.0, 3);
    }

    #[test]
    fn rejects_cross_scene_cycles_and_unencoded_output() {
        let a = node(&[], 1);
        let b = node(&[3], 1);
        let nodes = BTreeMap::from([
            (a.clone(), Kernel::Transform),
            (b.clone(), Kernel::SceneVideo),
        ]);
        assert_eq!(
            Plan::compile(&nodes, &[wire(&a, &b, 0), wire(&b, &a, 0)]).unwrap_err(),
            DagOrderError::Cycle
        );
        let nodes = BTreeMap::from([
            (a.clone(), Kernel::VideoSource),
            (b.clone(), Kernel::Output),
        ]);
        assert_eq!(
            Plan::compile(&nodes, &[wire(&a, &b, 0)]).unwrap_err(),
            DagOrderError::Ports
        );
    }

    #[test]
    fn surround_mix_bus_feeds_mux_and_replay_in_port_order() {
        let id = |local| node(&[], local);
        let nodes = BTreeMap::from([
            (id(1), Kernel::AudioSource),
            (id(2), Kernel::AudioSource),
            (
                id(3),
                Kernel::AudioMix {
                    inputs: NonZeroU8::new(2).unwrap(),
                    channels: NonZeroU8::new(6).unwrap(),
                },
            ),
            (id(4), Kernel::AudioBus),
            (id(5), Kernel::EncodeAudio),
            (id(6), Kernel::VideoSource),
            (id(7), Kernel::EncodeVideo),
            (id(8), Kernel::Muxer),
            (id(9), Kernel::Output),
            (id(10), Kernel::Replay),
        ]);
        let link = |a, b, p| wire(&id(a), &id(b), p);
        let wires = [
            link(1, 3, 1),
            link(2, 3, 0),
            link(3, 4, 0),
            link(4, 5, 0),
            link(6, 7, 0),
            link(5, 8, 1),
            link(7, 8, 0),
            link(8, 9, 0),
            link(5, 10, 1),
            link(7, 10, 0),
        ];
        let plan = Plan::compile(&nodes, &wires).unwrap();
        let upstream = |index: usize| {
            plan.steps()[index]
                .inputs
                .iter()
                .map(|&slot| plan.steps()[slot].node.local)
                .collect::<Vec<_>>()
        };
        assert_eq!(upstream(2), [2, 1]);
        assert_eq!(upstream(7), [7, 5]);
        assert_eq!(upstream(9), [7, 5]);
    }

    #[test]
    fn mailbox_drops_oldest_at_configured_depth_and_never_waits_when_busy() {
        for (depth, capacity) in [(Depth::Double, 2), (Depth::Triple, 3)] {
            let mailbox = FrameMailbox::new(depth);
            for n in 0..capacity {
                assert_eq!(mailbox.offer(n), Offer::Accepted);
            }
            assert_eq!(mailbox.offer(capacity), Offer::Evicted(0));
            let guard = mailbox.state.lock().unwrap();
            assert_eq!(mailbox.offer(100), Offer::Busy(100));
            assert_eq!(mailbox.poll(), Err(PollError::Busy));
            drop(guard);
            for n in 1..=capacity {
                assert_eq!(mailbox.poll(), Ok(Some(n)));
            }
            assert_eq!(mailbox.poll(), Ok(None));
        }
    }
}
