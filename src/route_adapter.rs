//! Translation and transactional application of pure route proposals through `KiCad` IPC.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::{Display, Write as _};

use kicad_autoflow::planner::BoardRoutingPlan;
use kicad_autoflow::preflight::BoardSnapshot;
use kicad_ipc_rs::{CommitAction, KiCadClient, KiCadError};
use prost::Message;
use prost_types::Any;

const TRACK_TYPE_URL: &str = "type.googleapis.com/kiapi.board.types.Track";

#[derive(Clone, PartialEq, Message)]
struct RawKiid {
    #[prost(string, tag = "1")]
    value: String,
}

#[derive(Clone, Copy, PartialEq, Message)]
struct RawVector2 {
    #[prost(int64, tag = "1")]
    x_nm: i64,
    #[prost(int64, tag = "2")]
    y_nm: i64,
}

#[derive(Clone, Copy, PartialEq, Message)]
struct RawDistance {
    #[prost(int64, tag = "1")]
    value_nm: i64,
}

#[derive(Clone, Copy, PartialEq, Message)]
struct RawNetCode {
    #[prost(int32, tag = "1")]
    value: i32,
}

#[derive(Clone, PartialEq, Message)]
struct RawNet {
    #[prost(message, optional, tag = "1")]
    code: Option<RawNetCode>,
    #[prost(string, tag = "2")]
    name: String,
}

#[derive(Clone, PartialEq, Message)]
struct RawTrack {
    #[prost(message, optional, tag = "1")]
    id: Option<RawKiid>,
    #[prost(message, optional, tag = "2")]
    start: Option<RawVector2>,
    #[prost(message, optional, tag = "3")]
    end: Option<RawVector2>,
    #[prost(message, optional, tag = "4")]
    width: Option<RawDistance>,
    #[prost(enumeration = "RawLockedState", tag = "5")]
    locked: i32,
    #[prost(int32, tag = "6")]
    layer: i32,
    #[prost(message, optional, tag = "7")]
    net: Option<RawNet>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, prost::Enumeration)]
#[repr(i32)]
enum RawLockedState {
    Unknown = 0,
    Unlocked = 1,
    Locked = 2,
}

#[derive(Debug)]
pub struct StagedPlan {
    session: kicad_ipc_rs::CommitSession,
    pub created_items: usize,
}

pub struct BoardFileItems {
    pub contents: String,
}

#[derive(Debug)]
pub enum ApplyError {
    Blocked,
    MissingNet(String),
    MissingLayer(i32),
    KiCad(KiCadError),
    CreatedItemCount { expected: usize, actual: usize },
    DropFailed { operation: String, drop: KiCadError },
}

impl Display for ApplyError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Blocked => write!(formatter, "route plan is blocked by safety diagnostics"),
            Self::MissingNet(net) => write!(formatter, "route plan references unknown net {net}"),
            Self::MissingLayer(layer) => {
                write!(
                    formatter,
                    "route plan references unknown copper layer {layer}"
                )
            }
            Self::KiCad(error) => write!(formatter, "KiCad IPC error: {error}"),
            Self::CreatedItemCount { expected, actual } => write!(
                formatter,
                "KiCad created {actual} item(s), expected {expected}"
            ),
            Self::DropFailed { operation, drop } => {
                write!(
                    formatter,
                    "{operation}; dropping KiCad commit also failed: {drop}"
                )
            }
        }
    }
}

impl std::error::Error for ApplyError {}

impl From<KiCadError> for ApplyError {
    fn from(error: KiCadError) -> Self {
        Self::KiCad(error)
    }
}

/// Converts a safe proposal to `KiCad` segment syntax and applies it as one Undo step.
///
/// # Errors
///
/// Returns an error before starting a commit when the plan is blocked or references unknown
/// board data. Once a commit starts, every creation/count failure attempts `CommitAction::Drop`.
pub async fn apply_plan(
    client: &KiCadClient,
    snapshot: &BoardSnapshot,
    plan: &BoardRoutingPlan,
) -> Result<usize, ApplyError> {
    if !plan.safe_to_apply {
        return Err(ApplyError::Blocked);
    }
    let staged = stage_plan(client, snapshot, plan).await?;
    client
        .end_commit(
            staged.session,
            CommitAction::Commit,
            format!("KiCad Autoflow: route {} net(s)", plan.proposals.len()),
        )
        .await?;
    Ok(staged.created_items)
}

async fn stage_plan(
    client: &KiCadClient,
    snapshot: &BoardSnapshot,
    plan: &BoardRoutingPlan,
) -> Result<StagedPlan, ApplyError> {
    let items = track_items(snapshot, plan)?;
    let expected = items.len();
    let session = client.begin_commit().await?;
    let created = match client.create_items(items, None).await {
        Ok(created) => created,
        Err(error) => {
            return drop_after_failure(
                client,
                session,
                format!("failed to create proposed tracks: {error}"),
            )
            .await;
        }
    };
    if created.len() != expected {
        return drop_after_failure(
            client,
            session,
            ApplyError::CreatedItemCount {
                expected,
                actual: created.len(),
            }
            .to_string(),
        )
        .await;
    }
    Ok(StagedPlan {
        session,
        created_items: created.len(),
    })
}

async fn drop_after_failure<T>(
    client: &KiCadClient,
    session: kicad_ipc_rs::CommitSession,
    operation: String,
) -> Result<T, ApplyError> {
    match client
        .end_commit(
            session,
            CommitAction::Drop,
            "KiCad Autoflow: discard failed route",
        )
        .await
    {
        Ok(()) => Err(ApplyError::KiCad(KiCadError::InvalidResponse {
            reason: operation,
        })),
        Err(drop) => Err(ApplyError::DropFailed { operation, drop }),
    }
}

fn track_items(snapshot: &BoardSnapshot, plan: &BoardRoutingPlan) -> Result<Vec<Any>, ApplyError> {
    let net_codes = snapshot
        .nets
        .iter()
        .map(|net| (net.name.as_str(), net.code))
        .collect::<BTreeMap<_, _>>();
    let layers = snapshot
        .copper_layers
        .iter()
        .map(|layer| layer.id)
        .collect::<BTreeSet<_>>();
    let mut items = Vec::new();
    for proposal in &plan.proposals {
        let net_code = *net_codes
            .get(proposal.net_name.as_str())
            .ok_or_else(|| ApplyError::MissingNet(proposal.net_name.clone()))?;
        if !layers.contains(&proposal.layer_id) {
            return Err(ApplyError::MissingLayer(proposal.layer_id));
        }
        for segment in &proposal.segments {
            let track = RawTrack {
                id: None,
                start: Some(RawVector2 {
                    x_nm: segment.start.x,
                    y_nm: segment.start.y,
                }),
                end: Some(RawVector2 {
                    x_nm: segment.end.x,
                    y_nm: segment.end.y,
                }),
                width: Some(RawDistance {
                    value_nm: segment.width_nm,
                }),
                locked: RawLockedState::Unlocked as i32,
                layer: proposal.layer_id,
                net: Some(RawNet {
                    code: Some(RawNetCode { value: net_code }),
                    name: proposal.net_name.clone(),
                }),
            };
            items.push(Any {
                type_url: TRACK_TYPE_URL.to_string(),
                value: track.encode_to_vec(),
            });
        }
    }
    Ok(items)
}

pub fn board_file_items(
    snapshot: &BoardSnapshot,
    plan: &BoardRoutingPlan,
) -> Result<BoardFileItems, ApplyError> {
    let known_nets = snapshot
        .nets
        .iter()
        .map(|net| net.name.as_str())
        .collect::<BTreeSet<_>>();
    let layer_names = snapshot
        .copper_layers
        .iter()
        .map(|layer| (layer.id, kicad_layer_name(&layer.name)))
        .collect::<BTreeMap<_, _>>();
    let mut result = String::new();
    for proposal in &plan.proposals {
        if !known_nets.contains(proposal.net_name.as_str()) {
            return Err(ApplyError::MissingNet(proposal.net_name.clone()));
        }
        let layer_name = layer_names
            .get(&proposal.layer_id)
            .ok_or(ApplyError::MissingLayer(proposal.layer_id))?;
        for segment in &proposal.segments {
            writeln!(
                result,
                "  (segment (start {} {}) (end {} {}) (width {}) (layer \"{}\") (net \"{}\"))",
                format_nm_mm(segment.start.x),
                format_nm_mm(segment.start.y),
                format_nm_mm(segment.end.x),
                format_nm_mm(segment.end.y),
                format_nm_mm(segment.width_nm),
                layer_name,
                escape_sexpr(&proposal.net_name)
            )
            .expect("writing to String cannot fail");
        }
    }
    Ok(BoardFileItems { contents: result })
}

fn kicad_layer_name(domain_name: &str) -> String {
    domain_name
        .strip_prefix("BL_")
        .unwrap_or(domain_name)
        .replace("_Cu", ".Cu")
}

fn format_nm_mm(nanometres: i64) -> String {
    let sign = if nanometres < 0 { "-" } else { "" };
    let absolute = nanometres.unsigned_abs();
    format!("{sign}{}.{:06}", absolute / 1_000_000, absolute % 1_000_000)
}

fn escape_sexpr(value: &str) -> String {
    value.replace('\\', "\\\\").replace('"', "\\\"")
}

#[cfg(test)]
mod tests {
    use super::*;
    use kicad_autoflow::planner::BoardRoutingPlan;
    use kicad_autoflow::preflight::{BoardSnapshot, CopperLayer, NetSnapshot, PointNm};
    use kicad_autoflow::router::{ProposedSegment, RouteProposal};

    fn fixture() -> (BoardSnapshot, BoardRoutingPlan) {
        let snapshot = BoardSnapshot {
            kicad_version: "10.0.5".to_string(),
            copper_layers: vec![CopperLayer {
                id: 0,
                name: "BL_F_Cu".to_string(),
            }],
            nets: vec![NetSnapshot {
                code: 7,
                name: "N1".to_string(),
                rules: None,
            }],
            footprints: Vec::new(),
            pads: Vec::new(),
            tracks: Vec::new(),
            arc_tracks: Vec::new(),
            vias: Vec::new(),
            zones: Vec::new(),
            graphics: Vec::new(),
            unknown_item_count: 0,
        };
        let plan = BoardRoutingPlan {
            proposals: vec![RouteProposal {
                net_name: "N1".to_string(),
                layer_id: 0,
                segments: vec![ProposedSegment {
                    start: PointNm {
                        x: -500_000,
                        y: 1_250_000,
                    },
                    end: PointNm {
                        x: 2_000_000,
                        y: 1_250_000,
                    },
                    width_nm: 250_000,
                    layer_id: 0,
                }],
                explored_nodes: 3,
            }],
            skipped: Vec::new(),
            safe_to_apply: true,
            rule_policy: "test",
        };
        (snapshot, plan)
    }

    #[test]
    fn serializes_wire_compatible_track_protobufs() {
        let (snapshot, plan) = fixture();
        let items = track_items(&snapshot, &plan).expect("serialize");
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].type_url, TRACK_TYPE_URL);
        let track = RawTrack::decode(items[0].value.as_slice()).expect("decode");
        assert_eq!(track.start.expect("start").x_nm, -500_000);
        assert_eq!(track.width.expect("width").value_nm, 250_000);
        assert_eq!(track.layer, 0);
        assert_eq!(track.net.expect("net").name, "N1");
    }

    #[test]
    fn refuses_unknown_nets_before_ipc_mutation() {
        let (snapshot, mut plan) = fixture();
        plan.proposals[0].net_name = "missing".to_string();
        assert!(matches!(
            track_items(&snapshot, &plan),
            Err(ApplyError::MissingNet(_))
        ));
    }

    #[test]
    fn serializes_board_file_segments_for_disposable_drc_copy() {
        let (snapshot, plan) = fixture();
        let items = board_file_items(&snapshot, &plan).expect("serialize");
        assert_eq!(
            items.contents,
            "  (segment (start -0.500000 1.250000) (end 2.000000 1.250000) (width 0.250000) (layer \"F.Cu\") (net \"N1\"))\n"
        );
    }
}
