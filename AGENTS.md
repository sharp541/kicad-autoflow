# KiCad Autoflow repository guide

## Mission

Build a KiCad PCB Editor extension that assists with deterministic trace routing and
ground treatment (copper zones and stitching vias). The tool must make conservative,
reviewable changes and must never silently produce a board that merely looks routed.

## Supported platform

- Target KiCad 10.0.1 or newer.
- Use KiCad's official IPC protocol through Rust. The current adapter uses
  `kicad-ipc-rs`; isolate it from domain code so the binding can be replaced.
- Package the extension as a KiCad `exec` runtime plugin. Do not introduce Python or
  code that depends on the legacy in-process `pcbnew`/SWIG API.
- The plugin communicates with a running PCB Editor. Pure routing and geometry code
  must remain usable without KiCad so it can be tested in isolation.
- Treat KiCad coordinates as integer nanometres at API boundaries. Give user-facing
  dimensions in millimetres and make conversions explicit.

## Design rules

- Keep the library modules free of `kicad-ipc-rs`, GUI libraries, and platform APIs.
  Put KiCad translations and process startup in the binary adapter.
- Make routing deterministic: identical board data and settings must produce identical
  proposals.
- Preserve locked items, keepouts, net classes, differential-pair constraints, and
  user-authored copper unless the user explicitly opts in to changing them.
- Separate planning from application. Planning returns a proposal and diagnostics;
  applying a proposal is a distinct operation.
- Board mutations must use `begin_commit()` and either `push_commit()` or
  `drop_commit()`, so one run is one KiCad Undo step and failures leave no partial edit.
- Do not save the board automatically. Let the user inspect, undo, run DRC, and save.
- Do not claim a connection is valid from geometry alone. Connectivity and DRC are
  acceptance gates.
- Prefer a useful partial result with an explicit unrouted-net report over unsafe
  geometry.

## Initial scope

1. Read board geometry, nets, net classes, copper layers, keepouts, and locked items.
2. Produce a read-only preflight report.
3. Route selected simple two-terminal nets with a deterministic grid search and no
   layer changes.
4. Add controlled layer changes and vias.
5. Create/refill GND zones while respecting keepouts and clearances.
6. Add configurable GND stitching vias, then validate connectivity and DRC.

High-speed length tuning, arbitrary differential-pair routing, RF layout, impedance
field solving, and placement optimization are outside the first MVP.

## Repository layout

- `src/lib.rs` and its modules: pure planning and domain logic.
- `src/main.rs`: executable IPC adapter and plugin entry point.
- `plugin/kicad-autoflow/`: generated native binary plus manifest installed into KiCad.
- `scripts/`: reproducible build and packaging helpers.
- `docs/`: architecture, decisions, and development roadmap.

## Working locally

Use Rust 1.85 or newer.

```bash
cargo fmt --all --check
cargo test
cargo clippy --all-targets -- -D warnings
```

For an interactive smoke test, copy or symlink `plugin/kicad-autoflow` to the KiCad
10 plugin directory, enable the IPC API in **Preferences > Plugins**, and restart the
PCB Editor. On Linux the default destination is commonly:

```text
~/.local/share/KiCad/10.0/plugins/kicad-autoflow
```

Build the executable bundle with `./scripts/build-plugin.sh`. Keep tests small and
deterministic. Add regression fixtures for every routing bug, but do not commit customer
boards, native build artifacts, or generated manufacturing outputs.

## Definition of done for board-changing features

- Unit tests cover normal, boundary, and no-solution cases.
- A dry-run result explains created, changed, skipped, and unrouted items.
- A failed operation drops its KiCad commit.
- Locked objects and explicit keepouts remain unchanged.
- The resulting board passes the relevant KiCad connectivity checks and DRC, or the
  remaining violations are returned to the user as diagnostics.
- Documentation states supported board assumptions and known limitations.
