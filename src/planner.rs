//! Board-level selection and composition of deterministic route proposals.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Display;

use crate::preflight::{
    BoardSnapshot, BoundsNm, NetSnapshot, PadKind, PadSnapshot, PointNm, PolygonNode,
};
use crate::router::{RouteObstacle, RouteProposal, RouteRequest, route};

const DEFAULT_GRID_NM: i64 = 250_000;
// KiCad 10 IPC `BoardLayer::BL_Edge_Cuts` numeric value.
const EDGE_CUTS_LAYER_ID: i32 = 47;
const PRACTICE_TRACK_WIDTH_NM: i64 = 400_000;
const PRACTICE_CLEARANCE_NM: i64 = 250_000;
const PRACTICE_EDGE_CLEARANCE_NM: i64 = 500_000;

/// A net intentionally left unchanged, with a stable diagnostic code.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SkippedNet {
    pub net_name: String,
    pub code: &'static str,
    pub message: String,
}

/// Read-only planning result for all currently supported single-layer nets.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct BoardRoutingPlan {
    pub proposals: Vec<RouteProposal>,
    pub skipped: Vec<SkippedNet>,
    /// False means proposals are useful for development preview but must not be applied.
    pub safe_to_apply: bool,
    pub rule_policy: &'static str,
}

impl Display for BoardRoutingPlan {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        writeln!(formatter, "KiCad Autoflow route preview")?;
        writeln!(
            formatter,
            "  proposed={}, skipped={}, apply={}",
            self.proposals.len(),
            self.skipped.len(),
            if self.safe_to_apply {
                "allowed"
            } else {
                "blocked"
            }
        )?;
        writeln!(formatter, "  rule policy={}", self.rule_policy)?;
        for proposal in &self.proposals {
            writeln!(
                formatter,
                "  ROUTED {}: {} segment(s), {} mm, {}",
                proposal.net_name,
                proposal.segments.len(),
                format_mm(proposal.total_length_nm()),
                proposal.fingerprint()
            )?;
        }
        for skipped in &self.skipped {
            writeln!(
                formatter,
                "  SKIPPED {} [{}] {}",
                skipped.net_name, skipped.code, skipped.message
            )?;
        }
        write!(formatter, "No board changes were made.")
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
struct PlannedObstacle {
    net_name: String,
    layer_id: i32,
    bounds: BoundsNm,
}

/// Plans every supported multi-pad net as a deterministic single-layer tree without
/// mutating `KiCad`.
#[must_use]
#[allow(clippy::too_many_lines)]
pub fn plan_board_nets(snapshot: &BoardSnapshot) -> BoardRoutingPlan {
    let Some(board_bounds) = board_bounds(snapshot) else {
        return BoardRoutingPlan {
            proposals: Vec::new(),
            skipped: snapshot
                .nets
                .iter()
                .filter(|net| !net.name.is_empty())
                .map(|net| skip(net, "BOARD_BOUNDS_MISSING", "board bounds are unavailable"))
                .collect(),
            safe_to_apply: false,
            rule_policy: "conservative-fabrication-fallback-v1",
        };
    };
    let pads_by_net = pads_by_net(snapshot);
    let mut proposals = Vec::new();
    let mut skipped = Vec::new();
    let mut planned_obstacles: Vec<PlannedObstacle> = Vec::new();

    for net in snapshot.nets.iter().filter(|net| !net.name.is_empty()) {
        let pads = pads_by_net
            .get(net.name.as_str())
            .cloned()
            .unwrap_or_default();
        let Some(rules) = &net.rules else {
            skipped.push(skip(
                net,
                "NET_RULES_MISSING",
                "effective net class is unavailable",
            ));
            continue;
        };
        let (Some(netclass_track_width_nm), Some(netclass_clearance_nm)) =
            (rules.track_width_nm, rules.clearance_nm)
        else {
            skipped.push(skip(
                net,
                "NET_DIMENSIONS_MISSING",
                "track width or clearance is unavailable",
            ));
            continue;
        };
        let track_width_nm = netclass_track_width_nm.max(PRACTICE_TRACK_WIDTH_NM);
        let clearance_nm = netclass_clearance_nm.max(PRACTICE_CLEARANCE_NM);
        if pads.len() < 2 {
            skipped.push(skip(
                net,
                "TOO_FEW_PADS",
                &format!("{} copper pad(s); at least 2 are required", pads.len()),
            ));
            continue;
        }
        if pads.iter().any(|pad| pad.locked) {
            skipped.push(skip(net, "LOCKED_ENDPOINT", "an endpoint pad is locked"));
            continue;
        }
        let Some(layer_id) = common_layer_for_all(&pads) else {
            skipped.push(skip(
                net,
                "NO_COMMON_COPPER_LAYER",
                "the net's pads share no enabled copper layer; vias are not enabled yet",
            ));
            continue;
        };
        let mut fixed_obstacles = snapshot
            .pads
            .iter()
            .filter(|pad| pad.net_name.as_deref() != Some(net.name.as_str()))
            .filter(|pad| {
                pad.kind == PadKind::NonPlatedThroughHole
                    || pad.shapes.iter().any(|shape| shape.layer_id == layer_id)
            })
            .filter_map(|pad| pad.bounds)
            .map(|bounds| RouteObstacle { bounds })
            .collect::<Vec<_>>();
        fixed_obstacles.extend(
            snapshot
                .graphics
                .iter()
                .filter(|graphic| graphic.layer_id == EDGE_CUTS_LAYER_ID)
                .filter_map(|graphic| graphic.bounds)
                // A single outline rectangle is already represented by the inset search bounds.
                .filter(|bounds| *bounds != board_bounds)
                .map(|bounds| RouteObstacle {
                    bounds: edge_clearance_bounds(bounds, clearance_nm),
                }),
        );
        // A footprint without pads cannot be a routing endpoint. Treat its complete
        // bounding box conservatively on every layer so mounting holes and other
        // footprint-owned Edge.Cuts remain protected even though KiCad 10's public
        // item query does not return those child graphics separately.
        fixed_obstacles.extend(
            snapshot
                .footprints
                .iter()
                .filter(|footprint| footprint.pad_count == 0)
                .filter_map(|footprint| footprint.bounds)
                .map(|bounds| RouteObstacle {
                    bounds: edge_clearance_bounds(bounds, clearance_nm),
                }),
        );

        let edge_inset = PRACTICE_EDGE_CLEARANCE_NM + (track_width_nm + 1) / 2;
        let Some(routing_bounds) = inset_bounds(board_bounds, edge_inset) else {
            skipped.push(skip(
                net,
                "BOARD_TOO_SMALL",
                "board bounds cannot satisfy conservative edge clearance",
            ));
            continue;
        };
        let endpoints = pads
            .iter()
            .map(|pad| pad_connection_point_within(pad, layer_id, routing_bounds))
            .collect::<Option<Vec<_>>>();
        let Some(endpoints) = endpoints else {
            skipped.push(skip(
                net,
                "PAD_OUTSIDE_ROUTING_AREA",
                "one or more pads do not overlap the edge-clearance-safe routing area",
            ));
            continue;
        };
        let mut connected = BTreeSet::from([0_usize]);
        while connected.len() < pads.len() {
            let mut candidates = Vec::new();
            for &from in &connected {
                for to in 0..pads.len() {
                    if !connected.contains(&to) {
                        candidates.push((manhattan(endpoints[from], endpoints[to]), from, to));
                    }
                }
            }
            candidates.sort_by(|left, right| {
                left.cmp(right).then_with(|| {
                    pads[left.1]
                        .id
                        .cmp(&pads[right.1].id)
                        .then(pads[left.2].id.cmp(&pads[right.2].id))
                })
            });

            let mut routed = None;
            let mut last_error = None;
            for (_, from, to) in candidates {
                let mut obstacles = fixed_obstacles.clone();
                obstacles.extend(
                    planned_obstacles
                        .iter()
                        .filter(|obstacle| {
                            obstacle.layer_id == layer_id && obstacle.net_name != net.name
                        })
                        .map(|obstacle| RouteObstacle {
                            bounds: obstacle.bounds,
                        }),
                );
                let request = RouteRequest {
                    net_name: net.name.clone(),
                    layer_id,
                    start: endpoints[from],
                    goal: endpoints[to],
                    track_width_nm,
                    clearance_nm,
                    grid_nm: DEFAULT_GRID_NM,
                    board_bounds: routing_bounds,
                    obstacles,
                };
                match route(&request) {
                    Ok(proposal) => {
                        routed = Some((to, proposal));
                        break;
                    }
                    Err(error) => last_error = Some(error),
                }
            }

            if let Some((to, proposal)) = routed {
                planned_obstacles.extend(proposal.segments.iter().map(|segment| PlannedObstacle {
                    net_name: net.name.clone(),
                    layer_id,
                    bounds: segment_copper_bounds(segment),
                }));
                proposals.push(proposal);
                connected.insert(to);
            } else {
                skipped.push(skip(
                    net,
                    "PARTIAL_ROUTE",
                    &format!(
                        "connected {}/{} pads; remaining branches have no safe route ({})",
                        connected.len(),
                        pads.len(),
                        last_error.map_or_else(
                            || "no candidate branch".to_string(),
                            |error| error.to_string()
                        )
                    ),
                ));
                break;
            }
        }
    }

    proposals.sort_by(|left, right| left.net_name.cmp(&right.net_name));
    skipped.sort_by(|left, right| left.net_name.cmp(&right.net_name));
    BoardRoutingPlan {
        proposals,
        skipped,
        // KiCad 10 does not expose complete custom design rules / rule areas.
        safe_to_apply: false,
        rule_policy: "conservative-fabrication-fallback-v1",
    }
}

/// Backward-compatible entry point retained for existing plugin callers.
#[must_use]
pub fn plan_simple_two_pad_nets(snapshot: &BoardSnapshot) -> BoardRoutingPlan {
    plan_board_nets(snapshot)
}

fn pads_by_net(snapshot: &BoardSnapshot) -> BTreeMap<&str, Vec<&PadSnapshot>> {
    let mut result: BTreeMap<&str, Vec<&PadSnapshot>> = BTreeMap::new();
    for pad in &snapshot.pads {
        if let Some(net_name) = pad.net_name.as_deref().filter(|name| !name.is_empty()) {
            result.entry(net_name).or_default().push(pad);
        }
    }
    for pads in result.values_mut() {
        pads.sort_by(|left, right| left.id.cmp(&right.id));
    }
    result
}

fn common_layer_for_all(pads: &[&PadSnapshot]) -> Option<i32> {
    let first = pads.first()?;
    first
        .shapes
        .iter()
        .map(|shape| shape.layer_id)
        .filter(|layer| {
            pads[1..]
                .iter()
                .all(|pad| pad.shapes.iter().any(|shape| shape.layer_id == *layer))
        })
        .min()
}

/// Returns a deterministic point inside a pad's exact copper polygon when available.
#[must_use]
pub fn pad_connection_point(pad: &PadSnapshot, layer_id: i32) -> Option<PointNm> {
    pad_copper_bounds(pad, layer_id).map(bounds_center)
}

fn pad_connection_point_within(
    pad: &PadSnapshot,
    layer_id: i32,
    allowed: BoundsNm,
) -> Option<PointNm> {
    let pad_bounds = pad_copper_bounds(pad, layer_id)?;
    intersect_bounds(pad_bounds, allowed).map(bounds_center)
}

fn pad_copper_bounds(pad: &PadSnapshot, layer_id: i32) -> Option<BoundsNm> {
    let points = pad
        .shapes
        .iter()
        .filter(|shape| shape.layer_id == layer_id)
        .flat_map(|shape| shape.polygon.outline.iter())
        .flat_map(|outline| &outline.nodes)
        .flat_map(|node| match node {
            PolygonNode::Point(point) => [Some(*point), None, None],
            PolygonNode::Arc { start, mid, end } => [Some(*start), Some(*mid), Some(*end)],
        })
        .flatten();
    union_points(points).or(pad.bounds)
}

fn bounds_center(bounds: BoundsNm) -> PointNm {
    PointNm {
        x: bounds.x + bounds.width / 2,
        y: bounds.y + bounds.height / 2,
    }
}

fn intersect_bounds(left: BoundsNm, right: BoundsNm) -> Option<BoundsNm> {
    let x = left.x.max(right.x);
    let y = left.y.max(right.y);
    let max_x = (left.x + left.width).min(right.x + right.width);
    let max_y = (left.y + left.height).min(right.y + right.height);
    (max_x >= x && max_y >= y).then_some(BoundsNm {
        x,
        y,
        width: max_x - x,
        height: max_y - y,
    })
}

fn union_points(points: impl Iterator<Item = PointNm>) -> Option<BoundsNm> {
    points
        .map(|point| BoundsNm {
            x: point.x,
            y: point.y,
            width: 0,
            height: 0,
        })
        .reduce(|left, right| {
            let min_x = left.x.min(right.x);
            let min_y = left.y.min(right.y);
            let max_x = (left.x + left.width).max(right.x + right.width);
            let max_y = (left.y + left.height).max(right.y + right.height);
            BoundsNm {
                x: min_x,
                y: min_y,
                width: max_x - min_x,
                height: max_y - min_y,
            }
        })
}

fn board_bounds(snapshot: &BoardSnapshot) -> Option<BoundsNm> {
    let edge_bounds = snapshot
        .graphics
        .iter()
        .filter(|graphic| graphic.layer_id == EDGE_CUTS_LAYER_ID)
        .filter_map(|graphic| graphic.bounds);
    union_bounds(edge_bounds).or_else(|| {
        // Development fallback for boards whose outline is not available through the binding.
        union_bounds(snapshot.pads.iter().filter_map(|pad| pad.bounds)).map(|bounds| {
            let margin = 5_000_000;
            BoundsNm {
                x: bounds.x - margin,
                y: bounds.y - margin,
                width: bounds.width + margin * 2,
                height: bounds.height + margin * 2,
            }
        })
    })
}

fn union_bounds(bounds: impl Iterator<Item = BoundsNm>) -> Option<BoundsNm> {
    bounds.reduce(|left, right| {
        let min_x = left.x.min(right.x);
        let min_y = left.y.min(right.y);
        let max_x = (left.x + left.width).max(right.x + right.width);
        let max_y = (left.y + left.height).max(right.y + right.height);
        BoundsNm {
            x: min_x,
            y: min_y,
            width: max_x - min_x,
            height: max_y - min_y,
        }
    })
}

fn inset_bounds(bounds: BoundsNm, amount: i64) -> Option<BoundsNm> {
    let width = bounds.width - amount * 2;
    let height = bounds.height - amount * 2;
    (width > 0 && height > 0).then_some(BoundsNm {
        x: bounds.x + amount,
        y: bounds.y + amount,
        width,
        height,
    })
}

fn segment_copper_bounds(segment: &crate::router::ProposedSegment) -> BoundsNm {
    let radius = (segment.width_nm + 1) / 2;
    BoundsNm {
        x: segment.start.x.min(segment.end.x) - radius,
        y: segment.start.y.min(segment.end.y) - radius,
        width: (segment.start.x - segment.end.x).abs() + radius * 2,
        height: (segment.start.y - segment.end.y).abs() + radius * 2,
    }
}

fn edge_clearance_bounds(bounds: BoundsNm, route_clearance_nm: i64) -> BoundsNm {
    let extra = (PRACTICE_EDGE_CLEARANCE_NM - route_clearance_nm).max(0);
    BoundsNm {
        x: bounds.x - extra,
        y: bounds.y - extra,
        width: bounds.width + extra * 2,
        height: bounds.height + extra * 2,
    }
}

fn manhattan(left: PointNm, right: PointNm) -> i64 {
    (left.x - right.x).abs() + (left.y - right.y).abs()
}

fn skip(net: &NetSnapshot, code: &'static str, message: &str) -> SkippedNet {
    SkippedNet {
        net_name: net.name.clone(),
        code,
        message: message.to_string(),
    }
}

fn format_mm(nanometres: i64) -> String {
    let micrometres = nanometres / 1_000;
    format!("{}.{:03}", micrometres / 1_000, micrometres % 1_000)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::preflight::{
        BoardGraphicSnapshot, CopperLayer, GraphicGeometry, NetRules, PadKind, PadLayerShape,
        Polygon, PolygonPath,
    };

    fn pad(id: &str, net_name: &str, x: i64) -> PadSnapshot {
        PadSnapshot {
            id: Some(id.to_string()),
            number: id.to_string(),
            net_name: Some(net_name.to_string()),
            kind: PadKind::SurfaceMount,
            locked: false,
            bounds: Some(BoundsNm {
                x,
                y: 5_000_000,
                width: 1_000_000,
                height: 1_000_000,
            }),
            shapes: vec![PadLayerShape {
                layer_id: 0,
                polygon: Polygon {
                    outline: Some(PolygonPath {
                        nodes: Vec::new(),
                        closed: true,
                    }),
                    holes: Vec::new(),
                },
            }],
        }
    }

    fn snapshot() -> BoardSnapshot {
        BoardSnapshot {
            kicad_version: "10.0.5".to_string(),
            copper_layers: vec![CopperLayer {
                id: 0,
                name: "F.Cu".to_string(),
            }],
            nets: vec![NetSnapshot {
                code: 1,
                name: "N1".to_string(),
                rules: Some(NetRules {
                    class_name: "Default".to_string(),
                    constituent_classes: Vec::new(),
                    clearance_nm: Some(200_000),
                    track_width_nm: Some(250_000),
                    diff_pair_track_width_nm: None,
                    diff_pair_gap_nm: None,
                    diff_pair_via_gap_nm: None,
                    has_unexpanded_via_defaults: false,
                }),
            }],
            footprints: Vec::new(),
            pads: vec![pad("1", "N1", 1_000_000), pad("2", "N1", 8_000_000)],
            tracks: Vec::new(),
            arc_tracks: Vec::new(),
            vias: Vec::new(),
            zones: Vec::new(),
            graphics: Vec::new(),
            unknown_item_count: 0,
        }
    }

    #[test]
    fn plans_a_deterministic_two_pad_net_but_keeps_apply_blocked() {
        let first = plan_simple_two_pad_nets(&snapshot());
        let second = plan_simple_two_pad_nets(&snapshot());
        assert_eq!(first, second);
        assert_eq!(first.proposals.len(), 1);
        assert!(first.skipped.is_empty());
        assert!(!first.safe_to_apply);
    }

    #[test]
    fn plans_a_deterministic_tree_for_multi_pad_nets() {
        let mut input = snapshot();
        input.pads.push(pad("3", "N1", 4_000_000));
        let first = plan_board_nets(&input);
        let second = plan_board_nets(&input);
        assert_eq!(first, second);
        assert_eq!(first.proposals.len(), 2);
        assert!(first.skipped.is_empty());
    }

    #[test]
    fn locked_endpoint_is_never_planned() {
        let mut input = snapshot();
        input.pads[0].locked = true;
        let plan = plan_simple_two_pad_nets(&input);
        assert!(plan.proposals.is_empty());
        assert_eq!(plan.skipped[0].code, "LOCKED_ENDPOINT");
    }

    #[test]
    fn keeps_successful_tree_branches_and_reports_unrouted_pads() {
        let mut input = snapshot();
        input.pads = vec![
            pad("1", "N1", 1_000_000),
            pad("2", "N1", 2_000_000),
            pad("3", "N1", 8_000_000),
        ];
        let mut wall = pad("wall", "OTHER", 4_500_000);
        wall.kind = PadKind::NonPlatedThroughHole;
        wall.bounds = Some(BoundsNm {
            x: 4_500_000,
            y: 0,
            width: 1_000_000,
            height: 10_000_000,
        });
        input.pads.push(wall);
        input.graphics.push(BoardGraphicSnapshot {
            id: Some("outline".to_string()),
            layer_id: EDGE_CUTS_LAYER_ID,
            net_name: None,
            locked: true,
            bounds: Some(BoundsNm {
                x: 0,
                y: 0,
                width: 10_000_000,
                height: 10_000_000,
            }),
            geometry: GraphicGeometry::Unavailable,
        });

        let plan = plan_board_nets(&input);

        assert_eq!(plan.proposals.len(), 1);
        assert_eq!(plan.skipped.len(), 1);
        assert_eq!(plan.skipped[0].code, "PARTIAL_ROUTE");
        assert!(plan.skipped[0].message.contains("connected 2/3 pads"));
    }
}
