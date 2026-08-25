# Architecture and delivery plan

## Safety boundary

Autoflow has two phases:

1. **Plan** takes an immutable board snapshot and returns proposed traces, vias, zones,
   skipped items, and diagnostics.
2. **Apply** translates an accepted proposal to KiCad objects in one commit transaction.

The planner cannot save a board or call KiCad. This boundary makes dry runs real rather
than a UI flag around mutating code.

## Components

```text
KiCad PCB Editor
      |
      | IPC API
      v
KiCad adapter ----> immutable board snapshot
                         |
                         v
                 routing / GND planners
                         |
                         v
                 proposal + diagnostics
                         |
                  user accepts/rejects
                         |
                         v
KiCad mutation layer (single Undo commit)
```

The library crate owns coordinates, obstacles, connectivity goals, costs, proposals,
and diagnostics. The binary crate owns the `kicad-ipc-rs` adapter, unit conversion,
snapshot extraction, process output, and board mutations.

## KiCad 10 preflight boundary

The read-only adapter constructs a domain `BoardSnapshot` from routing-relevant IPC item
types only. It obtains exact pad polygons from KiCad for every enabled copper layer and
retains integer-nanometre track, arc, via, zone, board-graphic, and bounding-box data.
Queries and snapshot ordering are deterministic.

Preflight fails closed when the available data cannot justify routing. Stable diagnostic
codes identify missing item geometry, unresolved net-class dimensions, rule areas, zones,
unclassified footprint child graphics, and unknown item types. KiCad 10 does not expose
complete board or custom design rules through IPC, so safe auto-apply remains blocked until
proposal geometry can be planned conservatively. A bounding box is useful for a conservative
report but is not represented as exact via, zone, or keepout geometry.

The binary adapter also implements an independent DRC acceptance path. It asks KiCad for the
matching `kicad-cli` executable, creates a project-aware copy of the active board through IPC,
refills zones and runs DRC on that copy, parses all three JSON finding sections, and deletes
the temporary workspace. Exit code 5 means findings remain and is not treated as a process
failure. The original board is neither changed nor saved. This currently establishes a board
baseline; the same gate will be reused after a future proposal is applied to a disposable
copy and again after an accepted live-board commit.

## Routing strategy

The first router will handle selected two-terminal nets on one copper layer:

- Inflate obstacles by clearance plus half trace width.
- Snap source and target escape points to a configurable routing grid.
- Use deterministic A* with bend and congestion penalties.
- Simplify collinear grid steps into KiCad track segments.
- Reject a proposal if exact-geometry validation detects a clearance or connectivity
  failure.

Later iterations may add negotiated congestion, multilayer search, via costs, fan-out,
and rip-up/retry. Differential pairs and length tuning stay separate because their
constraints and acceptance criteria differ from ordinary nets.

## GND strategy

GND processing is not treated as filling every empty area indiscriminately:

- Resolve ground nets by configured names and require an unambiguous match.
- Refill existing zones as the first low-risk operation.
- Add zones only on explicitly selected layers and inside the board outline.
- Respect copper keepouts, rule areas, thermal settings, and zone priorities.
- Propose stitching vias on a configurable grid, then remove candidates that violate
  edge, hole, pad, copper, or keepout clearance.
- Verify every accepted stitching via belongs to the intended ground net.

## Milestones

1. **Preflight:** board snapshot and actionable diagnostics.
2. **Simple router:** selected single-layer, two-terminal nets; preview only first.
3. **Safe apply:** one Undo transaction and post-apply connectivity validation.
4. **GND zones:** existing-zone refill, then explicit zone creation.
5. **GND stitching:** candidate generation, clearance filtering, and apply.
6. **Advanced routing:** multilayer vias and negotiated congestion.

Each milestone must leave unsupported cases untouched and explain why they were skipped.
