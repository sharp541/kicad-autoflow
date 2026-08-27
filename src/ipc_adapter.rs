//! `KiCad` 10 IPC to domain-snapshot translation.

use std::collections::{BTreeMap, BTreeSet};

use kicad_autoflow::preflight::{
    ArcTrackSnapshot, BoardGraphicSnapshot, BoardSnapshot, BoundsNm, CopperLayer,
    FootprintSnapshot, GraphicGeometry, NetRules, NetSnapshot, PadKind, PadLayerShape, PadSnapshot,
    PointNm, Polygon, PolygonNode, PolygonPath, TrackSnapshot, ViaSnapshot, ZoneKind, ZoneSnapshot,
};
use kicad_ipc_rs::{
    BoardEnabledLayers, BoardStackup, BoardStackupLayerType, ItemBoundingBox, KiCadClient,
    KiCadError, NetClassForNetEntry, PadstackPresenceState, PcbArc, PcbBoardGraphicShape,
    PcbFootprint, PcbGraphicShapeGeometry, PcbItem, PcbObjectTypeCode, PcbPad, PcbPadType,
    PcbTrack, PcbVia, PcbZone, PcbZoneType, PolygonWithHolesNm, Vector2Nm,
};

/// Uses `KiCad`'s hit tester to verify planner endpoint coordinates against source pads.
pub async fn verify_planner_pad_points(
    client: &KiCadClient,
    snapshot: &BoardSnapshot,
) -> Result<Vec<String>, KiCadError> {
    let mut misses = Vec::new();
    for pad in &snapshot.pads {
        let Some(id) = &pad.id else { continue };
        for shape in &pad.shapes {
            let Some(point) = kicad_autoflow::planner::pad_connection_point(pad, shape.layer_id)
            else {
                continue;
            };
            let result = client
                .hit_test_item(
                    id.clone(),
                    Vector2Nm {
                        x_nm: point.x,
                        y_nm: point.y,
                    },
                    1,
                )
                .await?;
            if result != kicad_ipc_rs::ItemHitTestResult::Hit {
                misses.push(format!(
                    "pad {} net={} layer={} point=({}, {}) result={result:?}",
                    pad.number,
                    pad.net_name.as_deref().unwrap_or(""),
                    shape.layer_id,
                    point.x,
                    point.y
                ));
            }
        }
    }
    Ok(misses)
}

/// Reads only routing-relevant item types, avoiding unrelated or unsupported PCB types.
pub async fn read_board_snapshot(client: &KiCadClient) -> Result<BoardSnapshot, KiCadError> {
    let version = client.get_version().await?;
    let nets = client.get_nets().await?;
    let enabled_layers = client.get_board_enabled_layers().await?;
    let stackup = client.get_board_stackup().await?;
    let effective_classes = if nets.is_empty() {
        Vec::new()
    } else {
        client.get_netclass_for_nets(nets.clone()).await?
    };

    let copper_layers = map_copper_layers(&enabled_layers, stackup);
    let items = client
        .get_items_by_type_codes(routing_item_type_codes())
        .await?;
    let bounds_by_id = read_bounds(client, &items).await?;
    let pad_shapes_by_id = read_pad_shapes(client, &items, &copper_layers).await?;
    let padstack_layers_by_id = read_padstack_layers(client, &items, &copper_layers).await?;

    let classes_by_net = effective_classes
        .into_iter()
        .map(|entry| (entry.net_name.clone(), entry))
        .collect::<BTreeMap<_, _>>();
    let mut snapshot = BoardSnapshot {
        kicad_version: version.full_version,
        copper_layers,
        nets: nets
            .into_iter()
            .map(|net| NetSnapshot {
                code: net.code,
                rules: classes_by_net.get(&net.name).map(map_net_rules),
                name: net.name,
            })
            .collect(),
        footprints: Vec::new(),
        pads: Vec::new(),
        tracks: Vec::new(),
        arc_tracks: Vec::new(),
        vias: Vec::new(),
        zones: Vec::new(),
        graphics: Vec::new(),
        unknown_item_count: 0,
    };

    add_items(
        &mut snapshot,
        items,
        &bounds_by_id,
        pad_shapes_by_id,
        &padstack_layers_by_id,
    );

    sort_snapshot(&mut snapshot);
    Ok(snapshot)
}

fn add_items(
    snapshot: &mut BoardSnapshot,
    items: Vec<PcbItem>,
    bounds_by_id: &BTreeMap<String, BoundsNm>,
    mut pad_shapes_by_id: BTreeMap<String, Vec<PadLayerShape>>,
    padstack_layers_by_id: &BTreeMap<String, Vec<i32>>,
) {
    for item in items {
        match item {
            PcbItem::Footprint(footprint) => snapshot
                .footprints
                .push(map_footprint(footprint, bounds_by_id)),
            PcbItem::Pad(pad) => {
                snapshot.pads.push(map_pad(
                    pad,
                    bounds_by_id,
                    &mut pad_shapes_by_id,
                    padstack_layers_by_id,
                ));
            }
            PcbItem::Track(track) => snapshot.tracks.push(map_track(track)),
            PcbItem::Arc(track) => snapshot.arc_tracks.push(map_arc(track)),
            PcbItem::Via(via) => {
                snapshot
                    .vias
                    .push(map_via(via, bounds_by_id, padstack_layers_by_id));
            }
            PcbItem::Zone(zone) => snapshot.zones.push(map_zone(zone, bounds_by_id)),
            PcbItem::BoardGraphicShape(graphic) => {
                snapshot.graphics.push(map_graphic(graphic, bounds_by_id));
            }
            PcbItem::Unknown(_)
            | PcbItem::BoardText(_)
            | PcbItem::BoardTextBox(_)
            | PcbItem::Field(_)
            | PcbItem::Dimension(_)
            | PcbItem::ReferenceImage(_)
            | PcbItem::Barcode(_)
            | PcbItem::Group(_) => snapshot.unknown_item_count += 1,
        }
    }
}

async fn read_bounds(
    client: &KiCadClient,
    items: &[PcbItem],
) -> Result<BTreeMap<String, BoundsNm>, KiCadError> {
    let bounding_box_ids = items.iter().filter_map(item_id).collect::<Vec<_>>();
    if bounding_box_ids.is_empty() {
        return Ok(BTreeMap::new());
    }

    Ok(client
        .get_item_bounding_boxes(bounding_box_ids, false)
        .await?
        .into_iter()
        .map(|bounds| (bounds.item_id.clone(), map_bounds(&bounds)))
        .collect())
}

async fn read_pad_shapes(
    client: &KiCadClient,
    items: &[PcbItem],
    copper_layers: &[CopperLayer],
) -> Result<BTreeMap<String, Vec<PadLayerShape>>, KiCadError> {
    let pad_ids = items
        .iter()
        .filter_map(|item| match item {
            PcbItem::Pad(pad) => pad.id.clone(),
            _ => None,
        })
        .collect::<Vec<_>>();
    let mut pad_shapes_by_id = BTreeMap::<String, Vec<PadLayerShape>>::new();
    for layer in copper_layers {
        let layer_shapes = client
            .get_pad_shape_as_polygon(pad_ids.clone(), layer.id)
            .await?;
        for shape in layer_shapes {
            if polygon_has_geometry(&shape.polygon) {
                pad_shapes_by_id
                    .entry(shape.pad_id)
                    .or_default()
                    .push(PadLayerShape {
                        layer_id: layer.id,
                        polygon: map_polygon(shape.polygon),
                    });
            }
        }
    }
    Ok(pad_shapes_by_id)
}

async fn read_padstack_layers(
    client: &KiCadClient,
    items: &[PcbItem],
    copper_layers: &[CopperLayer],
) -> Result<BTreeMap<String, Vec<i32>>, KiCadError> {
    let item_ids = items
        .iter()
        .filter_map(|item| match item {
            PcbItem::Pad(pad) => pad.id.clone(),
            PcbItem::Via(via) => via.id.clone(),
            _ => None,
        })
        .collect::<Vec<_>>();
    let layer_ids = copper_layers.iter().map(|layer| layer.id).collect();
    let presence = client
        .check_padstack_presence_on_layers(item_ids, layer_ids)
        .await?;
    let mut layers_by_id = BTreeMap::<String, Vec<i32>>::new();
    for entry in presence {
        if entry.presence == PadstackPresenceState::Present {
            layers_by_id
                .entry(entry.item_id)
                .or_default()
                .push(entry.layer_id);
        }
    }
    for layers in layers_by_id.values_mut() {
        layers.sort_unstable();
        layers.dedup();
    }
    Ok(layers_by_id)
}

fn map_copper_layers(
    enabled_layers: &BoardEnabledLayers,
    stackup: BoardStackup,
) -> Vec<CopperLayer> {
    let mut layers = stackup
        .layers
        .into_iter()
        .filter(|layer| layer.enabled && layer.layer_type == BoardStackupLayerType::Copper)
        .filter(|layer| {
            enabled_layers
                .layers
                .iter()
                .any(|enabled| enabled.id == layer.layer.id)
        })
        .map(|layer| CopperLayer {
            id: layer.layer.id,
            name: if layer.user_name.is_empty() {
                layer.layer.name
            } else {
                layer.user_name
            },
        })
        .collect::<Vec<_>>();

    if layers.is_empty() {
        layers = enabled_layers
            .layers
            .iter()
            .filter(|layer| is_copper_layer_id(layer.id))
            .map(|layer| CopperLayer {
                id: layer.id,
                name: layer.name.clone(),
            })
            .collect();
    }

    layers.sort_by_key(|layer| layer.id);
    layers
}

const fn is_copper_layer_id(layer_id: i32) -> bool {
    layer_id >= 3 && layer_id <= 34
}

fn routing_item_type_codes() -> Vec<i32> {
    [
        PcbObjectTypeCode::new_footprint(),
        PcbObjectTypeCode::new_pad(),
        PcbObjectTypeCode::new_shape(),
        PcbObjectTypeCode::new_trace(),
        PcbObjectTypeCode::new_arc(),
        PcbObjectTypeCode::new_via(),
        PcbObjectTypeCode::new_zone(),
    ]
    .into_iter()
    .map(|item_type| item_type.code)
    .collect()
}

fn item_id(item: &PcbItem) -> Option<String> {
    match item {
        PcbItem::Track(item) => item.id.clone(),
        PcbItem::Arc(item) => item.id.clone(),
        PcbItem::Via(item) => item.id.clone(),
        PcbItem::Footprint(item) => item.id.clone(),
        PcbItem::Pad(item) => item.id.clone(),
        PcbItem::BoardGraphicShape(item) => item.id.clone(),
        PcbItem::Zone(item) => item.id.clone(),
        PcbItem::BoardText(_)
        | PcbItem::BoardTextBox(_)
        | PcbItem::Field(_)
        | PcbItem::Dimension(_)
        | PcbItem::ReferenceImage(_)
        | PcbItem::Barcode(_)
        | PcbItem::Group(_)
        | PcbItem::Unknown(_) => None,
    }
}

fn map_net_rules(entry: &NetClassForNetEntry) -> NetRules {
    let board = entry.net_class.board.as_ref();
    NetRules {
        class_name: entry.net_class.name.clone(),
        constituent_classes: entry.net_class.constituents.clone(),
        clearance_nm: board.and_then(|settings| settings.clearance_nm),
        track_width_nm: board.and_then(|settings| settings.track_width_nm),
        diff_pair_track_width_nm: board.and_then(|settings| settings.diff_pair_track_width_nm),
        diff_pair_gap_nm: board.and_then(|settings| settings.diff_pair_gap_nm),
        diff_pair_via_gap_nm: board.and_then(|settings| settings.diff_pair_via_gap_nm),
        has_unexpanded_via_defaults: board
            .is_some_and(|settings| settings.has_via_stack || settings.has_microvia_stack),
    }
}

fn map_footprint(
    footprint: PcbFootprint,
    bounds_by_id: &BTreeMap<String, BoundsNm>,
) -> FootprintSnapshot {
    FootprintSnapshot {
        bounds: bounds_for(footprint.id.as_deref(), bounds_by_id),
        id: footprint.id,
        reference: footprint.reference,
        locked: footprint.locked.is_locked(),
        definition_item_count: footprint.definition_item_count,
        pad_count: footprint.pad_count,
    }
}

fn map_pad(
    pad: PcbPad,
    bounds_by_id: &BTreeMap<String, BoundsNm>,
    pad_shapes_by_id: &mut BTreeMap<String, Vec<PadLayerShape>>,
    padstack_layers_by_id: &BTreeMap<String, Vec<i32>>,
) -> PadSnapshot {
    let mut shapes = pad
        .id
        .as_ref()
        .and_then(|id| pad_shapes_by_id.remove(id))
        .unwrap_or_default();
    if let Some(present_layers) = pad.id.as_ref().and_then(|id| padstack_layers_by_id.get(id)) {
        retain_present_pad_layers(&mut shapes, present_layers);
    } else {
        shapes.clear();
    }
    PadSnapshot {
        bounds: bounds_for(pad.id.as_deref(), bounds_by_id),
        id: pad.id,
        number: pad.number,
        net_name: pad.net.map(|net| net.name),
        kind: match pad.pad_type {
            PcbPadType::Pth => PadKind::ThroughHole,
            PcbPadType::Smd => PadKind::SurfaceMount,
            PcbPadType::EdgeConnector => PadKind::EdgeConnector,
            PcbPadType::Npth => PadKind::NonPlatedThroughHole,
            PcbPadType::Unknown(value) => PadKind::Unknown(value),
        },
        locked: pad.locked.is_locked(),
        shapes,
    }
}

fn retain_present_pad_layers(shapes: &mut Vec<PadLayerShape>, present_layers: &[i32]) {
    shapes.retain(|shape| present_layers.contains(&shape.layer_id));
}

fn map_track(track: PcbTrack) -> TrackSnapshot {
    TrackSnapshot {
        id: track.id,
        start: track.start_nm.map(map_point),
        end: track.end_nm.map(map_point),
        width_nm: track.width_nm,
        layer_id: track.layer.id,
        net_name: track.net.map(|net| net.name),
        locked: track.locked.is_locked(),
    }
}

fn map_arc(track: PcbArc) -> ArcTrackSnapshot {
    ArcTrackSnapshot {
        id: track.id,
        start: track.start_nm.map(map_point),
        mid: track.mid_nm.map(map_point),
        end: track.end_nm.map(map_point),
        width_nm: track.width_nm,
        layer_id: track.layer.id,
        net_name: track.net.map(|net| net.name),
        locked: track.locked.is_locked(),
    }
}

fn map_via(
    via: PcbVia,
    bounds_by_id: &BTreeMap<String, BoundsNm>,
    padstack_layers_by_id: &BTreeMap<String, Vec<i32>>,
) -> ViaSnapshot {
    let mut layer_ids = via
        .id
        .as_ref()
        .and_then(|id| padstack_layers_by_id.get(id).cloned())
        .or_else(|| {
            via.layers.as_ref().map(|layers| {
                layers
                    .padstack_layers
                    .iter()
                    .map(|layer| layer.id)
                    .collect::<Vec<_>>()
            })
        })
        .unwrap_or_default();
    layer_ids.sort_unstable();
    layer_ids.dedup();
    ViaSnapshot {
        bounds: bounds_for(via.id.as_deref(), bounds_by_id),
        id: via.id,
        position: via.position_nm.map(map_point),
        net_name: via.net.map(|net| net.name),
        layer_ids,
        locked: via.locked.is_locked(),
        copper_shape_complete: false,
    }
}

fn map_zone(zone: PcbZone, bounds_by_id: &BTreeMap<String, BoundsNm>) -> ZoneSnapshot {
    ZoneSnapshot {
        bounds: bounds_for(zone.id.as_deref(), bounds_by_id),
        id: zone.id,
        name: zone.name,
        kind: match zone.zone_type {
            PcbZoneType::Copper => ZoneKind::Copper,
            PcbZoneType::Graphical => ZoneKind::Graphical,
            PcbZoneType::RuleArea => ZoneKind::RuleArea,
            PcbZoneType::Teardrop => ZoneKind::Teardrop,
            PcbZoneType::Unknown(value) => ZoneKind::Unknown(value),
        },
        layer_ids: zone.layers.into_iter().map(|layer| layer.id).collect(),
        priority: zone.priority,
        locked: zone.locked.is_locked(),
        geometry_complete: false,
    }
}

fn map_graphic(
    graphic: PcbBoardGraphicShape,
    bounds_by_id: &BTreeMap<String, BoundsNm>,
) -> BoardGraphicSnapshot {
    BoardGraphicSnapshot {
        bounds: bounds_for(graphic.id.as_deref(), bounds_by_id),
        id: graphic.id,
        layer_id: graphic.layer.id,
        net_name: graphic.net.map(|net| net.name),
        locked: graphic.locked.is_locked(),
        geometry: match graphic.geometry {
            Some(PcbGraphicShapeGeometry::Segment { start_nm, end_nm }) => {
                GraphicGeometry::Segment {
                    start: start_nm.map(map_point),
                    end: end_nm.map(map_point),
                }
            }
            Some(PcbGraphicShapeGeometry::Rectangle {
                top_left_nm,
                bottom_right_nm,
                corner_radius_nm,
            }) => GraphicGeometry::Rectangle {
                top_left: top_left_nm.map(map_point),
                bottom_right: bottom_right_nm.map(map_point),
                corner_radius_nm,
            },
            Some(PcbGraphicShapeGeometry::Arc {
                start_nm,
                mid_nm,
                end_nm,
            }) => GraphicGeometry::Arc {
                start: start_nm.map(map_point),
                mid: mid_nm.map(map_point),
                end: end_nm.map(map_point),
            },
            Some(PcbGraphicShapeGeometry::Circle {
                center_nm,
                radius_point_nm,
            }) => GraphicGeometry::Circle {
                center: center_nm.map(map_point),
                radius_point: radius_point_nm.map(map_point),
            },
            Some(PcbGraphicShapeGeometry::Bezier {
                start_nm,
                control1_nm,
                control2_nm,
                end_nm,
            }) => GraphicGeometry::Bezier {
                start: start_nm.map(map_point),
                control1: control1_nm.map(map_point),
                control2: control2_nm.map(map_point),
                end: end_nm.map(map_point),
            },
            Some(PcbGraphicShapeGeometry::Polygon { polygon_count }) => {
                GraphicGeometry::PolygonUnavailable { polygon_count }
            }
            None => GraphicGeometry::Unavailable,
        },
    }
}

fn map_point(point: Vector2Nm) -> PointNm {
    PointNm {
        x: point.x_nm,
        y: point.y_nm,
    }
}

fn map_polygon(polygon: PolygonWithHolesNm) -> Polygon {
    Polygon {
        outline: polygon.outline.map(map_polygon_path),
        holes: polygon.holes.into_iter().map(map_polygon_path).collect(),
    }
}

fn map_polygon_path(path: kicad_ipc_rs::PolyLineNm) -> PolygonPath {
    PolygonPath {
        nodes: path
            .nodes
            .into_iter()
            .map(|node| match node {
                kicad_ipc_rs::PolyLineNodeGeometryNm::Point(point) => {
                    PolygonNode::Point(map_point(point))
                }
                kicad_ipc_rs::PolyLineNodeGeometryNm::Arc(arc) => PolygonNode::Arc {
                    start: map_point(arc.start),
                    mid: map_point(arc.mid),
                    end: map_point(arc.end),
                },
            })
            .collect(),
        closed: path.closed,
    }
}

fn polygon_has_geometry(polygon: &PolygonWithHolesNm) -> bool {
    polygon
        .outline
        .as_ref()
        .is_some_and(|outline| !outline.nodes.is_empty())
}

fn map_bounds(bounds: &ItemBoundingBox) -> BoundsNm {
    BoundsNm {
        x: bounds.x_nm,
        y: bounds.y_nm,
        width: bounds.width_nm,
        height: bounds.height_nm,
    }
}

fn bounds_for(id: Option<&str>, bounds_by_id: &BTreeMap<String, BoundsNm>) -> Option<BoundsNm> {
    id.and_then(|id| bounds_by_id.get(id).copied())
}

fn sort_snapshot(snapshot: &mut BoardSnapshot) {
    snapshot.copper_layers.sort_by_key(|layer| layer.id);
    snapshot
        .nets
        .sort_by(|left, right| left.name.cmp(&right.name));
    snapshot.footprints.sort_by(|left, right| {
        left.reference
            .cmp(&right.reference)
            .then(left.id.cmp(&right.id))
    });
    snapshot.pads.sort_by(|left, right| {
        left.net_name
            .cmp(&right.net_name)
            .then(left.id.cmp(&right.id))
    });
    snapshot
        .tracks
        .sort_by(|left, right| left.id.cmp(&right.id));
    snapshot
        .arc_tracks
        .sort_by(|left, right| left.id.cmp(&right.id));
    snapshot.vias.sort_by(|left, right| left.id.cmp(&right.id));
    snapshot.zones.sort_by(|left, right| left.id.cmp(&right.id));
    snapshot
        .graphics
        .sort_by(|left, right| left.id.cmp(&right.id));

    for pad in &mut snapshot.pads {
        pad.shapes.sort_by_key(|shape| shape.layer_id);
    }

    let known_layer_ids = snapshot
        .copper_layers
        .iter()
        .map(|layer| layer.id)
        .collect::<BTreeSet<_>>();
    for via in &mut snapshot.vias {
        via.layer_ids
            .retain(|layer| known_layer_ids.contains(layer));
    }
}

#[cfg(test)]
mod tests {
    use super::{
        is_copper_layer_id, map_copper_layers, retain_present_pad_layers, routing_item_type_codes,
    };
    use kicad_autoflow::preflight::{PadLayerShape, Polygon};
    use kicad_ipc_rs::{BoardEnabledLayers, BoardLayerInfo, BoardStackup};

    #[test]
    fn routing_query_uses_only_the_required_supported_types() {
        let codes = routing_item_type_codes();

        assert_eq!(codes.len(), 7);
        assert_eq!(
            codes
                .iter()
                .copied()
                .collect::<std::collections::BTreeSet<_>>()
                .len(),
            7
        );
    }

    #[test]
    fn copper_layer_id_boundaries_match_kicad_ten_protocol() {
        assert!(!is_copper_layer_id(2));
        assert!(is_copper_layer_id(3));
        assert!(is_copper_layer_id(34));
        assert!(!is_copper_layer_id(35));
    }

    #[test]
    fn enabled_layers_are_a_fallback_when_stackup_layers_are_absent() {
        let enabled = BoardEnabledLayers {
            copper_layer_count: 2,
            layers: vec![
                BoardLayerInfo {
                    id: 3,
                    name: "F.Cu".to_string(),
                },
                BoardLayerInfo {
                    id: 34,
                    name: "B.Cu".to_string(),
                },
                BoardLayerInfo {
                    id: 47,
                    name: "Edge.Cuts".to_string(),
                },
            ],
        };
        let stackup = BoardStackup {
            finish_type_name: String::new(),
            impedance_controlled: false,
            edge_has_connector: false,
            edge_has_castellated_pads: false,
            edge_has_edge_plating: false,
            layers: Vec::new(),
        };

        let layers = map_copper_layers(&enabled, stackup);

        assert_eq!(layers.len(), 2);
        assert_eq!(layers[0].name, "F.Cu");
        assert_eq!(layers[1].name, "B.Cu");
    }

    #[test]
    fn pad_shapes_are_retained_only_on_actual_padstack_layers() {
        let mut shapes = vec![
            PadLayerShape {
                layer_id: 3,
                polygon: Polygon {
                    outline: None,
                    holes: Vec::new(),
                },
            },
            PadLayerShape {
                layer_id: 34,
                polygon: Polygon {
                    outline: None,
                    holes: Vec::new(),
                },
            },
        ];

        retain_present_pad_layers(&mut shapes, &[34]);

        assert_eq!(shapes.len(), 1);
        assert_eq!(shapes[0].layer_id, 34);
    }
}
