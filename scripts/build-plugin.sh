#!/usr/bin/env bash
set -euo pipefail

repo_dir=$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)
plugin_dir="$repo_dir/plugin/kicad-autoflow"

cargo build --manifest-path "$repo_dir/Cargo.toml" --release
cp "$repo_dir/target/release/kicad-autoflow" "$plugin_dir/kicad-autoflow"
cp "$repo_dir/target/release/kicad-autoflow" "$plugin_dir/kicad-autoflow-apply"
chmod +x "$plugin_dir/kicad-autoflow"
chmod +x "$plugin_dir/kicad-autoflow-apply"

echo "Built executable plugin at $plugin_dir/kicad-autoflow"
