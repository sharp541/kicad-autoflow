//! KiCad-independent board snapshot and conservative preflight diagnostics.

use std::fmt::{Display, Write as _};

/// Integer-nanometre point copied from a `KiCad` API response.
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub struct PointNm {
    pub x: i64,
    pub y: i64,
}

/// Axis-aligned item bounds in integer nanometres.
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub struct BoundsNm {
    pub x: i64,
    pub y: i64,
    pub width: i64,
    pub height: i64,
}

/// One node in a `KiCad` polygon outline.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PolygonNode {
    Point(PointNm),
    Arc {
        start: PointNm,
        mid: PointNm,
        end: PointNm,
    },
}

/// Closed or open polygon path.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PolygonPath {
    pub nodes: Vec<PolygonNode>,
    pub closed: bool,
}

/// Polygon with optional holes.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Polygon {
    pub outline: Option<PolygonPath>,
    pub holes: Vec<PolygonPath>,
}

/// Enabled copper layer.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct CopperLayer {
    pub id: i32,
    pub name: String,
}

/// Effective routing defaults exposed by `KiCad` 10 net-class APIs.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct NetRules {
    pub class_name: String,
    pub constituent_classes: Vec<String>,
    pub clearance_nm: Option<i64>,
    pub track_width_nm: Option<i64>,
    pub diff_pair_track_width_nm: Option<i64>,
    pub diff_pair_gap_nm: Option<i64>,
    pub diff_pair_via_gap_nm: Option<i64>,
    /// The binding exposes whether a via stack exists, but not its full geometry.
    pub has_unexpanded_via_defaults: bool,
}

/// Net and its effective net-class defaults.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct NetSnapshot {
    pub code: i32,
    pub name: String,
    pub rules: Option<NetRules>,
}

/// Pad category relevant to copper planning.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PadKind {
    ThroughHole,
    SurfaceMount,
    EdgeConnector,
    NonPlatedThroughHole,
    Unknown(i32),
}

/// Exact KiCad-computed pad polygon on one copper layer.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PadLayerShape {
    pub layer_id: i32,
    pub polygon: Polygon,
}

/// Placed pad data available through `KiCad` 10 IPC.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PadSnapshot {
    pub id: Option<String>,
    pub number: String,
    pub net_name: Option<String>,
    pub kind: PadKind,
    pub locked: bool,
    pub bounds: Option<BoundsNm>,
    pub shapes: Vec<PadLayerShape>,
}

/// Existing straight copper track.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct TrackSnapshot {
    pub id: Option<String>,
    pub start: Option<PointNm>,
    pub end: Option<PointNm>,
    pub width_nm: Option<i64>,
    pub layer_id: i32,
    pub net_name: Option<String>,
    pub locked: bool,
}

/// Existing arc copper track.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ArcTrackSnapshot {
    pub id: Option<String>,
    pub start: Option<PointNm>,
    pub mid: Option<PointNm>,
    pub end: Option<PointNm>,
    pub width_nm: Option<i64>,
    pub layer_id: i32,
    pub net_name: Option<String>,
    pub locked: bool,
}

/// Existing via. Bounds are retained as a conservative obstacle because the current
/// binding does not expose the per-layer copper shapes in its public read model.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ViaSnapshot {
    pub id: Option<String>,
    pub position: Option<PointNm>,
    pub net_name: Option<String>,
    pub layer_ids: Vec<i32>,
    pub bounds: Option<BoundsNm>,
    pub locked: bool,
    pub copper_shape_complete: bool,
}

/// Zone category reported by `KiCad`.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ZoneKind {
    Copper,
    Graphical,
    RuleArea,
    Teardrop,
    Unknown(i32),
}

/// Zone metadata exposed by the current binding.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ZoneSnapshot {
    pub id: Option<String>,
    pub name: String,
    pub kind: ZoneKind,
    pub layer_ids: Vec<i32>,
    pub priority: u32,
    pub locked: bool,
    pub bounds: Option<BoundsNm>,
    /// False on `KiCad` 10 with `kicad-ipc-rs` 0.5.1 because rule-area flags,
    /// outlines, zone nets, and filled polygons are not in its public read model.
    pub geometry_complete: bool,
}

/// Board graphic geometry retained for outline and obstacle analysis.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum GraphicGeometry {
    Segment {
        start: Option<PointNm>,
        end: Option<PointNm>,
    },
    Rectangle {
        top_left: Option<PointNm>,
        bottom_right: Option<PointNm>,
        corner_radius_nm: Option<i64>,
    },
    Arc {
        start: Option<PointNm>,
        mid: Option<PointNm>,
        end: Option<PointNm>,
    },
    Circle {
        center: Option<PointNm>,
        radius_point: Option<PointNm>,
    },
    Bezier {
        start: Option<PointNm>,
        control1: Option<PointNm>,
        control2: Option<PointNm>,
        end: Option<PointNm>,
    },
    /// The binding reports only the number of polygons for this case.
    PolygonUnavailable {
        polygon_count: usize,
    },
    Unavailable,
}

/// Board-level graphic that may describe Edge.Cuts or authored copper.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct BoardGraphicSnapshot {
    pub id: Option<String>,
    pub layer_id: i32,
    pub net_name: Option<String>,
    pub locked: bool,
    pub bounds: Option<BoundsNm>,
    pub geometry: GraphicGeometry,
}

/// Footprint metadata used to detect binding-level blind spots.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct FootprintSnapshot {
    pub id: Option<String>,
    pub reference: Option<String>,
    pub locked: bool,
    pub definition_item_count: usize,
    pub pad_count: usize,
    pub bounds: Option<BoundsNm>,
}

/// Immutable input boundary between the `KiCad` adapter and pure planning code.
#[derive(Clone, Debug, PartialEq)]
pub struct BoardSnapshot {
    pub kicad_version: String,
    pub copper_layers: Vec<CopperLayer>,
    pub nets: Vec<NetSnapshot>,
    pub footprints: Vec<FootprintSnapshot>,
    pub pads: Vec<PadSnapshot>,
    pub tracks: Vec<TrackSnapshot>,
    pub arc_tracks: Vec<ArcTrackSnapshot>,
    pub vias: Vec<ViaSnapshot>,
    pub zones: Vec<ZoneSnapshot>,
    pub graphics: Vec<BoardGraphicSnapshot>,
    pub unknown_item_count: usize,
}

/// Severity used by dry-run diagnostics.
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub enum DiagnosticSeverity {
    Info,
    Warning,
    Blocker,
}

impl Display for DiagnosticSeverity {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Info => write!(formatter, "INFO"),
            Self::Warning => write!(formatter, "WARNING"),
            Self::Blocker => write!(formatter, "BLOCKER"),
        }
    }
}

/// Actionable preflight finding with a stable code.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Diagnostic {
    pub severity: DiagnosticSeverity,
    pub code: &'static str,
    pub message: String,
}

/// Counts printed by the read-only preflight action.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct SnapshotSummary {
    pub copper_layers: usize,
    pub nets: usize,
    pub footprints: usize,
    pub pads: usize,
    pub tracks: usize,
    pub vias: usize,
    pub zones: usize,
    pub graphics: usize,
}

/// Result of evaluating whether the snapshot is sufficient for conservative routing.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PreflightReport {
    pub kicad_version: String,
    pub copper_layer_names: Vec<String>,
    pub summary: SnapshotSummary,
    pub diagnostics: Vec<Diagnostic>,
}

impl PreflightReport {
    #[must_use]
    pub fn routing_ready(&self) -> bool {
        !self
            .diagnostics
            .iter()
            .any(|diagnostic| diagnostic.severity == DiagnosticSeverity::Blocker)
    }
}

impl Display for PreflightReport {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        writeln!(formatter, "KiCad Autoflow preflight")?;
        writeln!(formatter, "  KiCad: {}", self.kicad_version)?;
        writeln!(
            formatter,
            "  copper layers ({}): {}",
            self.summary.copper_layers,
            self.copper_layer_names.join(", ")
        )?;
        writeln!(
            formatter,
            "  footprints={}, pads={}, nets={}",
            self.summary.footprints, self.summary.pads, self.summary.nets
        )?;
        writeln!(
            formatter,
            "  tracks={}, vias={}, zones={}, graphics={}",
            self.summary.tracks, self.summary.vias, self.summary.zones, self.summary.graphics
        )?;
        writeln!(
            formatter,
            "  routing readiness: {}",
            if self.routing_ready() {
                "READY"
            } else {
                "BLOCKED"
            }
        )?;
        writeln!(formatter, "Diagnostics:")?;
        for diagnostic in &self.diagnostics {
            writeln!(
                formatter,
                "  {} [{}] {}",
                diagnostic.severity, diagnostic.code, diagnostic.message
            )?;
        }
        write!(formatter, "No board changes were made.")
    }
}

impl BoardSnapshot {
    /// Evaluates completeness without consulting `KiCad` or mutating the board.
    #[must_use]
    pub fn preflight(&self) -> PreflightReport {
        let summary = SnapshotSummary {
            copper_layers: self.copper_layers.len(),
            nets: self.nets.len(),
            footprints: self.footprints.len(),
            pads: self.pads.len(),
            tracks: self.tracks.len() + self.arc_tracks.len(),
            vias: self.vias.len(),
            zones: self.zones.len(),
            graphics: self.graphics.len(),
        };
        let mut diagnostics = Vec::new();

        diagnostics.push(Diagnostic {
            severity: DiagnosticSeverity::Blocker,
            code: "KICAD10_DESIGN_RULES_UNAVAILABLE",
            message: "KiCad 10 IPC exposes net-class defaults but not complete board/custom design rules; copied-board DRC is an acceptance gate, not a substitute for safe proposal planning".to_string(),
        });

        self.add_rule_diagnostics(&mut diagnostics);
        self.add_item_geometry_diagnostics(&mut diagnostics);
        self.add_binding_gap_diagnostics(&mut diagnostics);
        diagnostics.sort_by_key(|diagnostic| (diagnostic.severity, diagnostic.code));
        diagnostics.reverse();

        PreflightReport {
            kicad_version: self.kicad_version.clone(),
            copper_layer_names: self
                .copper_layers
                .iter()
                .map(|layer| layer.name.clone())
                .collect(),
            summary,
            diagnostics,
        }
    }

    fn add_rule_diagnostics(&self, diagnostics: &mut Vec<Diagnostic>) {
        if self.copper_layers.is_empty() {
            diagnostics.push(blocker(
                "NO_COPPER_LAYERS",
                "no enabled copper layers were returned",
            ));
        }
        let nets_without_rules = self.nets.iter().filter(|net| net.rules.is_none()).count();
        if nets_without_rules > 0 {
            diagnostics.push(blocker(
                "NET_RULES_MISSING",
                format_count(
                    nets_without_rules,
                    "net has",
                    "nets have",
                    "no effective net class",
                ),
            ));
        }

        let nets_without_dimensions = self
            .nets
            .iter()
            .filter(|net| {
                net.rules.as_ref().is_some_and(|rules| {
                    rules.clearance_nm.is_none() || rules.track_width_nm.is_none()
                })
            })
            .count();
        if nets_without_dimensions > 0 {
            diagnostics.push(blocker(
                "NET_DIMENSIONS_MISSING",
                format_count(
                    nets_without_dimensions,
                    "net is",
                    "nets are",
                    "missing clearance or track width",
                ),
            ));
        }
    }

    fn add_item_geometry_diagnostics(&self, diagnostics: &mut Vec<Diagnostic>) {
        let malformed_tracks = self
            .tracks
            .iter()
            .filter(|track| {
                track.id.is_none()
                    || track.start.is_none()
                    || track.end.is_none()
                    || track.width_nm.is_none()
            })
            .count()
            + self
                .arc_tracks
                .iter()
                .filter(|track| {
                    track.id.is_none()
                        || track.start.is_none()
                        || track.mid.is_none()
                        || track.end.is_none()
                        || track.width_nm.is_none()
                })
                .count();
        if malformed_tracks > 0 {
            diagnostics.push(blocker(
                "TRACK_GEOMETRY_INCOMPLETE",
                format!("{malformed_tracks} existing track item(s) have incomplete geometry"),
            ));
        }

        let copper_pads_without_shapes = self
            .pads
            .iter()
            .filter(|pad| {
                pad.kind != PadKind::NonPlatedThroughHole
                    && (pad.id.is_none() || pad.shapes.is_empty())
            })
            .count();
        if copper_pads_without_shapes > 0 {
            diagnostics.push(blocker(
                "PAD_GEOMETRY_INCOMPLETE",
                format!("{copper_pads_without_shapes} copper pad(s) have no usable layer polygon"),
            ));
        }
    }

    fn add_binding_gap_diagnostics(&self, diagnostics: &mut Vec<Diagnostic>) {
        let incomplete_vias = self
            .vias
            .iter()
            .filter(|via| !via.copper_shape_complete)
            .count();
        if incomplete_vias > 0 {
            diagnostics.push(blocker(
                "VIA_GEOMETRY_CONSERVATIVE_ONLY",
                format!(
                    "{incomplete_vias} via(s) have bounds but no exact per-layer copper polygon"
                ),
            ));
        }

        let rule_areas = self
            .zones
            .iter()
            .filter(|zone| zone.kind == ZoneKind::RuleArea)
            .count();
        if rule_areas > 0 {
            diagnostics.push(blocker(
                "RULE_AREAS_INCOMPLETE",
                format!(
                    "{rule_areas} rule area(s) cannot be fully decoded by the current Rust binding"
                ),
            ));
        }

        let incomplete_zones = self
            .zones
            .iter()
            .filter(|zone| !zone.geometry_complete)
            .count();
        if incomplete_zones > 0 {
            diagnostics.push(blocker(
                "ZONE_GEOMETRY_INCOMPLETE",
                format!("{incomplete_zones} zone(s) lack complete outline/fill/net settings in the public binding model"),
            ));
        }

        let unavailable_polygons = self
            .graphics
            .iter()
            .filter(|graphic| {
                matches!(
                    graphic.geometry,
                    GraphicGeometry::PolygonUnavailable { .. } | GraphicGeometry::Unavailable
                )
            })
            .count();
        if unavailable_polygons > 0 {
            diagnostics.push(blocker(
                "BOARD_GRAPHICS_INCOMPLETE",
                format!("{unavailable_polygons} board graphic(s) have unavailable geometry"),
            ));
        }

        let footprints_with_unclassified_children = self
            .footprints
            .iter()
            .filter(|footprint| footprint.definition_item_count > footprint.pad_count)
            .count();
        if footprints_with_unclassified_children > 0 {
            diagnostics.push(blocker(
                "FOOTPRINT_CHILDREN_UNCLASSIFIED",
                format!("{footprints_with_unclassified_children} footprint(s) contain child graphics whose copper relevance is not exposed"),
            ));
        }

        if self.unknown_item_count > 0 {
            diagnostics.push(blocker(
                "UNKNOWN_ITEMS",
                format!(
                    "{} requested PCB item(s) were not decoded",
                    self.unknown_item_count
                ),
            ));
        }
    }
}

fn blocker(code: &'static str, message: impl Into<String>) -> Diagnostic {
    Diagnostic {
        severity: DiagnosticSeverity::Blocker,
        code,
        message: message.into(),
    }
}

fn format_count(count: usize, singular: &str, plural: &str, suffix: &str) -> String {
    let mut message = String::new();
    let verb = if count == 1 { singular } else { plural };
    write!(message, "{count} {verb} {suffix}").expect("writing to a String cannot fail");
    message
}

#[cfg(test)]
mod tests {
    use super::*;

    fn minimal_snapshot() -> BoardSnapshot {
        BoardSnapshot {
            kicad_version: "10.0.1".to_string(),
            copper_layers: vec![CopperLayer {
                id: 0,
                name: "F.Cu".to_string(),
            }],
            nets: vec![NetSnapshot {
                code: 1,
                name: "SIGNAL".to_string(),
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
            pads: Vec::new(),
            tracks: Vec::new(),
            arc_tracks: Vec::new(),
            vias: Vec::new(),
            zones: Vec::new(),
            graphics: Vec::new(),
            unknown_item_count: 0,
        }
    }

    #[test]
    fn kicad_ten_rule_limitation_is_always_explicit() {
        let report = minimal_snapshot().preflight();

        assert!(!report.routing_ready());
        assert!(report.diagnostics.iter().any(|diagnostic| {
            diagnostic.code == "KICAD10_DESIGN_RULES_UNAVAILABLE"
                && diagnostic.severity == DiagnosticSeverity::Blocker
        }));
    }

    #[test]
    fn incomplete_geometry_is_reported_by_stable_codes() {
        let mut snapshot = minimal_snapshot();
        snapshot.pads.push(PadSnapshot {
            id: Some("pad-1".to_string()),
            number: "1".to_string(),
            net_name: Some("SIGNAL".to_string()),
            kind: PadKind::SurfaceMount,
            locked: false,
            bounds: None,
            shapes: Vec::new(),
        });
        snapshot.zones.push(ZoneSnapshot {
            id: Some("zone-1".to_string()),
            name: "keepout".to_string(),
            kind: ZoneKind::RuleArea,
            layer_ids: vec![0],
            priority: 0,
            locked: false,
            bounds: None,
            geometry_complete: false,
        });

        let report = snapshot.preflight();
        let codes = report
            .diagnostics
            .iter()
            .map(|diagnostic| diagnostic.code)
            .collect::<Vec<_>>();

        assert!(codes.contains(&"PAD_GEOMETRY_INCOMPLETE"));
        assert!(codes.contains(&"RULE_AREAS_INCOMPLETE"));
        assert!(codes.contains(&"ZONE_GEOMETRY_INCOMPLETE"));
    }

    #[test]
    fn report_is_read_only_and_uses_millimetre_friendly_layer_names() {
        let text = minimal_snapshot().preflight().to_string();

        assert!(text.contains("copper layers (1): F.Cu"));
        assert!(text.contains("routing readiness: BLOCKED"));
        assert!(text.ends_with("No board changes were made."));
    }
}
