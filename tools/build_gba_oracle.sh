#!/usr/bin/env bash
set -euo pipefail
DIR="$(cd "$(dirname "$0")" && pwd)"
clang -O2 -I/opt/homebrew/Cellar/mgba/0.10.5_2/include -L/opt/homebrew/Cellar/mgba/0.10.5_2/lib -Wl,-rpath,/opt/homebrew/Cellar/mgba/0.10.5_2/lib -lmgba "$DIR/gba_oracle.c" -o "$DIR/gba_oracle.bin"
cat > "$DIR/gba_oracle" <<'EOF'
#!/usr/bin/env bash
exec env DYLD_LIBRARY_PATH="/opt/homebrew/opt/ffmpeg@8/lib${DYLD_LIBRARY_PATH:+:$DYLD_LIBRARY_PATH}" "$(cd "$(dirname "$0")" && pwd)/gba_oracle.bin" "$@"
EOF
chmod +x "$DIR/gba_oracle"
