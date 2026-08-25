# KiCad Autoflow

KiCad Autoflow is a Rust-based KiCad PCB Editor extension for assisted trace routing
and ground treatment. It runs as a native executable plugin and communicates with
KiCad through the official language-neutral IPC API.

## Current status

The repository contains a valid executable-plugin skeleton and a read-only
**Analyze board** action. The Rust binary connects to the open board and reports object
counts; it intentionally does not modify the board yet. Automatic routing, GND zone
creation, and stitching-via placement are tracked as staged work in
[`docs/architecture.md`](docs/architecture.md).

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
