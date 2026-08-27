//! Deterministic, KiCad-independent single-layer routing.

use std::cmp::Reverse;
use std::collections::{BTreeMap, BTreeSet, BinaryHeap};
use std::fmt::Display;

use crate::preflight::{BoundsNm, PointNm};

const MAX_EXPLORED_NODES: usize = 250_000;

/// One axis-aligned obstacle on the requested copper layer.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct RouteObstacle {
    pub bounds: BoundsNm,
}

/// Conservative routing settings expressed at the domain boundary in nanometres.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct RouteRequest {
    pub net_name: String,
    pub layer_id: i32,
    pub start: PointNm,
    pub goal: PointNm,
    pub track_width_nm: i64,
    pub clearance_nm: i64,
    pub grid_nm: i64,
    pub board_bounds: BoundsNm,
    pub obstacles: Vec<RouteObstacle>,
}

/// A straight copper segment proposed by the pure planner.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ProposedSegment {
    pub start: PointNm,
    pub end: PointNm,
    pub width_nm: i64,
    pub layer_id: i32,
}

/// Stable reason why a request was not routed.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum RouteFailure {
    InvalidSettings(&'static str),
    EndpointOutsideBoard(&'static str),
    GeometryViolation,
    SearchLimitReached,
    NoRouteFound,
}

impl Display for RouteFailure {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::InvalidSettings(message) => write!(formatter, "invalid settings: {message}"),
            Self::EndpointOutsideBoard(endpoint) => {
                write!(formatter, "{endpoint} endpoint is outside board bounds")
            }
            Self::GeometryViolation => write!(
                formatter,
                "simplified route intersects an inflated obstacle"
            ),
            Self::SearchLimitReached => write!(
                formatter,
                "deterministic search limit of {MAX_EXPLORED_NODES} nodes reached"
            ),
            Self::NoRouteFound => write!(formatter, "no clearance-safe route found"),
        }
    }
}

/// Deterministic result suitable for preview before any `KiCad` mutation.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct RouteProposal {
    pub net_name: String,
    pub layer_id: i32,
    pub segments: Vec<ProposedSegment>,
    pub explored_nodes: usize,
}

impl RouteProposal {
    #[must_use]
    pub fn total_length_nm(&self) -> i64 {
        self.segments
            .iter()
            .map(|segment| {
                (segment.end.x - segment.start.x).abs() + (segment.end.y - segment.start.y).abs()
            })
            .sum()
    }

    #[must_use]
    pub fn fingerprint(&self) -> String {
        let mut hash = 0xcbf2_9ce4_8422_2325_u64;
        for byte in self
            .net_name
            .bytes()
            .chain(self.layer_id.to_le_bytes())
            .chain(self.segments.iter().flat_map(|segment| {
                [
                    segment.start.x,
                    segment.start.y,
                    segment.end.x,
                    segment.end.y,
                    segment.width_nm,
                ]
                .into_iter()
                .flat_map(i64::to_le_bytes)
            }))
        {
            hash ^= u64::from(byte);
            hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
        }
        format!("{hash:016x}")
    }
}

impl Display for RouteProposal {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        writeln!(formatter, "Route proposal for {}", self.net_name)?;
        writeln!(
            formatter,
            "  layer={}, segments={}, length={} mm",
            self.layer_id,
            self.segments.len(),
            format_mm(self.total_length_nm())
        )?;
        writeln!(formatter, "  explored nodes={}", self.explored_nodes)?;
        write!(formatter, "  fingerprint={}", self.fingerprint())
    }
}

#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
enum Direction {
    Start,
    Left,
    Up,
    Right,
    Down,
}

#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
struct State {
    point: PointNm,
    direction: Direction,
}

/// Routes a request with deterministic orthogonal A* search.
///
/// # Errors
///
/// Returns [`RouteFailure`] for invalid settings, endpoints outside the board, or when
/// no path satisfies the conservative obstacle model.
#[allow(clippy::too_many_lines)]
pub fn route(request: &RouteRequest) -> Result<RouteProposal, RouteFailure> {
    validate_request(request)?;
    let start = snap(request.start, request.grid_nm);
    let goal = snap(request.goal, request.grid_nm);
    if !contains(request.board_bounds, start) {
        return Err(RouteFailure::EndpointOutsideBoard("start"));
    }
    if !contains(request.board_bounds, goal) {
        return Err(RouteFailure::EndpointOutsideBoard("goal"));
    }

    let inflation = request.clearance_nm + (request.track_width_nm + 1) / 2;
    let blocked: Vec<BoundsNm> = request
        .obstacles
        .iter()
        .map(|obstacle| inflate(obstacle.bounds, inflation))
        .collect();
    let initial = State {
        point: start,
        direction: Direction::Start,
    };
    let mut open = BinaryHeap::new();
    let mut best = BTreeMap::from([(initial, 0_i64)]);
    let mut previous = BTreeMap::new();
    let mut closed = BTreeSet::new();
    open.push(Reverse((manhattan(start, goal), 0_i64, initial)));

    let mut found = None;
    while let Some(Reverse((_estimated, cost, state))) = open.pop() {
        if cost != *best.get(&state).unwrap_or(&i64::MAX) || !closed.insert(state) {
            continue;
        }
        if closed.len() >= MAX_EXPLORED_NODES {
            return Err(RouteFailure::SearchLimitReached);
        }
        if state.point == goal {
            found = Some(state);
            break;
        }

        for (direction, dx, dy) in [
            (Direction::Left, -1, 0),
            (Direction::Up, 0, -1),
            (Direction::Right, 1, 0),
            (Direction::Down, 0, 1),
        ] {
            let next_point = PointNm {
                x: state.point.x + dx * request.grid_nm,
                y: state.point.y + dy * request.grid_nm,
            };
            if !contains(request.board_bounds, next_point)
                || (next_point != start
                    && next_point != goal
                    && blocked.iter().any(|bounds| {
                        axis_aligned_segment_intersects(state.point, next_point, *bounds)
                    }))
            {
                continue;
            }
            let bend =
                i64::from(state.direction != Direction::Start && state.direction != direction);
            let next_cost = cost + request.grid_nm + bend * request.grid_nm;
            let next = State {
                point: next_point,
                direction,
            };
            if next_cost < *best.get(&next).unwrap_or(&i64::MAX) {
                best.insert(next, next_cost);
                previous.insert(next, state);
                open.push(Reverse((
                    next_cost + manhattan(next_point, goal),
                    next_cost,
                    next,
                )));
            }
        }
    }

    let Some(mut cursor) = found else {
        return Err(RouteFailure::NoRouteFound);
    };
    let explored_nodes = closed.len();
    let mut points = vec![cursor.point];
    while cursor != initial {
        cursor = previous[&cursor];
        points.push(cursor.point);
    }
    points.reverse();
    simplify_collinear(&mut points);
    if request.start != points[0] {
        points.insert(0, request.start);
    }
    if points.last().is_none_or(|point| request.goal != *point) {
        points.push(request.goal);
    }
    simplify_collinear(&mut points);

    let segments: Vec<ProposedSegment> = points
        .windows(2)
        .filter(|pair| pair[0] != pair[1])
        .map(|pair| ProposedSegment {
            start: pair[0],
            end: pair[1],
            width_nm: request.track_width_nm,
            layer_id: request.layer_id,
        })
        .collect();
    if segments.iter().any(|segment| {
        blocked
            .iter()
            .any(|bounds| segment_intersects_bounds(segment.start, segment.end, *bounds))
    }) {
        return Err(RouteFailure::GeometryViolation);
    }
    Ok(RouteProposal {
        net_name: request.net_name.clone(),
        layer_id: request.layer_id,
        segments,
        explored_nodes,
    })
}

fn validate_request(request: &RouteRequest) -> Result<(), RouteFailure> {
    if request.grid_nm <= 0 {
        return Err(RouteFailure::InvalidSettings("grid must be positive"));
    }
    if request.track_width_nm <= 0 {
        return Err(RouteFailure::InvalidSettings(
            "track width must be positive",
        ));
    }
    if request.clearance_nm < 0 {
        return Err(RouteFailure::InvalidSettings(
            "clearance must not be negative",
        ));
    }
    if request.board_bounds.width <= 0 || request.board_bounds.height <= 0 {
        return Err(RouteFailure::InvalidSettings(
            "board bounds must have positive dimensions",
        ));
    }
    Ok(())
}

fn snap(point: PointNm, grid: i64) -> PointNm {
    PointNm {
        x: point.x.div_euclid(grid) * grid,
        y: point.y.div_euclid(grid) * grid,
    }
}

fn contains(bounds: BoundsNm, point: PointNm) -> bool {
    point.x >= bounds.x
        && point.x <= bounds.x + bounds.width
        && point.y >= bounds.y
        && point.y <= bounds.y + bounds.height
}

fn inflate(bounds: BoundsNm, amount: i64) -> BoundsNm {
    BoundsNm {
        x: bounds.x - amount,
        y: bounds.y - amount,
        width: bounds.width + amount * 2,
        height: bounds.height + amount * 2,
    }
}

fn manhattan(left: PointNm, right: PointNm) -> i64 {
    (left.x - right.x).abs() + (left.y - right.y).abs()
}

fn format_mm(nanometres: i64) -> String {
    let micrometres = nanometres / 1_000;
    format!("{}.{:03}", micrometres / 1_000, micrometres % 1_000)
}

fn axis_aligned_segment_intersects(start: PointNm, end: PointNm, bounds: BoundsNm) -> bool {
    if start.x == end.x {
        start.x >= bounds.x
            && start.x <= bounds.x + bounds.width
            && start.y.min(end.y) <= bounds.y + bounds.height
            && start.y.max(end.y) >= bounds.y
    } else {
        start.y >= bounds.y
            && start.y <= bounds.y + bounds.height
            && start.x.min(end.x) <= bounds.x + bounds.width
            && start.x.max(end.x) >= bounds.x
    }
}

fn segment_intersects_bounds(start: PointNm, end: PointNm, bounds: BoundsNm) -> bool {
    if contains(bounds, start) || contains(bounds, end) {
        return true;
    }
    let top_left = PointNm {
        x: bounds.x,
        y: bounds.y,
    };
    let top_right = PointNm {
        x: bounds.x + bounds.width,
        y: bounds.y,
    };
    let bottom_right = PointNm {
        x: bounds.x + bounds.width,
        y: bounds.y + bounds.height,
    };
    let bottom_left = PointNm {
        x: bounds.x,
        y: bounds.y + bounds.height,
    };
    [
        (top_left, top_right),
        (top_right, bottom_right),
        (bottom_right, bottom_left),
        (bottom_left, top_left),
    ]
    .into_iter()
    .any(|(edge_start, edge_end)| segments_intersect(start, end, edge_start, edge_end))
}

fn segments_intersect(a: PointNm, b: PointNm, c: PointNm, d: PointNm) -> bool {
    let ab_c = orientation(a, b, c);
    let ab_d = orientation(a, b, d);
    let cd_a = orientation(c, d, a);
    let cd_b = orientation(c, d, b);
    (ab_c == 0 && point_on_segment(c, a, b))
        || (ab_d == 0 && point_on_segment(d, a, b))
        || (cd_a == 0 && point_on_segment(a, c, d))
        || (cd_b == 0 && point_on_segment(b, c, d))
        || ((ab_c < 0) != (ab_d < 0) && (cd_a < 0) != (cd_b < 0))
}

fn orientation(a: PointNm, b: PointNm, c: PointNm) -> i128 {
    i128::from(b.x - a.x) * i128::from(c.y - a.y) - i128::from(b.y - a.y) * i128::from(c.x - a.x)
}

fn point_on_segment(point: PointNm, start: PointNm, end: PointNm) -> bool {
    point.x >= start.x.min(end.x)
        && point.x <= start.x.max(end.x)
        && point.y >= start.y.min(end.y)
        && point.y <= start.y.max(end.y)
}

fn simplify_collinear(points: &mut Vec<PointNm>) {
    let mut index = 1;
    while index + 1 < points.len() {
        let previous = points[index - 1];
        let current = points[index];
        let next = points[index + 1];
        if (previous.x == current.x && current.x == next.x)
            || (previous.y == current.y && current.y == next.y)
        {
            points.remove(index);
        } else {
            index += 1;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn request() -> RouteRequest {
        RouteRequest {
            net_name: "N1".to_string(),
            layer_id: 0,
            start: PointNm { x: 0, y: 0 },
            goal: PointNm { x: 10, y: 0 },
            track_width_nm: 2,
            clearance_nm: 1,
            grid_nm: 1,
            board_bounds: BoundsNm {
                x: 0,
                y: 0,
                width: 10,
                height: 10,
            },
            obstacles: Vec::new(),
        }
    }

    #[test]
    fn routes_and_simplifies_a_clear_straight_path() {
        let proposal = route(&request()).expect("route");
        assert_eq!(proposal.segments.len(), 1);
        assert_eq!(proposal.total_length_nm(), 10);
        assert_eq!(proposal.segments[0].start, PointNm { x: 0, y: 0 });
        assert_eq!(proposal.segments[0].end, PointNm { x: 10, y: 0 });
    }

    #[test]
    fn deterministically_routes_around_an_inflated_obstacle() {
        let mut input = request();
        input.board_bounds.y = -10;
        input.board_bounds.height = 20;
        input.obstacles.push(RouteObstacle {
            bounds: BoundsNm {
                x: 4,
                y: -1,
                width: 2,
                height: 2,
            },
        });
        let first = route(&input).expect("first route");
        let second = route(&input).expect("second route");
        assert_eq!(first, second);
        assert!(first.segments.len() >= 3);
        assert_eq!(first.fingerprint(), second.fingerprint());
    }

    #[test]
    fn reports_no_solution_when_a_wall_spans_the_board() {
        let mut input = request();
        input.obstacles.push(RouteObstacle {
            bounds: BoundsNm {
                x: 4,
                y: 0,
                width: 2,
                height: 10,
            },
        });
        assert_eq!(route(&input), Err(RouteFailure::NoRouteFound));
    }

    #[test]
    fn does_not_jump_over_a_sub_grid_obstacle() {
        let mut input = request();
        input.grid_nm = 5;
        input.clearance_nm = 0;
        input.track_width_nm = 1;
        input.obstacles.push(RouteObstacle {
            bounds: BoundsNm {
                x: 2,
                y: 0,
                width: 1,
                height: 10,
            },
        });
        assert_eq!(route(&input), Err(RouteFailure::NoRouteFound));
    }

    #[test]
    fn rejects_invalid_settings() {
        let mut input = request();
        input.grid_nm = 0;
        assert!(matches!(
            route(&input),
            Err(RouteFailure::InvalidSettings(_))
        ));
    }
}
