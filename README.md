# KiCad Autoflow

KiCad Autoflow is a Rust-based KiCad PCB Editor extension for assisted trace routing
and ground treatment. It runs as a native executable plugin and communicates with
KiCad through the official language-neutral IPC API.

## Current status

The repository contains a read-only **Analyze board** action and an initial
**Route supported nets** action. The planner deterministically proposes single-layer routing
trees for nets whose pads share a copper layer, stages them inside a KiCad commit, runs KiCad DRC against a temporary copy, drops
the validation commit, and applies an accepted proposal as one Undo step. It never saves the
open board. Multi-pad routing, vias, GND zone creation, and stitching-via placement remain
staged work in
[`docs/architecture.md`](docs/architecture.md).

The KiCad 10 preflight currently reads enabled copper layers, nets and effective net-class
defaults, footprints, pads, tracks, arc tracks, vias, zones, and board graphics. Pad copper
geometry comes from KiCad's polygon calculation rather than from footprint-relative pad
coordinates. Routing stays blocked when required geometry is incomplete. In particular,
KiCad 10 IPC does not expose complete board/custom design rules, and `kicad-ipc-rs` 0.5.1
does not expose full zone/rule-area geometry through its public read model. These limitations
are reported explicitly rather than treated as safe defaults.

The DRC baseline uses the `kicad-cli` binary resolved by the running KiCad instance. Zones
are refilled only in the temporary copy, and JSON results retain regular violations,
unconnected items, schematic-parity findings, exclusions, and ignored checks. A clean DRC
baseline does not by itself make an incomplete routing snapshot safe to modify.

## Requirements

- KiCad 10.0.1 or newer
- Rust 1.85 or newer when building from source
- IPC API enabled in KiCad under **Preferences > Plugins**

The IPC adapter uses `kicad-ipc-rs` 0.5.1, whose generated protocol bindings target
KiCad 10.0.1. Routing and geometry code remains in this repository's dependency-free
library layer.

## Development

Run formatting, tests, and linting without a KiCad installation:

```bash
cargo fmt --all --check
cargo test
cargo clippy --all-targets -- -D warnings
```

Build the native executable into the plugin directory:

```bash
./scripts/build-plugin.sh
```

Then copy or symlink [`plugin/kicad-autoflow`](plugin/kicad-autoflow) into the KiCad 10
IPC plugin directory. On Linux this is normally:

```text
~/.local/share/KiCad/10.0/plugins/kicad-autoflow
```

Restart PCB Editor and run **KiCad Autoflow: Analyze board** from the plugin toolbar or
action list. KiCad supplies the executable with `KICAD_API_SOCKET` and
`KICAD_API_TOKEN`; the Rust client reads both automatically. KiCad 10.0.1 and newer
show the process output in the warning/message area at the lower right of PCB Editor.
