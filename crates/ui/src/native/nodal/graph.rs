//! Node cards, ports and Bezier cables.

use std::collections::BTreeMap;

use liucast_ui_core::StudioMonitor;

use super::super::chrome::{self, LibraryTab};
use super::super::theme::ThemeTokens;
use super::super::*;
use super::layout::{Area, PAGES, TOP};
use super::paint::{draw_wire, fit_label, outline, Paint};

pub(super) fn draw_graph_chrome(p: &mut Paint, snapshot: &UiSnapshot, graph: Area) {
    p.fill(Area(graph.0, graph.1, graph.2, 24), p.theme.panel);
    p.text(
        Area(graph.0 + 8, graph.1 + 4, 48, 16),
        p.theme.text,
        "Flow",
        font::PX_LABEL,
        false,
    );
    p.button(
        Area(graph.0 + 60, graph.1 + 2, 64, 20),
        if snapshot.snap_enabled {
            "Snap"
        } else {
            "Libre"
        },
        Some(UiHit::GraphSnap),
        false,
    );
    p.button(
        Area(graph.0 + 124, graph.1 + 2, 78, 20),
        "Agrupar",
        (snapshot.selected_nodes.len() >= 2).then_some(UiHit::GraphGroup),
        false,
    );
    p.button(
        Area(graph.right() - 72, graph.1 + 2, 64, 20),
        &format!("{}%", snapshot.workspace.graph_zoom_percent),
        Some(UiHit::Viewport {
            zoom: 100,
            x: 0,
            y: 0,
        }),
        false,
    );
    let mini = Area(graph.right() - 118, graph.bottom() - 78, 108, 68);
    p.fill(mini, p.theme.panel);
    p.text(
        Area(mini.0 + 6, mini.1 + 4, 96, 12),
        p.theme.muted,
        "Mapa",
        font::PX_META,
        false,
    );
    let count = snapshot.graph.nodes.len().max(1) as i32;
    for (i, node) in snapshot.graph.nodes.iter().enumerate() {
        let dx = mini.0 + 8 + (node.x.rem_euclid(80));
        let dy = mini.1 + 20 + (node.y.rem_euclid(40));
        p.fill(
            Area(dx.min(mini.right() - 10), dy.min(mini.bottom() - 8), 8, 6),
            if snapshot.selected_node == Some(node.id) {
                p.theme.preview
            } else {
                p.theme.muted
            },
        );
        let _ = (i, count);
    }
    p.hit(
        mini,
        UiHit::Viewport {
            zoom: snapshot.workspace.graph_zoom_percent,
            x: snapshot.workspace.graph_pan_x.saturating_add(40),
            y: snapshot.workspace.graph_pan_y,
        },
    );
}

pub(super) fn draw_search(p: &mut Paint, snapshot: &UiSnapshot, window: Area, at: (i32, i32)) {
    let w = 240;
    let h = 220;
    let x = at.0.clamp(8, (window.2 - w - 8).max(8));
    let y = at.1.clamp(TOP + 4, (window.3 - PAGES - h - 4).max(TOP + 4));
    let panel = Area(x, y, w, h);
    p.round(panel, p.theme.radius_panel, p.theme.card);
    outline(p, panel, p.theme.border);
    p.text(
        Area(x + 10, y + 8, w - 20, 16),
        p.theme.text,
        "Insertar nodo",
        font::PX_HEAD,
        false,
    );
    let query = if snapshot.palette_query.is_empty() {
        "Shift+Espacio"
    } else {
        snapshot.palette_query.as_str()
    };
    p.text(
        Area(x + 10, y + 28, w - 20, 14),
        p.theme.muted,
        query,
        font::PX_LABEL,
        true,
    );
    let owned;
    let kinds: &[NodeKind] = if snapshot.palette_results.is_empty() {
        owned = chrome::library_kinds(LibraryTab::Efectos, &[], false);
        &owned
    } else {
        &snapshot.palette_results
    };
    let mut row = y + 48;
    for &kind in kinds.iter().take(6) {
        p.button(
            Area(x + 8, row, w - 16, 22),
            kind.label_es(),
            Some(UiHit::GraphPaletteAdd(kind)),
            false,
        );
        row += 24;
    }
}

fn category_color(theme: &ThemeTokens, kind: NodeKind) -> u32 {
    match kind {
        NodeKind::Capture(liucast_graph::CaptureNodeKind::AlsaAudio) => theme.cat_audio,
        NodeKind::Capture(_) => theme.cat_input,
        NodeKind::Filter(FilterKind::Lut | FilterKind::ColorDitherNoise) => theme.cat_color,
        NodeKind::Filter(
            FilterKind::AudioMix | FilterKind::Gain | FilterKind::NoiseGate | FilterKind::Limiter,
        ) => theme.cat_audio,
        NodeKind::Filter(
            FilterKind::EncoderH264 | FilterKind::EncoderHevc | FilterKind::EncoderAac,
        )
        | NodeKind::Output(_) => theme.cat_output,
        NodeKind::Filter(_) => theme.cat_effect,
        NodeKind::Widget(_) => theme.cat_effect,
    }
}

fn port_color(theme: &ThemeTokens, kind: PortKind) -> u32 {
    match kind {
        PortKind::Video => theme.port_video,
        PortKind::Audio => theme.port_audio,
        PortKind::Widget => theme.port_widget,
        PortKind::Control => theme.port_control,
    }
}

pub(super) fn draw_canvas(p: &mut Paint, snapshot: &UiSnapshot, body: Area) {
    let old_clip = std::mem::replace(&mut p.clip, body);
    p.fill(body, p.theme.background);
    let map = &p.out.hitmap;
    let scale = f64::from(map.graph_zoom_percent.clamp(25, 200)) / 100.0;
    let (pan_x, pan_y) = (map.graph_pan_x, map.graph_pan_y);
    let point = |x, y| {
        (
            body.0 + (f64::from(x - pan_x) * scale).round() as i32,
            body.1 + (f64::from(y - pan_y) * scale).round() as i32,
        )
    };
    let area = |x, y, w, h| {
        let (sx, sy) = point(x, y);
        let (ex, ey) = point(x + w, y + h);
        Area(sx, sy, (ex - sx).max(1), (ey - sy).max(1))
    };
    let period = (28.0 * scale).round().max(8.0) as usize;
    let (ox, oy) = point(0, 0);
    for y in (body.1 + (oy - body.1).rem_euclid(period as i32)..body.bottom()).step_by(period) {
        for x in (body.0 + (ox - body.0).rem_euclid(period as i32)..body.right()).step_by(period) {
            p.fill(Area(x, y, 1, 1), p.theme.border);
        }
    }

    let groups: BTreeMap<_, _> = snapshot
        .graph
        .subgraphs
        .iter()
        .map(|group| (group.id, group))
        .collect();
    let mut bounds = BTreeMap::new();
    for node in &snapshot.graph.nodes {
        if let Some(id) = node.subgraph {
            let b = bounds.entry(id).or_insert((
                node.x,
                node.y,
                node.x + NODE_WIDTH,
                node.y + NODE_HEIGHT,
            ));
            *b = (
                b.0.min(node.x),
                b.1.min(node.y),
                b.2.max(node.x + NODE_WIDTH),
                b.3.max(node.y + NODE_HEIGHT),
            );
        }
    }
    for (id, (x, y, ex, ey)) in bounds {
        let Some(group) = groups.get(&id) else {
            continue;
        };
        if !group.collapsed {
            let a = area(x - 5, y - 17, ex - x + 10, ey - y + 22);
            p.round(a, p.theme.radius_panel, p.theme.panel);
        }
        p.button(
            area(x, if group.collapsed { y } else { y - 16 }, NODE_WIDTH, 15),
            &group.title,
            Some(UiHit::GraphSubgraph(id)),
            false,
        );
    }

    let nodes: BTreeMap<_, _> = snapshot
        .graph
        .nodes
        .iter()
        .filter(|node| {
            !node
                .subgraph
                .and_then(|id| groups.get(&id))
                .is_some_and(|group| group.collapsed)
        })
        .map(|node| (node.id, node))
        .collect();
    let port = |node: &GraphNode, index: usize, output: bool| {
        let count = if output {
            node.outputs().len()
        } else {
            node.inputs().len()
        }
        .max(1);
        let y = if count == 1 {
            node.y + NODE_HEIGHT - 10
        } else if count == 2 {
            node.y + 16 + index as i32 * 12
        } else {
            node.y + (index as i32 + 1) * NODE_HEIGHT / (count as i32 + 1)
        };
        point(node.x + if output { NODE_WIDTH - 6 } else { 6 }, y)
    };
    for edge in &snapshot.graph.edges {
        let (Some(from), Some(to)) = (nodes.get(&edge.from_node), nodes.get(&edge.to_node)) else {
            continue;
        };
        let Some(spec) = from.outputs().get(edge.from_port as usize) else {
            continue;
        };
        if to.inputs().get(edge.to_port as usize).is_none() {
            continue;
        }
        let ((x, y), (ex, ey)) = (
            port(from, edge.from_port as usize, true),
            port(to, edge.to_port as usize, false),
        );
        let selected = snapshot.selected_nodes.contains(&edge.from_node)
            || snapshot.selected_nodes.contains(&edge.to_node)
            || snapshot.workspace.monitor == StudioMonitor::Cable(*edge);
        let hover = p.hover.is_some_and(|(hx, hy)| {
            let mx = (x + ex) / 2;
            let my = (y + ey) / 2;
            (hx - mx).abs() < 10 && (hy - my).abs() < 10
        });
        let color = if selected || hover {
            p.theme.text
        } else {
            port_color(&p.theme, spec.kind)
        };
        draw_wire(p, x, y, ex, ey, color, selected || hover);
    }
    let thumbnails: BTreeMap<_, _> = snapshot
        .node_thumbnails
        .iter()
        .map(|(id, image)| (*id, image))
        .collect();
    for (&id, node) in &nodes {
        let a = area(node.x, node.y, NODE_WIDTH, NODE_HEIGHT);
        if a.intersect(body).is_none() {
            continue;
        }
        let selected = snapshot.selected_nodes.contains(&id) || snapshot.selected_node == Some(id);
        let hovered = p.hover.is_some_and(|(x, y)| a.contains(x, y));
        p.round(
            a,
            p.theme.radius_node,
            if selected || hovered {
                p.theme.hover
            } else {
                p.theme.card
            },
        );
        outline(
            p,
            a,
            if selected {
                p.theme.preview
            } else {
                p.theme.border
            },
        );
        p.fill(
            Area(a.0 + 3, a.1 + 4, 2, a.3 - 8),
            category_color(&p.theme, node.kind),
        );
        let title_w = (a.2 - 16).max(24);
        p.text(
            Area(a.0 + 8, a.1 + 2, title_w, 13),
            p.theme.text,
            &fit_label(&node.title, title_w, font::PX_META),
            font::PX_META,
            false,
        );
        if let Some(image) = thumbnails.get(&id) {
            p.blit(
                Area(a.0 + 36, a.1 + 16, 22, 8),
                image.width,
                image.height,
                &image.pixels,
            );
        }
        p.hit(a, UiHit::GraphNode(id));
        for (output, ports) in [(false, node.inputs()), (true, node.outputs())] {
            let show_labels = selected || hovered || ports.len() <= 1;
            for (index, spec) in ports.iter().enumerate() {
                let (x, y) = port(node, index, output);
                let port = index as u8;
                let active = snapshot.link_source == Some((id, port, output));
                p.round(
                    Area(x - 3, y - 3, 7, 7),
                    3,
                    if active {
                        p.theme.text
                    } else {
                        port_color(&p.theme, spec.kind)
                    },
                );
                if show_labels {
                    let label = spec.name;
                    let label_w = font::text_width(label, font::PX_META, false).min(40);
                    let inner_left = a.0 + 10;
                    let inner_right = a.right() - 10;
                    let label_x = if output {
                        (x - 6 - label_w).max(inner_left)
                    } else {
                        (x + 6).min(inner_right - label_w)
                    };
                    p.text(
                        Area(label_x, y - 6, label_w + 2, 12),
                        p.theme.muted,
                        label,
                        font::PX_META,
                        false,
                    );
                }
                p.hit(
                    Area(x - 5, y - 5, 11, 11),
                    if output {
                        UiHit::GraphPortOut { node: id, port }
                    } else {
                        UiHit::GraphPortIn { node: id, port }
                    },
                );
            }
        }
    }
    if let Some((x0, y0, x1, y1)) = snapshot.marquee {
        let (x, y) = point(x0.min(x1), y0.min(y1));
        let (ex, ey) = point(x0.max(x1), y0.max(y1));
        for a in [
            Area(x, y, ex - x, 1),
            Area(x, ey, ex - x, 1),
            Area(x, y, 1, ey - y),
            Area(ex, y, 1, ey - y),
        ] {
            p.fill(a, p.theme.preview);
        }
    }
    p.clip = old_clip;
}
