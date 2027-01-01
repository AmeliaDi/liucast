//! Bounded declarative overlays. The caller owns the clock and I/O.

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::fs::File;
use std::io::Read;
use std::path::Path;

use liucast_blood::{
    widget_events, widget_metrics, widget_profile_order, BloodError, WidgetEventTarget,
    WidgetMetric, WidgetProfileNode, WIDGET_PROFILE_LIMIT,
};
use liucast_encoding::{parse_json, to_json, JsonValue};

use crate::json::{as_array, get};
use crate::{EventOrigin, WidgetError, WidgetEvent, WidgetPayload};

pub const MAX_DOCUMENT_BYTES: usize = 128 * 1024;
const MAX_EVENTS: usize = 256;
const MAX_LINE_BYTES: usize = 240;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Kind {
    Chat,
    Alert,
    Goal,
    Label,
    Overlay,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{ChatMessage, EventSource, EventTopic, WidgetEventKind};

    fn profile(target: u64) -> Profile {
        Profile::parse(&format!(r##"{{"schema_version":1,"theme":{{"foreground":"#ffffff","background":"#101010","accent":"#2200ff"}},"nodes":[{{"node":3,"kind":"alert","x":0,"y":0,"width":90,"ttl_ms":1000}},{{"node":1,"kind":"chat","x":0,"y":0,"width":90}},{{"node":2,"kind":"goal","x":0,"y":0,"width":90,"target":{target}}}]}}"##)).unwrap()
    }

    #[test]
    fn reactive_batch_bounded_and_idempotent_across_mass_reload() {
        let mut feed = EventBatch::default();
        for n in 1..=10_000 {
            let event = WidgetEvent::new(
                EventSource::new(1, EventTopic::Chat),
                WidgetEventKind::Chat,
                WidgetPayload::Chat(ChatMessage {
                    author: "A".into(),
                    text: n.to_string(),
                    color: None,
                    badges: Vec::new(),
                }),
                EventOrigin::Live,
            );
            assert!(feed.append_live(&[event]).unwrap());
        }
        assert_eq!(feed.0.len(), 256);
        let payload = feed.to_json().unwrap();
        let mut state = State::default();
        state.replace(profile(100));
        assert!(state
            .ingest(EventBatch::parse(&payload).unwrap(), 0)
            .unwrap());
        let delta = r#"{"schema_version":1,"events":[{"sequence":10001,"kind":"value","node":2,"value":50},{"sequence":10002,"kind":"alert","text":"joined"}]}"#;
        assert!(state
            .ingest(EventBatch::parse(delta).unwrap(), 100)
            .unwrap());
        for i in 0..1_000 {
            state.replace(profile(if i % 2 == 0 { 200 } else { 100 }));
            assert!(!state
                .ingest(EventBatch::parse(delta).unwrap(), 500)
                .unwrap());
        }
        let panels: Vec<_> = state.panels(900).unwrap().collect();
        assert_eq!(
            panels[0].lines,
            ["A: 9997", "A: 9998", "A: 9999", "A: 10000"]
        );
        assert_eq!(panels[1].progress_percent, Some(50));
        assert_eq!(panels[2].opacity, 127);
        assert_eq!(state.panels(1100).unwrap().count(), 2);
    }

    #[test]
    fn batch_keeps_only_latest_bound_updates_and_preserves_previous_chat() {
        let mut state = State::default();
        state.replace(profile(100));
        let initial =
            r#"{"schema_version":1,"events":[{"sequence":2,"kind":"chat","text":"older"}]}"#;
        state
            .ingest(EventBatch::parse(initial).unwrap(), 0)
            .unwrap();
        let next = r#"{"schema_version":1,"events":[
            {"sequence":1,"kind":"chat","text":"stale"},
            {"sequence":3,"kind":"value","node":2,"value":10},
            {"sequence":4,"kind":"chat","text":"newer"},
            {"sequence":5,"kind":"value","node":2,"value":75},
            {"sequence":6,"kind":"label","node":2,"text":"wrong kind"},
            {"sequence":7,"kind":"alert","text":"old alert"},
            {"sequence":8,"kind":"alert","text":"new alert"},
            {"sequence":9,"kind":"value","node":99,"value":100}
        ]}"#;
        assert!(state.ingest(EventBatch::parse(next).unwrap(), 50).unwrap());
        assert!(!state.ingest(EventBatch::parse(next).unwrap(), 250).unwrap());
        assert_eq!(state.last_sequence, 9);
        assert_eq!(state.values.len(), 1);
        assert!(state.labels.is_empty());
        let panels: Vec<_> = state.panels(850).unwrap().collect();
        assert_eq!(panels[0].lines, ["older", "newer"]);
        assert_eq!(panels[1].progress_percent, Some(75));
        assert_eq!(panels[2].lines, ["new alert"]);
        assert_eq!(panels[2].opacity, 127);
    }

    #[test]
    fn profile_decodes_mixed_case_theme_and_identifies_corrupt_field() {
        let profile = |accent: &str| {
            format!(
                r##"{{"schema_version":1,"theme":{{"foreground":"#12aBff","background":"#000000","accent":"{accent}"}},"nodes":[{{"node":1,"kind":"chat","x":0,"y":0,"width":32}}]}}"##
            )
        };
        let valid = Profile::parse(&profile("#ABCDeF")).unwrap();
        let theme = valid.definitions()[0].theme;
        assert_eq!(theme.foreground, [0x12, 0xab, 0xff]);
        assert_eq!(theme.accent, [0xab, 0xcd, 0xef]);
        for corrupt in ["#ABCDeG", "#12345", "x123456"] {
            assert!(Profile::parse(&profile(corrupt))
                .unwrap_err()
                .to_string()
                .contains("`accent` must be #RRGGBB"));
        }
    }

    #[test]
    fn profile_validates_bindings_and_orders_full_width_node_ids() {
        let parse = |nodes: &str| {
            Profile::parse(&format!(
                r##"{{"schema_version":1,"theme":{{"foreground":"#ffffff","background":"#101010","accent":"#2200ff"}},"nodes":[{nodes}]}}"##
            ))
        };
        let node = |id: u64, kind: &str, fields: &str| {
            format!(r#"{{"node":{id},"kind":"{kind}","x":0,"y":0,"width":90{fields}}}"#)
        };
        let high = (1 << 53) - 1;
        let valid = parse(
            &[
                node(high, "alert", r#", "ttl_ms":30000"#),
                node(9, "alert", r#", "ttl_ms":500"#),
                node(1, "goal", r#", "target":4294967295"#),
            ]
            .join(","),
        )
        .unwrap();
        assert_eq!(
            valid
                .definitions()
                .iter()
                .map(|definition| definition.node)
                .collect::<Vec<_>>(),
            [1, 9, high]
        );
        let duplicate = [node(high, "chat", ""), node(high, "overlay", "")].join(",");
        assert!(parse(&duplicate)
            .unwrap_err()
            .to_string()
            .contains(&format!("duplicate widget node {high}")));
        for (kind, fields, expected) in [
            ("chat", r#", "ttl_ms":null"#, "ttl_ms belongs to alerts"),
            (
                "alert",
                r#", "target":1, "ttl_ms":500"#,
                "target belongs to goals",
            ),
            ("alert", "", "`ttl_ms`"),
            ("alert", r#", "ttl_ms":499"#, "`ttl_ms`"),
            ("alert", r#", "ttl_ms":30001"#, "`ttl_ms`"),
            ("goal", "", "`target`"),
            ("goal", r#", "target":1.5"#, "`target`"),
            ("goal", r#", "target":4294967296"#, "`target`"),
        ] {
            assert!(parse(&node(1, kind, fields))
                .unwrap_err()
                .to_string()
                .contains(expected));
        }
    }

    #[test]
    fn rejects_corrupt_or_oversize_documents_and_non_monotonic_events() {
        assert!(Profile::parse(&" ".repeat(MAX_DOCUMENT_BYTES + 1)).is_err());
        assert!(Profile::parse(r#"{"schema_version":1,"schema_version":1}"#).is_err());
        assert!(EventBatch::parse(r#"{"schema_version":1,"events":[{"sequence":2,"kind":"chat","text":"a"},{"sequence":2,"kind":"chat","text":"b"}]}"#).is_err());
        assert!(EventBatch::parse(
            r#"{"schema_version":1,"events":[{"sequence":1.5,"kind":"chat","text":"a"}]}"#
        )
        .is_err());
    }
}

#[derive(Clone, Copy, Debug)]
pub struct Theme {
    pub foreground: [u8; 3],
    pub background: [u8; 3],
    pub accent: [u8; 3],
}

#[derive(Clone, Debug)]
pub struct Definition {
    pub node: u64,
    pub kind: Kind,
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub theme: Theme,
    text: String,
    target: u64,
    ttl_ms: u64,
}

#[derive(Clone, Debug)]
pub struct Profile {
    definitions: Vec<Definition>,
}

fn invalid(message: impl Into<String>) -> WidgetError {
    WidgetError::InvalidInput(message.into())
}

fn object(value: &JsonValue, allowed: &[&str]) -> Result<(), WidgetError> {
    let JsonValue::Object(fields) = value else {
        return Err(invalid("expected object"));
    };
    let mut seen = BTreeSet::new();
    for (key, _) in fields {
        if !allowed.contains(&key.as_str()) || !seen.insert(key) {
            return Err(invalid(format!("unknown or repeated field `{key}`")));
        }
    }
    Ok(())
}

fn text(value: &JsonValue, key: &str) -> Result<String, WidgetError> {
    let s = get(value, key)?
        .as_str()
        .ok_or_else(|| invalid(format!("`{key}` must be text")))?;
    if s.len() > MAX_LINE_BYTES || s.chars().any(char::is_control) {
        return Err(invalid(format!("`{key}` exceeds text limits")));
    }
    Ok(s.to_owned())
}

fn integer(value: &JsonValue, key: &str, low: u64, high: u64) -> Result<u64, WidgetError> {
    get(value, key)?
        .as_f64()
        .filter(|n| n.fract() == 0.0 && *n >= low as f64 && *n <= high as f64)
        .map(|n| n as u64)
        .ok_or_else(|| invalid(format!("`{key}` must be an integer in {low}..={high}")))
}

fn binding_number(value: &JsonValue, key: &str) -> Option<u32> {
    // Preserve presence for ownership checks; zero is invalid for both binding fields.
    value.get(key).map(|field| {
        field
            .as_f64()
            .filter(|n| n.fract() == 0.0 && (0.0..=f64::from(u32::MAX)).contains(n))
            .map_or(0, |n| n as u32)
    })
}

fn document(input: &str) -> Result<JsonValue, WidgetError> {
    if input.len() > MAX_DOCUMENT_BYTES {
        return Err(invalid("widget document exceeds 128 KiB"));
    }
    parse_json(input).map_err(|error| WidgetError::Json(error.to_string()))
}

/// I/O helper for the widget worker and offline diagnostics, never a frame thread.
pub fn read_document(path: &Path) -> Result<String, WidgetError> {
    let io = |error: std::io::Error| invalid(format!("{}: {error}", path.display()));
    if !path.metadata().map_err(io)?.is_file() {
        return Err(invalid(format!(
            "{}: expected a regular file",
            path.display()
        )));
    }
    let file = File::open(path).map_err(io)?;
    if !file.metadata().map_err(io)?.is_file() {
        return Err(invalid(format!(
            "{}: expected a regular file",
            path.display()
        )));
    }
    let mut bytes = Vec::new();
    file.take(MAX_DOCUMENT_BYTES as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(io)?;
    if bytes.len() > MAX_DOCUMENT_BYTES {
        return Err(invalid("widget document exceeds 128 KiB"));
    }
    String::from_utf8(bytes).map_err(|_| invalid("widget document must be UTF-8"))
}

impl Profile {
    pub fn parse(input: &str) -> Result<Self, WidgetError> {
        let root = document(input)?;
        object(&root, &["schema_version", "theme", "nodes"])?;
        integer(&root, "schema_version", 1, 1)?;
        let theme = get(&root, "theme")?;
        const COLORS: [&str; 3] = ["foreground", "background", "accent"];
        object(theme, &COLORS)?;
        let [foreground, background, accent] = COLORS.map(|key| text(theme, key));
        let [foreground, background, accent] =
            liucast_blood::widget_theme([&foreground?, &background?, &accent?]).map_err(
                |error| match error {
                    BloodError::BloodStatus(field @ 12..=14) => invalid(format!(
                        "`{}` must be #RRGGBB",
                        COLORS[(field - 12) as usize]
                    )),
                    other => invalid(format!("Blood widget theme: {other}")),
                },
            )?;
        let theme = Theme {
            foreground,
            background,
            accent,
        };
        let nodes = as_array(get(&root, "nodes")?)?;
        if nodes.len() > WIDGET_PROFILE_LIMIT {
            return Err(invalid(format!(
                "widget profile exceeds {WIDGET_PROFILE_LIMIT} nodes"
            )));
        }
        let mut bindings = Vec::with_capacity(nodes.len());
        let mut definitions = Vec::with_capacity(nodes.len());
        for value in nodes {
            object(
                value,
                &[
                    "node", "kind", "x", "y", "width", "text", "target", "ttl_ms",
                ],
            )?;
            let node = integer(value, "node", 1, (1 << 53) - 1)?;
            let (kind, wire_kind) = match text(value, "kind")?.as_str() {
                "chat" => (Kind::Chat, 0),
                "alert" => (Kind::Alert, 1),
                "goal" => (Kind::Goal, 2),
                "label" => (Kind::Label, 3),
                "overlay" => (Kind::Overlay, 4),
                _ => return Err(invalid("unknown overlay kind")),
            };
            let target = binding_number(value, "target");
            let ttl_ms = binding_number(value, "ttl_ms");
            bindings.push(WidgetProfileNode {
                id: node,
                kind: wire_kind,
                target,
                ttl_ms,
            });
            definitions.push(Some(Definition {
                node,
                kind,
                theme,
                x: integer(value, "x", 0, 8192)? as i32,
                y: integer(value, "y", 0, 8192)? as i32,
                width: integer(value, "width", 32, 512)? as u32,
                text: if value.get("text").is_some() {
                    text(value, "text")?
                } else {
                    String::new()
                },
                target: u64::from(target.unwrap_or(0)),
                ttl_ms: u64::from(ttl_ms.unwrap_or(0)),
            }));
        }
        let order = widget_profile_order(&bindings).map_err(|error| match error {
            BloodError::BloodStatus(23) => {
                invalid("ttl_ms belongs to alerts; target belongs to goals")
            }
            BloodError::BloodStatus(24) => invalid("`ttl_ms` must be an integer in 500..=30000"),
            BloodError::BloodStatus(25) => invalid("`target` must be an integer in 1..=4294967295"),
            BloodError::BloodStatus(code @ 32..=47) if ((code - 32) as usize) < bindings.len() => {
                invalid(format!(
                    "duplicate widget node {}",
                    bindings[(code - 32) as usize].id
                ))
            }
            other => invalid(format!("Blood widget profile: {other}")),
        })?;
        let definitions = order
            .into_iter()
            .map(|slot| {
                definitions[slot]
                    .take()
                    .ok_or_else(|| invalid("Blood repeated widget slot"))
            })
            .collect::<Result<_, _>>()?;
        Ok(Self { definitions })
    }

    pub fn definitions(&self) -> &[Definition] {
        &self.definitions
    }
}

enum Event {
    Chat(String),
    Alert(String),
    Value(u64, u64),
    Label(u64, String),
}

impl Event {
    fn target(&self) -> WidgetEventTarget {
        match *self {
            Self::Chat(_) => WidgetEventTarget::Chat,
            Self::Alert(_) => WidgetEventTarget::Alert,
            Self::Value(node, _) => WidgetEventTarget::Goal(node),
            Self::Label(node, _) => WidgetEventTarget::Label(node),
        }
    }
}

#[derive(Default)]
pub struct EventBatch(VecDeque<(u64, Event)>);

impl EventBatch {
    pub fn parse(input: &str) -> Result<Self, WidgetError> {
        let root = document(input)?;
        object(&root, &["schema_version", "events"])?;
        integer(&root, "schema_version", 1, 1)?;
        let events = as_array(get(&root, "events")?)?;
        if events.len() > MAX_EVENTS {
            return Err(invalid("event batch exceeds 256 entries"));
        }
        let mut previous = 0;
        let mut batch = VecDeque::with_capacity(events.len());
        for value in events {
            let kind = text(value, "kind")?;
            let id = integer(value, "sequence", previous + 1, (1 << 53) - 1)?;
            previous = id;
            let node = || integer(value, "node", 1, (1 << 53) - 1);
            let event = match kind.as_str() {
                "chat" | "alert" => {
                    object(value, &["sequence", "kind", "text"])?;
                    let body = text(value, "text")?;
                    if kind == "chat" {
                        Event::Chat(body)
                    } else {
                        Event::Alert(body)
                    }
                }
                "value" => {
                    object(value, &["sequence", "kind", "node", "value"])?;
                    Event::Value(node()?, integer(value, "value", 0, u32::MAX.into())?)
                }
                "label" => {
                    object(value, &["sequence", "kind", "node", "text"])?;
                    Event::Label(node()?, text(value, "text")?)
                }
                _ => return Err(invalid("unknown widget event kind")),
            };
            batch.push_back((id, event));
        }
        Ok(Self(batch))
    }

    /// Appends normalized live connector messages. The rolling window lets a
    /// slow consumer skip old events without unbounded queues or retry loops.
    pub fn append_live(&mut self, incoming: &[WidgetEvent]) -> Result<bool, WidgetError> {
        let mut changed = false;
        for event in incoming
            .iter()
            .filter(|event| event.origin == EventOrigin::Live)
        {
            let line = |author: &str, message: &str| {
                let mut result = String::new();
                for ch in author
                    .chars()
                    .chain(": ".chars())
                    .chain(message.chars())
                    .filter(|ch| !ch.is_control())
                {
                    if result.len() + ch.len_utf8() > MAX_LINE_BYTES {
                        break;
                    }
                    result.push(ch);
                }
                result
            };
            let event = match &event.payload {
                WidgetPayload::Chat(chat) => Event::Chat(line(&chat.author, &chat.text)),
                WidgetPayload::Alert(alert) => Event::Alert(line(&alert.username, &alert.message)),
                WidgetPayload::Donation(donation) => {
                    Event::Alert(line(&donation.username, &donation.message))
                }
                _ => continue,
            };
            let sequence = self.0.back().map_or(1, |(id, _)| id + 1);
            if sequence >= 1 << 53 {
                return Err(invalid("widget event sequence exhausted"));
            }
            if self.0.len() == MAX_EVENTS {
                self.0.pop_front();
            }
            self.0.push_back((sequence, event));
            changed = true;
        }
        Ok(changed)
    }

    pub fn to_json(&self) -> Result<String, WidgetError> {
        use crate::json::{number, object, string};
        let events = self
            .0
            .iter()
            .map(|(sequence, event)| {
                let mut fields = vec![("sequence", number(*sequence as f64))];
                match event {
                    Event::Chat(line) | Event::Alert(line) => {
                        fields.push((
                            "kind",
                            string(if matches!(event, Event::Chat(_)) {
                                "chat"
                            } else {
                                "alert"
                            }),
                        ));
                        fields.push(("text", string(line)));
                    }
                    Event::Value(node, value) => {
                        fields.extend([
                            ("kind", string("value")),
                            ("node", number(*node as f64)),
                            ("value", number(*value as f64)),
                        ]);
                    }
                    Event::Label(node, line) => {
                        fields.extend([
                            ("kind", string("label")),
                            ("node", number(*node as f64)),
                            ("text", string(line)),
                        ]);
                    }
                }
                object(fields)
            })
            .collect();
        to_json(&object(vec![
            ("schema_version", number(1.0)),
            ("events", JsonValue::Array(events)),
        ]))
        .map_err(|error| WidgetError::Json(error.to_string()))
    }
}

#[derive(Default)]
pub struct State {
    profile: Option<Profile>,
    last_sequence: u64,
    chat: VecDeque<String>,
    alert: Option<(u64, String)>,
    values: BTreeMap<u64, u64>,
    labels: BTreeMap<u64, String>,
}

pub struct Panel<'a> {
    pub definition: &'a Definition,
    pub lines: Vec<&'a str>,
    pub progress_percent: Option<u8>,
    pub opacity: u8,
}

impl State {
    pub fn replace(&mut self, profile: Profile) {
        self.values.retain(|id, _| {
            profile
                .definitions
                .iter()
                .any(|node| node.node == *id && node.kind == Kind::Goal)
        });
        self.labels.retain(|id, _| {
            profile
                .definitions
                .iter()
                .any(|node| node.node == *id && node.kind == Kind::Label)
        });
        self.profile = Some(profile);
    }

    pub fn ingest(&mut self, batch: EventBatch, now_ms: u64) -> Result<bool, BloodError> {
        let Some(&(last, _)) = batch.0.back().filter(|(id, _)| *id > self.last_sequence) else {
            return Ok(false);
        };
        let mut bindings = Vec::new();
        if let Some(profile) = &self.profile {
            bindings.extend(
                profile
                    .definitions
                    .iter()
                    .filter_map(|node| match node.kind {
                        Kind::Goal => Some(WidgetEventTarget::Goal(node.node)),
                        Kind::Label => Some(WidgetEventTarget::Label(node.node)),
                        _ => None,
                    }),
            );
        }
        let keep = widget_events(
            self.last_sequence,
            bindings.into_iter(),
            batch.0.iter().map(|(id, event)| (*id, event.target())),
        )?;
        for ((_, event), keep) in batch.0.into_iter().zip(keep) {
            if !keep {
                continue;
            }
            match event {
                Event::Chat(line) => {
                    if self.chat.len() == 4 {
                        self.chat.pop_front();
                    }
                    self.chat.push_back(line);
                }
                Event::Alert(line) => self.alert = Some((now_ms, line)),
                Event::Value(node, value) => {
                    self.values.insert(node, value);
                }
                Event::Label(node, line) => {
                    self.labels.insert(node, line);
                }
            }
        }
        self.last_sequence = last;
        Ok(true)
    }

    pub fn panels(&self, now_ms: u64) -> Result<impl Iterator<Item = Panel<'_>>, BloodError> {
        let definitions = self.profile.iter().flat_map(|profile| &profile.definitions);
        let metrics: Vec<_> = definitions
            .clone()
            .filter_map(|definition| match definition.kind {
                Kind::Goal => Some(WidgetMetric::Goal {
                    value: self
                        .values
                        .get(&definition.node)
                        .copied()
                        .unwrap_or(0)
                        .min(u32::MAX.into()) as u32,
                    target: definition.target as u32,
                }),
                Kind::Alert => self.alert.as_ref().map(|(start, _)| WidgetMetric::Alert {
                    elapsed_ms: now_ms.saturating_sub(*start).min(u32::MAX.into()) as u32,
                    ttl_ms: definition.ttl_ms as u32,
                }),
                _ => None,
            })
            .collect();
        let mut metrics = widget_metrics(&metrics)?.into_iter();
        Ok(definitions.filter_map(move |definition| {
            let mut lines = Vec::with_capacity(5);
            if !definition.text.is_empty() {
                lines.push(definition.text.as_str());
            }
            let mut opacity = 255;
            let progress_percent = match definition.kind {
                Kind::Chat => {
                    lines.extend(self.chat.iter().map(String::as_str));
                    None
                }
                Kind::Alert => {
                    let (_, body) = self.alert.as_ref()?;
                    opacity = metrics.next()?;
                    if opacity == 0 {
                        return None;
                    }
                    lines.push(body);
                    None
                }
                Kind::Goal => Some(metrics.next()?),
                Kind::Label => {
                    lines.extend(self.labels.get(&definition.node).map(String::as_str));
                    None
                }
                Kind::Overlay => None,
            };
            Some(Panel {
                definition,
                lines,
                progress_percent,
                opacity,
            })
        }))
    }

    pub fn has_alert(&self, now_ms: u64) -> bool {
        self.alert
            .as_ref()
            .is_some_and(|(start, _)| now_ms.saturating_sub(*start) <= 30_000)
    }
}
