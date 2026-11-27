#!/usr/bin/env bash
# Package Buu's Fury extracted assets into a stored (-0) Android OBB archive
# mirroring dx-rust/tools/release/make_obb.sh (zero decompression overhead, zero storage permissions).
#
# Usage: bash tools/release/make_obb.sh [assets_dir] [output_obb]
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/../.." && pwd)"
SRC="${1:-$ROOT/assets}"
OUT="${2:-$ROOT/dist/main.100.com.buusfury.remaster.obb}"
mkdir -p "$(dirname "$OUT")"
rm -f "$OUT"
(
    cd "$SRC"
    zip -0 -r "$OUT" \
        audio content fonts hud minigame portraits scripts sprites techniques text ui \
        title_intro.indexed title_palette.bgr555
)
ls -lh "$OUT"
