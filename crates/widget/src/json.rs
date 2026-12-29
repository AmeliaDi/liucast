use liucast_encoding::{parse_json, to_json, JsonValue};

use crate::{
    Anchor, EventFilter, EventSource, EventTopic, LogicalSize, NormalizedRect, SnapPolicy, Widget,
    WidgetConfig, WidgetError, WidgetKind, WidgetLayout, WidgetPlacement, LAYOUT_SCHEMA_VERSION,
};

pub(crate) fn object(entries: Vec<(&str, JsonValue)>) -> JsonValue {
    JsonValue::Object(
        entries
            .into_iter()
            .map(|(key, value)| (key.to_string(), value))
            .collect(),
    )
}

pub(crate) fn number(value: f64) -> JsonValue {
    JsonValue::Number(value)
}

pub(crate) fn string(value: impl Into<String>) -> JsonValue {
    JsonValue::String(value.into())
}

pub(crate) fn get<'a>(value: &'a JsonValue, key: &str) -> Result<&'a JsonValue, WidgetError> {
    value
        .get(key)
        .ok_or_else(|| WidgetError::Json(format!("missing field `{key}`")))
}

pub(crate) fn as_string(value: &JsonValue) -> Result<String, WidgetError> {
    match value {
        JsonValue::String(text) => Ok(text.clone()),
        _ => Err(WidgetError::Json("expected string".into())),
    }
}

pub(crate) fn as_f64(value: &JsonValue) -> Result<f64, WidgetError> {
    match value {
        JsonValue::Number(number) => Ok(*number),
        _ => Err(WidgetError::Json("expected number".into())),
    }
}

pub(crate) fn as_u64(value: &JsonValue) -> Result<u64, WidgetError> {
    match value {
        JsonValue::Number(number) if *number >= 0.0 => Ok(*number as u64),
        _ => Err(WidgetError::Json("expected non-negative number".into())),
    }
}

pub(crate) fn as_bool(value: &JsonValue) -> Result<bool, WidgetError> {
    match value {
        JsonValue::Bool(value) => Ok(*value),
        _ => Err(WidgetError::Json("expected boolean".into())),
    }
}

pub(crate) fn as_array(value: &JsonValue) -> Result<&[JsonValue], WidgetError> {
    match value {
        JsonValue::Array(values) => Ok(values),
        _ => Err(WidgetError::Json("expected array".into())),
    }
}

pub(crate) fn optional_string(value: &JsonValue, key: &str) -> Result<Option<String>, WidgetError> {
    match value.get(key) {
        Some(JsonValue::String(text)) => Ok(Some(text.clone())),
        Some(JsonValue::Null) | None => Ok(None),
        _ => Err(WidgetError::Json(format!(
            "invalid optional string `{key}`"
        ))),
    }
}

impl WidgetLayout {
    pub fn to_json_string(&self) -> Result<String, WidgetError> {
        to_json(&self.to_json()).map_err(|error| WidgetError::Json(error.to_string()))
    }

    pub fn from_json_str(text: &str) -> Result<Self, WidgetError> {
        let value = parse_json(text).map_err(|error| WidgetError::Json(error.to_string()))?;
        Self::from_json(&value)
    }

    pub fn to_json(&self) -> JsonValue {
        object(vec![
            ("schema_version", number(f64::from(self.schema_version))),
            (
                "widgets",
                JsonValue::Array(self.widgets.iter().map(widget_json).collect()),
            ),
        ])
    }

    pub fn from_json(value: &JsonValue) -> Result<Self, WidgetError> {
        let schema_version = as_u64(get(value, "schema_version")?)? as u32;
        if schema_version != LAYOUT_SCHEMA_VERSION {
            return Err(WidgetError::InvalidLayout(format!(
                "unsupported layout schema {schema_version}"
            )));
        }
        let widgets = as_array(get(value, "widgets")?)?
            .iter()
            .map(widget_from_json)
            .collect::<Result<Vec<_>, _>>()?;
        Ok(Self {
            schema_version,
            widgets,
        })
    }
}

fn widget_json(widget: &Widget) -> JsonValue {
    object(vec![
        ("id", number(widget.id as f64)),
        ("kind", string(widget.kind.as_str())),
        ("enabled", JsonValue::Bool(widget.enabled)),
        ("event_source", event_source_json(&widget.event_source)),
        ("config", widget_config_json(&widget.config)),
        (
            "placements",
            JsonValue::Array(widget.placements.iter().map(placement_json).collect()),
        ),
    ])
}

fn widget_from_json(value: &JsonValue) -> Result<Widget, WidgetError> {
    let kind = WidgetKind::parse(&as_string(get(value, "kind")?)?)
        .ok_or_else(|| WidgetError::InvalidLayout("unknown widget kind".into()))?;
    Ok(Widget {
        id: as_u64(get(value, "id")?)?,
        kind,
        event_source: event_source_from_json(get(value, "event_source")?)?,
        config: widget_config_from_json(get(value, "config")?)?,
        placements: as_array(get(value, "placements")?)?
            .iter()
            .map(placement_from_json)
            .collect::<Result<Vec<_>, _>>()?,
        enabled: as_bool(get(value, "enabled")?)?,
    })
}

fn event_source_json(source: &EventSource) -> JsonValue {
    object(vec![
        ("connector_id", number(source.connector_id as f64)),
        ("topic", string(source.topic.as_key())),
        (
            "credential_ref",
            source
                .credential_ref
                .as_ref()
                .map(|value| JsonValue::String(value.clone()))
                .unwrap_or(JsonValue::Null),
        ),
        ("filter", filter_json(&source.filter)),
    ])
}

fn event_source_from_json(value: &JsonValue) -> Result<EventSource, WidgetError> {
    Ok(EventSource {
        connector_id: as_u64(get(value, "connector_id")?)?,
        topic: EventTopic::from_key(&as_string(get(value, "topic")?)?),
        credential_ref: optional_string(value, "credential_ref")?,
        filter: filter_from_json(get(value, "filter")?)?,
    })
}

fn filter_json(filter: &EventFilter) -> JsonValue {
    object(vec![
        (
            "author_contains",
            filter
                .author_contains
                .as_ref()
                .map(|value| JsonValue::String(value.clone()))
                .unwrap_or(JsonValue::Null),
        ),
        (
            "min_amount_cents",
            filter
                .min_amount_cents
                .map(|value| number(value as f64))
                .unwrap_or(JsonValue::Null),
        ),
        ("include_mock", JsonValue::Bool(filter.include_mock)),
    ])
}

fn filter_from_json(value: &JsonValue) -> Result<EventFilter, WidgetError> {
    Ok(EventFilter {
        author_contains: optional_string(value, "author_contains")?,
        min_amount_cents: match value.get("min_amount_cents") {
            Some(JsonValue::Number(number)) if *number >= 0.0 => Some(*number as u64),
            Some(JsonValue::Null) | None => None,
            _ => return Err(WidgetError::Json("invalid min_amount_cents".into())),
        },
        include_mock: as_bool(get(value, "include_mock")?)?,
    })
}

fn widget_config_json(config: &WidgetConfig) -> JsonValue {
    object(vec![
        ("title", string(config.title.clone())),
        (
            "settings",
            JsonValue::Object(
                config
                    .settings
                    .iter()
                    .map(|(key, value)| (key.clone(), JsonValue::String(value.clone())))
                    .collect(),
            ),
        ),
    ])
}

fn widget_config_from_json(value: &JsonValue) -> Result<WidgetConfig, WidgetError> {
    let settings = match get(value, "settings")? {
        JsonValue::Object(entries) => entries
            .iter()
            .map(|(key, value)| match value {
                JsonValue::String(text) => Ok((key.clone(), text.clone())),
                _ => Err(WidgetError::Json("widget setting must be a string".into())),
            })
            .collect::<Result<_, _>>()?,
        _ => {
            return Err(WidgetError::Json(
                "widget settings must be an object".into(),
            ))
        }
    };
    Ok(WidgetConfig {
        title: as_string(get(value, "title")?)?,
        settings,
    })
}

fn placement_json(placement: &WidgetPlacement) -> JsonValue {
    object(vec![
        ("canvas_id", number(placement.canvas_id as f64)),
        (
            "rect",
            object(vec![
                ("x", number(placement.rect.x)),
                ("y", number(placement.rect.y)),
                ("width", number(placement.rect.width)),
                ("height", number(placement.rect.height)),
            ]),
        ),
        ("anchor", string(placement.anchor.as_str())),
        (
            "min_size",
            object(vec![
                ("width", number(placement.min_size.width)),
                ("height", number(placement.min_size.height)),
            ]),
        ),
        ("snap", snap_json(&placement.snap)),
        ("z_index", number(placement.z_index as f64)),
        ("visible", JsonValue::Bool(placement.visible)),
        ("locked", JsonValue::Bool(placement.locked)),
    ])
}

fn placement_from_json(value: &JsonValue) -> Result<WidgetPlacement, WidgetError> {
    let rect = get(value, "rect")?;
    let min_size = get(value, "min_size")?;
    Ok(WidgetPlacement {
        canvas_id: as_u64(get(value, "canvas_id")?)?,
        rect: NormalizedRect::new(
            as_f64(get(rect, "x")?)?,
            as_f64(get(rect, "y")?)?,
            as_f64(get(rect, "width")?)?,
            as_f64(get(rect, "height")?)?,
        )?,
        anchor: Anchor::parse(&as_string(get(value, "anchor")?)?)
            .ok_or_else(|| WidgetError::InvalidLayout("invalid anchor".into()))?,
        min_size: LogicalSize::new(
            as_f64(get(min_size, "width")?)?,
            as_f64(get(min_size, "height")?)?,
        )?,
        snap: snap_from_json(get(value, "snap")?)?,
        z_index: as_f64(get(value, "z_index")?)? as i32,
        visible: as_bool(get(value, "visible")?)?,
        locked: match value.get("locked") {
            Some(value) => as_bool(value)?,
            None => false,
        },
    })
}

fn snap_json(snap: &SnapPolicy) -> JsonValue {
    object(vec![
        ("enabled", JsonValue::Bool(snap.enabled)),
        ("snap_to_edges", JsonValue::Bool(snap.snap_to_edges)),
        ("snap_to_center", JsonValue::Bool(snap.snap_to_center)),
        ("snap_to_widgets", JsonValue::Bool(snap.snap_to_widgets)),
        (
            "snap_to_safe_areas",
            JsonValue::Bool(snap.snap_to_safe_areas),
        ),
        ("grid_px", number(f64::from(snap.grid_px))),
        ("threshold_px", number(f64::from(snap.threshold_px))),
    ])
}

fn snap_from_json(value: &JsonValue) -> Result<SnapPolicy, WidgetError> {
    Ok(SnapPolicy {
        enabled: as_bool(get(value, "enabled")?)?,
        snap_to_edges: as_bool(get(value, "snap_to_edges")?)?,
        snap_to_center: as_bool(get(value, "snap_to_center")?)?,
        snap_to_widgets: as_bool(get(value, "snap_to_widgets")?)?,
        snap_to_safe_areas: as_bool(get(value, "snap_to_safe_areas")?)?,
        grid_px: as_u64(get(value, "grid_px")?)? as u32,
        threshold_px: as_f64(get(value, "threshold_px")?)? as f32,
    })
}
