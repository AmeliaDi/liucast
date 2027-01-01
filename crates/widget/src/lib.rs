pub mod json;
pub mod reactive;

use std::collections::{BTreeMap, VecDeque};
use std::fmt;

use liucast_core::Rect;

pub type WidgetId = u64;
pub type CanvasId = u64;
pub type ConnectorId = u64;

pub const LAYOUT_SCHEMA_VERSION: u32 = 1;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct NormalizedRect {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

impl NormalizedRect {
    pub fn new(x: f64, y: f64, width: f64, height: f64) -> Result<Self, WidgetError> {
        let rect = Self {
            x,
            y,
            width,
            height,
        };
        if !rect.is_valid() {
            return Err(WidgetError::InvalidLayout(
                "normalized rectangle must fit inside 0..1".into(),
            ));
        }
        Ok(rect)
    }

    pub fn is_valid(self) -> bool {
        self.x.is_finite()
            && self.y.is_finite()
            && self.width.is_finite()
            && self.height.is_finite()
            && self.x >= 0.0
            && self.y >= 0.0
            && self.width > 0.0
            && self.height > 0.0
            && self.x + self.width <= 1.0 + f64::EPSILON
            && self.y + self.height <= 1.0 + f64::EPSILON
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LogicalSize {
    pub width: f64,
    pub height: f64,
}

impl LogicalSize {
    pub fn new(width: f64, height: f64) -> Result<Self, WidgetError> {
        if !width.is_finite() || !height.is_finite() || width <= 0.0 || height <= 0.0 {
            return Err(WidgetError::InvalidLayout(
                "minimum size must be positive and finite".into(),
            ));
        }
        Ok(Self { width, height })
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SafeArea {
    pub top: f64,
    pub right: f64,
    pub bottom: f64,
    pub left: f64,
}

impl Default for SafeArea {
    fn default() -> Self {
        Self {
            top: 0.05,
            right: 0.05,
            bottom: 0.05,
            left: 0.05,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct CanvasSpec {
    pub id: CanvasId,
    pub width: u32,
    pub height: u32,
    pub safe_area: SafeArea,
}

impl CanvasSpec {
    pub fn new(id: CanvasId, width: u32, height: u32) -> Result<Self, WidgetError> {
        if width == 0 || height == 0 {
            return Err(WidgetError::InvalidLayout(
                "canvas dimensions must be non-zero".into(),
            ));
        }
        Ok(Self {
            id,
            width,
            height,
            safe_area: SafeArea::default(),
        })
    }

    pub fn landscape_1080p(id: CanvasId) -> Self {
        Self {
            id,
            width: 1920,
            height: 1080,
            safe_area: SafeArea::default(),
        }
    }

    pub fn portrait_1080x1920(id: CanvasId) -> Self {
        Self {
            id,
            width: 1080,
            height: 1920,
            safe_area: SafeArea::default(),
        }
    }

    pub fn safe_rect(&self) -> Rect {
        let width = f64::from(self.width);
        let height = f64::from(self.height);
        let left = (self.safe_area.left * width).clamp(0.0, width);
        let right = (self.safe_area.right * width).clamp(0.0, width - left);
        let top = (self.safe_area.top * height).clamp(0.0, height);
        let bottom = (self.safe_area.bottom * height).clamp(0.0, height - top);
        Rect::new(left, top, width - left - right, height - top - bottom)
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash)]
pub enum Anchor {
    TopLeft,
    TopRight,
    BottomLeft,
    BottomRight,
    Center,
    Free,
}

impl Anchor {
    fn as_str(self) -> &'static str {
        match self {
            Self::TopLeft => "top-left",
            Self::TopRight => "top-right",
            Self::BottomLeft => "bottom-left",
            Self::BottomRight => "bottom-right",
            Self::Center => "center",
            Self::Free => "free",
        }
    }

    fn parse(value: &str) -> Option<Self> {
        match value {
            "top-left" => Some(Self::TopLeft),
            "top-right" => Some(Self::TopRight),
            "bottom-left" => Some(Self::BottomLeft),
            "bottom-right" => Some(Self::BottomRight),
            "center" => Some(Self::Center),
            "free" => Some(Self::Free),
            _ => None,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct SnapPolicy {
    pub enabled: bool,
    pub snap_to_edges: bool,
    pub snap_to_center: bool,
    pub snap_to_widgets: bool,
    pub snap_to_safe_areas: bool,
    pub grid_px: u32,
    pub threshold_px: f32,
}

impl Default for SnapPolicy {
    fn default() -> Self {
        Self {
            enabled: true,
            snap_to_edges: true,
            snap_to_center: true,
            snap_to_widgets: true,
            snap_to_safe_areas: true,
            grid_px: 8,
            threshold_px: 8.0,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct WidgetPlacement {
    pub canvas_id: CanvasId,
    pub rect: NormalizedRect,
    pub anchor: Anchor,
    pub min_size: LogicalSize,
    pub snap: SnapPolicy,
    pub z_index: i32,
    pub visible: bool,
    pub locked: bool,
}

impl WidgetPlacement {
    pub fn new(canvas_id: CanvasId, rect: NormalizedRect) -> Self {
        Self {
            canvas_id,
            rect,
            anchor: Anchor::Free,
            min_size: LogicalSize {
                width: 16.0,
                height: 16.0,
            },
            snap: SnapPolicy::default(),
            z_index: 0,
            visible: true,
            locked: false,
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Hash)]
pub enum EventTopic {
    Chat,
    Alerts,
    Donations,
    Metrics,
    StreamState,
    Custom(String),
}

impl EventTopic {
    fn as_key(&self) -> String {
        match self {
            Self::Chat => "chat".into(),
            Self::Alerts => "alerts".into(),
            Self::Donations => "donations".into(),
            Self::Metrics => "metrics".into(),
            Self::StreamState => "stream_state".into(),
            Self::Custom(value) => format!("custom:{value}"),
        }
    }

    fn from_key(value: &str) -> Self {
        match value {
            "chat" => Self::Chat,
            "alerts" => Self::Alerts,
            "donations" => Self::Donations,
            "metrics" => Self::Metrics,
            "stream_state" => Self::StreamState,
            _ => Self::Custom(value.strip_prefix("custom:").unwrap_or(value).to_string()),
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct EventFilter {
    pub author_contains: Option<String>,
    pub min_amount_cents: Option<u64>,
    pub include_mock: bool,
}

impl Default for EventFilter {
    fn default() -> Self {
        Self {
            author_contains: None,
            min_amount_cents: None,
            include_mock: true,
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct EventSource {
    pub connector_id: ConnectorId,
    pub topic: EventTopic,
    pub filter: EventFilter,
    pub credential_ref: Option<String>,
}

impl EventSource {
    pub fn new(connector_id: ConnectorId, topic: EventTopic) -> Self {
        Self {
            connector_id,
            topic,
            filter: EventFilter::default(),
            credential_ref: None,
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash)]
pub enum WidgetKind {
    Chat,
    Alert,
    Donation,
    Metrics,
    Text,
    Image,
    Camera,
}

impl WidgetKind {
    fn as_str(self) -> &'static str {
        match self {
            Self::Chat => "chat",
            Self::Alert => "alert",
            Self::Donation => "donation",
            Self::Metrics => "metrics",
            Self::Text => "text",
            Self::Image => "image",
            Self::Camera => "camera",
        }
    }

    fn parse(value: &str) -> Option<Self> {
        match value {
            "chat" => Some(Self::Chat),
            "alert" => Some(Self::Alert),
            "donation" => Some(Self::Donation),
            "metrics" => Some(Self::Metrics),
            "text" => Some(Self::Text),
            "image" => Some(Self::Image),
            "camera" => Some(Self::Camera),
            _ => None,
        }
    }
}

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct WidgetConfig {
    pub title: String,
    pub settings: BTreeMap<String, String>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Widget {
    pub id: WidgetId,
    pub kind: WidgetKind,
    pub event_source: EventSource,
    pub placements: Vec<WidgetPlacement>,
    pub config: WidgetConfig,
    pub enabled: bool,
}

impl Widget {
    pub fn new(
        id: WidgetId,
        kind: WidgetKind,
        event_source: EventSource,
        placements: Vec<WidgetPlacement>,
    ) -> Self {
        Self {
            id,
            kind,
            event_source,
            placements,
            config: WidgetConfig::default(),
            enabled: true,
        }
    }

    pub fn placement(&self, canvas_id: CanvasId) -> Option<&WidgetPlacement> {
        self.placements
            .iter()
            .find(|placement| placement.canvas_id == canvas_id)
    }

    pub fn placement_mut(&mut self, canvas_id: CanvasId) -> Option<&mut WidgetPlacement> {
        self.placements
            .iter_mut()
            .find(|placement| placement.canvas_id == canvas_id)
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct WidgetLayout {
    pub schema_version: u32,
    pub widgets: Vec<Widget>,
}

impl WidgetLayout {
    pub fn new() -> Self {
        Self {
            schema_version: LAYOUT_SCHEMA_VERSION,
            widgets: Vec::new(),
        }
    }

    pub fn add(&mut self, widget: Widget) -> Result<(), WidgetError> {
        if self.widgets.iter().any(|item| item.id == widget.id) {
            return Err(WidgetError::InvalidLayout("duplicate widget id".into()));
        }
        if widget.placements.is_empty() {
            return Err(WidgetError::InvalidLayout(
                "widget needs at least one canvas placement".into(),
            ));
        }
        self.widgets.push(widget);
        Ok(())
    }

    pub fn widget(&self, id: WidgetId) -> Option<&Widget> {
        self.widgets.iter().find(|widget| widget.id == id)
    }

    pub fn widget_mut(&mut self, id: WidgetId) -> Option<&mut Widget> {
        self.widgets.iter_mut().find(|widget| widget.id == id)
    }
}

impl Default for WidgetLayout {
    fn default() -> Self {
        Self::new()
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum WidgetEventKind {
    Chat,
    Alert,
    Donation,
    Metrics,
    StreamState,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum EventOrigin {
    Live,
    Mock,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ChatMessage {
    pub author: String,
    pub text: String,
    pub color: Option<String>,
    pub badges: Vec<String>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct AlertEvent {
    pub kind: String,
    pub username: String,
    pub message: String,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct DonationEvent {
    pub username: String,
    pub amount_cents: u64,
    pub currency: String,
    pub message: String,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct MetricsEvent {
    pub bitrate_bps: u64,
    pub dropped_frames: u64,
    pub viewers: Option<u64>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct StreamStateEvent {
    pub live: bool,
    pub platform: String,
    pub viewers: Option<u64>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum WidgetPayload {
    Chat(ChatMessage),
    Alert(AlertEvent),
    Donation(DonationEvent),
    Metrics(MetricsEvent),
    StreamState(StreamStateEvent),
    Text(String),
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct WidgetEvent {
    pub schema_version: u32,
    pub sequence: u64,
    pub timestamp_ns: u64,
    pub source: EventSource,
    pub kind: WidgetEventKind,
    pub payload: WidgetPayload,
    pub origin: EventOrigin,
}

impl WidgetEvent {
    pub fn new(
        source: EventSource,
        kind: WidgetEventKind,
        payload: WidgetPayload,
        origin: EventOrigin,
    ) -> Self {
        Self {
            schema_version: LAYOUT_SCHEMA_VERSION,
            sequence: 0,
            timestamp_ns: 0,
            source,
            kind,
            payload,
            origin,
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct EventBusStats {
    pub published: u64,
    pub delivered: u64,
    pub dropped: u64,
    pub subscribers: usize,
}

struct Subscriber {
    id: u64,
    topics: Vec<EventTopic>,
    queue: VecDeque<WidgetEvent>,
    capacity: usize,
    dropped: u64,
}

#[derive(Default)]
pub struct EventBus {
    next_sequence: u64,
    subscribers: BTreeMap<u64, Subscriber>,
    published: u64,
    delivered: u64,
    dropped: u64,
}

impl EventBus {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn subscribe(&mut self, topics: Vec<EventTopic>, capacity: usize) -> u64 {
        let id = self.next_sequence;
        self.next_sequence = self.next_sequence.wrapping_add(1);
        self.subscribers.insert(
            id,
            Subscriber {
                id,
                topics,
                queue: VecDeque::new(),
                capacity: capacity.max(1),
                dropped: 0,
            },
        );
        id
    }

    pub fn unsubscribe(&mut self, id: u64) -> bool {
        self.subscribers.remove(&id).is_some()
    }

    // TODO(opt-hw): publish clones one event per subscriber. Use shared Arc
    // payloads, per-subscriber cursors and a lock-free ring for live chat bursts.
    pub fn publish(&mut self, mut event: WidgetEvent) -> usize {
        event.sequence = self.next_sequence;
        self.next_sequence = self.next_sequence.wrapping_add(1);
        if event.timestamp_ns == 0 {
            event.timestamp_ns = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default()
                .as_nanos() as u64;
        }
        self.published += 1;
        let mut delivered = 0;
        for subscriber in self.subscribers.values_mut() {
            if !subscriber.topics.is_empty()
                && !subscriber
                    .topics
                    .iter()
                    .any(|topic| topic == &event.source.topic)
            {
                continue;
            }
            if subscriber.queue.len() >= subscriber.capacity {
                subscriber.dropped += 1;
                self.dropped += 1;
                continue;
            }
            subscriber.queue.push_back(event.clone());
            self.delivered += 1;
            delivered += 1;
        }
        delivered
    }

    pub fn poll(&mut self, subscriber_id: u64) -> Option<WidgetEvent> {
        self.subscribers
            .get_mut(&subscriber_id)
            .and_then(|subscriber| subscriber.queue.pop_front())
    }

    pub fn drain(&mut self, subscriber_id: u64) -> Vec<WidgetEvent> {
        self.subscribers
            .get_mut(&subscriber_id)
            .map(|subscriber| subscriber.queue.drain(..).collect())
            .unwrap_or_default()
    }

    pub fn stats(&self) -> EventBusStats {
        EventBusStats {
            published: self.published,
            delivered: self.delivered,
            dropped: self.dropped,
            subscribers: self.subscribers.len(),
        }
    }

    pub fn subscriber_dropped(&self, subscriber_id: u64) -> Option<u64> {
        self.subscribers
            .get(&subscriber_id)
            .map(|subscriber| subscriber.dropped)
    }

    pub fn subscriber_id_for_test(&self, subscriber_id: u64) -> Option<u64> {
        self.subscribers
            .get(&subscriber_id)
            .map(|subscriber| subscriber.id)
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct SnapGuide {
    pub vertical: Option<f64>,
    pub horizontal: Option<f64>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct SnapResult {
    pub rect: Rect,
    pub guides: Vec<SnapGuide>,
}

#[derive(Clone, Debug)]
struct DragState {
    widget_id: WidgetId,
    canvas_id: CanvasId,
    offset_x: f64,
    offset_y: f64,
}

pub struct WidgetCanvas {
    layout: WidgetLayout,
    canvases: Vec<CanvasSpec>,
    drag: Option<DragState>,
}

impl WidgetCanvas {
    pub fn new(layout: WidgetLayout, canvases: Vec<CanvasSpec>) -> Result<Self, WidgetError> {
        if canvases.is_empty() {
            return Err(WidgetError::InvalidLayout(
                "at least one canvas is required".into(),
            ));
        }
        for widget in &layout.widgets {
            for placement in &widget.placements {
                if !canvases
                    .iter()
                    .any(|canvas| canvas.id == placement.canvas_id)
                {
                    return Err(WidgetError::InvalidLayout(format!(
                        "widget {} references missing canvas {}",
                        widget.id, placement.canvas_id
                    )));
                }
            }
        }
        Ok(Self {
            layout,
            canvases,
            drag: None,
        })
    }

    pub fn layout(&self) -> &WidgetLayout {
        &self.layout
    }

    pub fn into_layout(self) -> WidgetLayout {
        self.layout
    }

    pub fn save_json(&self) -> Result<String, WidgetError> {
        self.layout.to_json_string()
    }

    pub fn load_json(canvases: Vec<CanvasSpec>, text: &str) -> Result<Self, WidgetError> {
        let layout = WidgetLayout::from_json_str(text)?;
        Self::new(layout, canvases)
    }

    pub fn add_widget(&mut self, widget: Widget) -> Result<(), WidgetError> {
        for placement in &widget.placements {
            if !self
                .canvases
                .iter()
                .any(|canvas| canvas.id == placement.canvas_id)
            {
                return Err(WidgetError::InvalidLayout("canvas not found".into()));
            }
        }
        self.layout.add(widget)
    }

    pub fn begin_drag(
        &mut self,
        widget_id: WidgetId,
        canvas_id: CanvasId,
        pointer_x: f64,
        pointer_y: f64,
    ) -> Result<(), WidgetError> {
        let canvas = self
            .canvas(canvas_id)
            .ok_or(WidgetError::InvalidLayout("canvas not found".into()))?;
        let widget = self
            .layout
            .widget(widget_id)
            .ok_or(WidgetError::InvalidLayout("widget not found".into()))?;
        let placement = widget
            .placement(canvas_id)
            .ok_or(WidgetError::InvalidLayout("widget has no placement".into()))?;
        if placement.locked {
            return Err(WidgetError::InvalidInput("widget is locked".into()));
        }
        let rect = self.rect_px(canvas, placement);
        if !rect.contains(liucast_core::Point::new(pointer_x, pointer_y)) {
            return Err(WidgetError::InvalidInput(
                "drag must start inside the widget".into(),
            ));
        }
        self.drag = Some(DragState {
            widget_id,
            canvas_id,
            offset_x: pointer_x - rect.x,
            offset_y: pointer_y - rect.y,
        });
        Ok(())
    }

    pub fn drag_to(&mut self, pointer_x: f64, pointer_y: f64) -> Result<SnapResult, WidgetError> {
        let drag = self
            .drag
            .clone()
            .ok_or(WidgetError::InvalidInput("no active drag".into()))?;
        let canvas = self
            .canvas(drag.canvas_id)
            .cloned()
            .ok_or(WidgetError::InvalidLayout("canvas not found".into()))?;
        let placement = self
            .layout
            .widget(drag.widget_id)
            .and_then(|widget| widget.placement(drag.canvas_id))
            .cloned()
            .ok_or(WidgetError::InvalidLayout(
                "widget placement not found".into(),
            ))?;
        let desired = Rect::new(
            pointer_x - drag.offset_x,
            pointer_y - drag.offset_y,
            placement.rect.width * f64::from(canvas.width),
            placement.rect.height * f64::from(canvas.height),
        );
        let others = self.other_rects(drag.canvas_id, drag.widget_id);
        let result = snap_rect(desired, &canvas, &placement.snap, &others);
        self.set_rect_px(drag.widget_id, drag.canvas_id, result.rect)?;
        Ok(result)
    }

    pub fn end_drag(&mut self) -> Option<WidgetId> {
        self.drag.take().map(|drag| drag.widget_id)
    }

    pub fn is_dragging(&self) -> bool {
        self.drag.is_some()
    }

    pub fn layout_mut(&mut self) -> &mut WidgetLayout {
        &mut self.layout
    }

    pub fn set_placement_visible(
        &mut self,
        widget_id: WidgetId,
        canvas_id: CanvasId,
        visible: bool,
    ) -> Result<(), WidgetError> {
        let placement = self
            .layout
            .widget_mut(widget_id)
            .and_then(|widget| widget.placement_mut(canvas_id))
            .ok_or(WidgetError::InvalidLayout(
                "widget placement not found".into(),
            ))?;
        placement.visible = visible;
        if !visible
            && self
                .drag
                .as_ref()
                .is_some_and(|drag| drag.widget_id == widget_id && drag.canvas_id == canvas_id)
        {
            self.drag = None;
        }
        Ok(())
    }

    pub fn set_placement_locked(
        &mut self,
        widget_id: WidgetId,
        canvas_id: CanvasId,
        locked: bool,
    ) -> Result<(), WidgetError> {
        let placement = self
            .layout
            .widget_mut(widget_id)
            .and_then(|widget| widget.placement_mut(canvas_id))
            .ok_or(WidgetError::InvalidLayout(
                "widget placement not found".into(),
            ))?;
        placement.locked = locked;
        if locked
            && self
                .drag
                .as_ref()
                .is_some_and(|drag| drag.widget_id == widget_id && drag.canvas_id == canvas_id)
        {
            self.drag = None;
        }
        Ok(())
    }

    /// Moves a widget one step forward (`direction > 0`, drawn on top) or
    /// backward (`direction < 0`) in the active canvas stacking order.
    /// Z indices are reassigned consecutively so repeated moves are stable.
    pub fn reorder_z(
        &mut self,
        widget_id: WidgetId,
        canvas_id: CanvasId,
        direction: i32,
    ) -> Result<i32, WidgetError> {
        if self.canvas(canvas_id).is_none() {
            return Err(WidgetError::InvalidLayout("canvas not found".into()));
        }
        let mut ordered: Vec<(i32, WidgetId)> = self
            .layout
            .widgets
            .iter()
            .filter_map(|widget| {
                widget
                    .placement(canvas_id)
                    .map(|placement| (placement.z_index, widget.id))
            })
            .collect();
        ordered.sort_by_key(|(z_index, id)| (*z_index, *id));
        let position = ordered.iter().position(|(_, id)| *id == widget_id).ok_or(
            WidgetError::InvalidLayout("widget placement not found".into()),
        )?;
        let target = if direction > 0 {
            position + 1
        } else if direction < 0 {
            position.saturating_sub(1)
        } else {
            position
        };
        let target = target.min(ordered.len() - 1);
        if target != position {
            ordered.swap(position, target);
            for (index, (_, id)) in ordered.iter().enumerate() {
                if let Some(placement) = self
                    .layout
                    .widget_mut(*id)
                    .and_then(|widget| widget.placement_mut(canvas_id))
                {
                    placement.z_index = index as i32;
                }
            }
        }
        let placement = self
            .layout
            .widget(widget_id)
            .and_then(|widget| widget.placement(canvas_id))
            .ok_or(WidgetError::InvalidLayout(
                "widget placement not found".into(),
            ))?;
        Ok(placement.z_index)
    }

    pub fn resize_widget(
        &mut self,
        widget_id: WidgetId,
        canvas_id: CanvasId,
        width_px: f64,
        height_px: f64,
    ) -> Result<(), WidgetError> {
        let canvas = self
            .canvas(canvas_id)
            .cloned()
            .ok_or(WidgetError::InvalidLayout("canvas not found".into()))?;
        let placement = self
            .layout
            .widget(widget_id)
            .and_then(|widget| widget.placement(canvas_id))
            .cloned()
            .ok_or(WidgetError::InvalidLayout(
                "widget placement not found".into(),
            ))?;
        if placement.locked {
            return Err(WidgetError::InvalidInput("widget is locked".into()));
        }
        let width = width_px.max(placement.min_size.width);
        let height = height_px.max(placement.min_size.height);
        let current = self.rect_px(&canvas, &placement);
        let resized = Rect::new(current.x, current.y, width, height).clamp_to(Rect::new(
            0.0,
            0.0,
            f64::from(canvas.width),
            f64::from(canvas.height),
        ));
        self.set_rect_px(widget_id, canvas_id, resized)
    }

    pub fn rect_px(&self, canvas: &CanvasSpec, placement: &WidgetPlacement) -> Rect {
        Rect::new(
            placement.rect.x * f64::from(canvas.width),
            placement.rect.y * f64::from(canvas.height),
            placement.rect.width * f64::from(canvas.width),
            placement.rect.height * f64::from(canvas.height),
        )
    }

    fn set_rect_px(
        &mut self,
        widget_id: WidgetId,
        canvas_id: CanvasId,
        rect: Rect,
    ) -> Result<(), WidgetError> {
        let canvas = self
            .canvas(canvas_id)
            .ok_or(WidgetError::InvalidLayout("canvas not found".into()))?;
        let width = f64::from(canvas.width);
        let height = f64::from(canvas.height);
        let normalized_width = (rect.width / width).clamp(0.000_001, 1.0);
        let normalized_height = (rect.height / height).clamp(0.000_001, 1.0);
        let normalized = NormalizedRect::new(
            (rect.x / width).clamp(0.0, 1.0 - normalized_width),
            (rect.y / height).clamp(0.0, 1.0 - normalized_height),
            normalized_width,
            normalized_height,
        )?;
        let placement = self
            .layout
            .widget_mut(widget_id)
            .and_then(|widget| widget.placement_mut(canvas_id))
            .ok_or(WidgetError::InvalidLayout(
                "widget placement not found".into(),
            ))?;
        placement.rect = normalized;
        Ok(())
    }

    fn other_rects(&self, canvas_id: CanvasId, except: WidgetId) -> Vec<Rect> {
        let Some(canvas) = self.canvas(canvas_id) else {
            return Vec::new();
        };
        self.layout
            .widgets
            .iter()
            .filter(|widget| widget.id != except && widget.enabled)
            .filter_map(|widget| widget.placement(canvas_id))
            .filter(|placement| placement.visible)
            .map(|placement| self.rect_px(canvas, placement))
            .collect()
    }

    fn canvas(&self, id: CanvasId) -> Option<&CanvasSpec> {
        self.canvases.iter().find(|canvas| canvas.id == id)
    }
}

// TODO(opt-hw): snap currently scans all candidate widgets/edges. Use a spatial
// index and precomputed guide lines when canvases contain many widgets.
pub fn snap_rect(
    rect: Rect,
    canvas: &CanvasSpec,
    policy: &SnapPolicy,
    others: &[Rect],
) -> SnapResult {
    if !policy.enabled {
        return SnapResult {
            rect,
            guides: Vec::new(),
        };
    }
    let canvas_rect = Rect::new(0.0, 0.0, f64::from(canvas.width), f64::from(canvas.height));
    let safe = canvas.safe_rect();
    let threshold = policy.threshold_px.abs() as f64;
    let mut x_edges = Vec::new();
    let mut x_centers = Vec::new();
    let mut y_edges = Vec::new();
    let mut y_centers = Vec::new();
    if policy.snap_to_edges {
        x_edges.extend([canvas_rect.x, canvas_rect.right()]);
        y_edges.extend([canvas_rect.y, canvas_rect.bottom()]);
    }
    if policy.snap_to_center {
        x_centers.push(canvas_rect.x + canvas_rect.width * 0.5);
        y_centers.push(canvas_rect.y + canvas_rect.height * 0.5);
    }
    if policy.snap_to_safe_areas {
        x_edges.extend([safe.x, safe.right()]);
        y_edges.extend([safe.y, safe.bottom()]);
    }
    if policy.snap_to_widgets {
        for other in others {
            x_edges.extend([other.x, other.right()]);
            y_edges.extend([other.y, other.bottom()]);
            x_centers.push(other.x + other.width * 0.5);
            y_centers.push(other.y + other.height * 0.5);
        }
    }
    if policy.grid_px > 0 {
        let grid = f64::from(policy.grid_px);
        x_edges.push((rect.x / grid).round() * grid);
        x_edges.push((rect.right() / grid).round() * grid);
        y_edges.push((rect.y / grid).round() * grid);
        y_edges.push((rect.bottom() / grid).round() * grid);
    }

    let (mut x, vertical) = snap_axis(rect.x, rect.width, &x_edges, &x_centers, threshold);
    let (mut y, horizontal) = snap_axis(rect.y, rect.height, &y_edges, &y_centers, threshold);
    let mut snapped = Rect::new(x, y, rect.width, rect.height).clamp_to(canvas_rect);
    snapped.x = snapped.x.clamp(0.0, canvas_rect.right() - snapped.width);
    snapped.y = snapped.y.clamp(0.0, canvas_rect.bottom() - snapped.height);
    x = snapped.x;
    y = snapped.y;
    SnapResult {
        rect: Rect::new(x, y, snapped.width, snapped.height),
        guides: vec![SnapGuide {
            vertical,
            horizontal,
        }],
    }
}

fn snap_axis(
    origin: f64,
    extent: f64,
    edge_targets: &[f64],
    center_targets: &[f64],
    threshold: f64,
) -> (f64, Option<f64>) {
    let mut best = threshold + 1.0;
    let mut result = origin;
    let mut guide = None;
    for target in edge_targets {
        for (delta, candidate_origin) in [
            (origin - target, *target),
            (origin + extent - target, target - extent),
        ] {
            let distance = delta.abs();
            if distance <= threshold && distance < best {
                best = distance;
                result = candidate_origin;
                guide = Some(*target);
            }
        }
    }
    for target in center_targets {
        let delta = origin + extent * 0.5 - target;
        let distance = delta.abs();
        if distance <= threshold && distance < best {
            best = distance;
            result = target - extent * 0.5;
            guide = Some(*target);
        }
    }
    (result, guide)
}

pub struct MockConnector {
    events: Vec<WidgetEvent>,
    cursor: usize,
}

impl MockConnector {
    pub fn new(events: Vec<WidgetEvent>) -> Self {
        Self { events, cursor: 0 }
    }

    pub fn demo() -> Self {
        let chat = EventSource::new(0, EventTopic::Chat);
        let alerts = EventSource::new(0, EventTopic::Alerts);
        let donations = EventSource::new(0, EventTopic::Donations);
        let metrics = EventSource::new(0, EventTopic::Metrics);
        let state = EventSource::new(0, EventTopic::StreamState);
        Self::new(vec![
            WidgetEvent::new(
                chat,
                WidgetEventKind::Chat,
                WidgetPayload::Chat(ChatMessage {
                    author: "viewer".into(),
                    text: "Hola LiuCast".into(),
                    color: Some("#80c0ff".into()),
                    badges: vec!["subscriber".into()],
                }),
                EventOrigin::Mock,
            ),
            WidgetEvent::new(
                alerts,
                WidgetEventKind::Alert,
                WidgetPayload::Alert(AlertEvent {
                    kind: "follow".into(),
                    username: "new_viewer".into(),
                    message: "te ha seguido".into(),
                }),
                EventOrigin::Mock,
            ),
            WidgetEvent::new(
                donations,
                WidgetEventKind::Donation,
                WidgetPayload::Donation(DonationEvent {
                    username: "supporter".into(),
                    amount_cents: 500,
                    currency: "EUR".into(),
                    message: "para el directo".into(),
                }),
                EventOrigin::Mock,
            ),
            WidgetEvent::new(
                metrics,
                WidgetEventKind::Metrics,
                WidgetPayload::Metrics(MetricsEvent {
                    bitrate_bps: 6_000_000,
                    dropped_frames: 0,
                    viewers: Some(42),
                }),
                EventOrigin::Mock,
            ),
            WidgetEvent::new(
                state,
                WidgetEventKind::StreamState,
                WidgetPayload::StreamState(StreamStateEvent {
                    live: true,
                    platform: "mock".into(),
                    viewers: Some(42),
                }),
                EventOrigin::Mock,
            ),
        ])
    }

    pub fn reset(&mut self) {
        self.cursor = 0;
    }

    pub fn next_event(&mut self) -> Option<WidgetEvent> {
        let event = self.events.get(self.cursor).cloned();
        if event.is_some() {
            self.cursor += 1;
        }
        event
    }

    pub fn publish_all(&mut self, bus: &mut EventBus) -> usize {
        self.reset();
        let mut published = 0;
        while let Some(event) = self.next_event() {
            published += usize::from(bus.publish(event) > 0);
        }
        published
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum WidgetError {
    InvalidLayout(String),
    InvalidInput(String),
    Json(String),
}

impl fmt::Display for WidgetError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidLayout(message) => write!(f, "invalid widget layout: {message}"),
            Self::InvalidInput(message) => write!(f, "invalid widget input: {message}"),
            Self::Json(message) => write!(f, "widget JSON error: {message}"),
        }
    }
}

impl std::error::Error for WidgetError {}

#[cfg(test)]
mod tests {
    use super::*;

    fn widget(id: WidgetId, canvas_id: CanvasId) -> Widget {
        Widget::new(
            id,
            WidgetKind::Chat,
            EventSource::new(0, EventTopic::Chat),
            vec![WidgetPlacement::new(
                canvas_id,
                NormalizedRect::new(0.1, 0.1, 0.2, 0.2).unwrap(),
            )],
        )
    }

    #[test]
    fn snap_uses_edges_grid_safe_area_and_other_widgets() {
        let canvas = CanvasSpec::landscape_1080p(1);
        let policy = SnapPolicy {
            grid_px: 0,
            ..SnapPolicy::default()
        };
        let rect = Rect::new(3.0, 4.0, 200.0, 100.0);
        let snapped = snap_rect(rect, &canvas, &policy, &[]);
        assert_eq!(snapped.rect.x, 0.0);
        assert_eq!(snapped.rect.y, 0.0);
        let other = Rect::new(500.0, 500.0, 200.0, 100.0);
        let snapped = snap_rect(
            Rect::new(497.0, 505.0, 200.0, 100.0),
            &canvas,
            &policy,
            &[other],
        );
        assert_eq!(snapped.rect.x, 500.0);
        assert_eq!(snapped.rect.y, 500.0);
    }

    #[test]
    fn drag_is_independent_per_canvas_and_saved() {
        let layout = WidgetLayout {
            schema_version: LAYOUT_SCHEMA_VERSION,
            widgets: vec![widget(1, 1)],
        };
        let mut canvas = WidgetCanvas::new(
            layout,
            vec![
                CanvasSpec::landscape_1080p(1),
                CanvasSpec::portrait_1080x1920(2),
            ],
        )
        .unwrap();
        canvas.begin_drag(1, 1, 200.0, 120.0).unwrap();
        let result = canvas.drag_to(3.0, 4.0).unwrap();
        assert_eq!(result.rect.x, 0.0);
        assert_eq!(result.rect.y, 0.0);
        assert_eq!(canvas.end_drag(), Some(1));
        canvas
            .add_widget(Widget::new(
                2,
                WidgetKind::Metrics,
                EventSource::new(0, EventTopic::Metrics),
                vec![WidgetPlacement::new(
                    2,
                    NormalizedRect::new(0.0, 0.0, 0.3, 0.2).unwrap(),
                )],
            ))
            .unwrap();
        let json = canvas.save_json().unwrap();
        let restored = WidgetCanvas::load_json(
            vec![
                CanvasSpec::landscape_1080p(1),
                CanvasSpec::portrait_1080x1920(2),
            ],
            &json,
        )
        .unwrap();
        assert_eq!(restored.layout().widgets.len(), 2);
        assert_eq!(
            restored.layout().widgets[0].placement(1).unwrap().rect.x,
            0.0
        );
    }

    #[test]
    fn locked_widget_rejects_drag_and_resize_and_survives_json() {
        let layout = WidgetLayout {
            schema_version: LAYOUT_SCHEMA_VERSION,
            widgets: vec![widget(1, 1)],
        };
        let mut canvas = WidgetCanvas::new(
            layout,
            vec![
                CanvasSpec::landscape_1080p(1),
                CanvasSpec::portrait_1080x1920(2),
            ],
        )
        .unwrap();
        canvas.set_placement_locked(1, 1, true).unwrap();
        let rect = canvas
            .layout()
            .widget(1)
            .unwrap()
            .placement(1)
            .unwrap()
            .rect;
        let canvas_spec = CanvasSpec::landscape_1080p(1);
        let px = canvas.rect_px(
            &canvas_spec,
            canvas.layout().widget(1).unwrap().placement(1).unwrap(),
        );
        assert!(canvas.begin_drag(1, 1, px.x + 10.0, px.y + 10.0).is_err());
        assert!(canvas.resize_widget(1, 1, 500.0, 400.0).is_err());
        assert!(rect.is_valid());
        let json = canvas.save_json().unwrap();
        assert!(json.contains("\"locked\":true"));
        let restored = WidgetCanvas::load_json(
            vec![
                CanvasSpec::landscape_1080p(1),
                CanvasSpec::portrait_1080x1920(2),
            ],
            &json,
        )
        .unwrap();
        assert!(
            restored
                .layout()
                .widget(1)
                .unwrap()
                .placement(1)
                .unwrap()
                .locked
        );
        // Older layouts without the `locked` field keep working and default
        // to unlocked.
        let legacy = json.replace(",\"locked\":true", "");
        let legacy = legacy.replace(",\"locked\":false", "");
        let restored = WidgetCanvas::load_json(
            vec![
                CanvasSpec::landscape_1080p(1),
                CanvasSpec::portrait_1080x1920(2),
            ],
            &legacy,
        )
        .unwrap();
        assert!(
            !restored
                .layout()
                .widget(1)
                .unwrap()
                .placement(1)
                .unwrap()
                .locked
        );
    }

    #[test]
    fn reorder_z_stacks_widgets_deterministically() {
        let mut layout = WidgetLayout {
            schema_version: LAYOUT_SCHEMA_VERSION,
            widgets: vec![widget(1, 1), widget(2, 1), widget(3, 1)],
        };
        for (index, id) in [1_u64, 2, 3].into_iter().enumerate() {
            layout
                .widget_mut(id)
                .unwrap()
                .placement_mut(1)
                .unwrap()
                .z_index = index as i32;
        }
        let mut canvas = WidgetCanvas::new(layout, vec![CanvasSpec::landscape_1080p(1)]).unwrap();
        assert_eq!(canvas.reorder_z(1, 1, 1).unwrap(), 1);
        let z = |canvas: &WidgetCanvas, id| {
            canvas
                .layout()
                .widget(id)
                .unwrap()
                .placement(1)
                .unwrap()
                .z_index
        };
        assert_eq!(z(&canvas, 2), 0);
        assert_eq!(z(&canvas, 1), 1);
        assert_eq!(z(&canvas, 3), 2);
        assert_eq!(canvas.reorder_z(1, 1, 1).unwrap(), 2);
        assert_eq!(canvas.reorder_z(2, 1, -1).unwrap(), 0);
        assert_eq!(canvas.reorder_z(3, 1, 1).unwrap(), 2);
        canvas.set_placement_visible(3, 1, false).unwrap();
        assert!(
            !canvas
                .layout()
                .widget(3)
                .unwrap()
                .placement(1)
                .unwrap()
                .visible
        );
    }

    #[test]
    fn event_bus_drops_for_slow_subscriber_without_blocking_others() {
        let mut bus = EventBus::new();
        let slow = bus.subscribe(vec![EventTopic::Chat], 1);
        let fast = bus.subscribe(vec![EventTopic::Chat], 8);
        let source = EventSource::new(0, EventTopic::Chat);
        let event = WidgetEvent::new(
            source,
            WidgetEventKind::Chat,
            WidgetPayload::Chat(ChatMessage {
                author: "a".into(),
                text: "one".into(),
                color: None,
                badges: vec![],
            }),
            EventOrigin::Mock,
        );
        assert_eq!(bus.publish(event.clone()), 2);
        assert_eq!(bus.publish(event), 1);
        assert_eq!(bus.subscriber_dropped(slow), Some(1));
        assert_eq!(bus.drain(fast).len(), 2);
        assert_eq!(bus.subscriber_dropped(fast), Some(0));
    }

    #[test]
    fn mock_connector_publishes_offline_chat_alerts_and_metrics() {
        let mut bus = EventBus::new();
        let subscriber = bus.subscribe(Vec::new(), 16);
        let mut connector = MockConnector::demo();
        assert_eq!(connector.publish_all(&mut bus), 5);
        let events = bus.drain(subscriber);
        assert_eq!(events.len(), 5);
        assert!(events
            .iter()
            .any(|event| matches!(event.payload, WidgetPayload::Donation(_))));
        assert!(events.iter().all(|event| event.origin == EventOrigin::Mock));
        assert_eq!(bus.stats().dropped, 0);
    }
}
