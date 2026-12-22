#!/usr/bin/env bash
# Synthetic end-to-end benchmark for Mailroom.
#
# Usage: scripts/bench.sh [FILES] [BIN]
#   FILES  number of files to create (default 6000)
#   BIN    mailroom binary to run (default target/release/mailroom, .exe on Windows)
#
# Creates a temporary Downloads folder with FILES random files spread over
# 24 months, then times `check`, `sort --yes`, `runs` and `undo`. Everything
# runs in a temp folder and is removed afterwards. The numbers printed are
# real wall-clock times measured with `date +%s%N`.
set -euo pipefail

FILES="${1:-6000}"
ROOT="$(cd "$(dirname "$0")/.." && pwd)"
if [ -z "${2:-}" ]; then
  if [ -f "$ROOT/target/release/mailroom.exe" ]; then
    BIN="$ROOT/target/release/mailroom.exe"
  else
    BIN="$ROOT/target/release/mailroom"
  fi
else
  BIN="$2"
fi
[ -x "$BIN" ] || { echo "mailroom binary not found: $BIN (run cargo build --release first)" >&2; exit 1; }

WORK="${TMPDIR:-/tmp}/mailroom-bench-$$"
DIR="$WORK/Downloads"
export MAILROOM_HOME="$WORK/state"
export NO_COLOR=1
mkdir -p "$DIR"
trap 'rm -rf "$WORK"' EXIT

blob="$WORK/blob.bin"
head -c 524288 /dev/urandom > "$blob"
exts=(pdf docx xlsx txt jpg png mp4 mp3 zip exe tmp bin)
count=${#exts[@]}
total_bytes=0
per_month=$(( (FILES + 23) / 24 ))
i=0
for slot in $(seq 0 23); do
  year=$(( 2025 + slot / 12 ))
  month=$(( 1 + slot % 12 ))
  stamp="$(printf '%04d-%02d-15 12:00:00 UTC' "$year" "$month")"
  batch=()
  for _ in $(seq 1 "$per_month"); do
    [ "$i" -ge "$FILES" ] && break
    i=$(( i + 1 ))
    ext="${exts[$((i % count))]}"
    size=$(( 4096 + (i * 7919) % 520000 ))
    file="$DIR/file-$i.$ext"
    head -c "$size" "$blob" > "$file"
    batch+=("$file")
    total_bytes=$(( total_bytes + size ))
  done
  if [ "${#batch[@]}" -gt 0 ]; then
    touch -d "$stamp" "${batch[@]}"
  fi
done

cat > "$DIR/mailroom.rules" <<'RULES'
*.pdf -> Documents/PDFs/{year}
*.docx -> Documents/Text/{year}
*.xlsx -> Documents/Spreadsheets/{year}
*.txt -> Documents/Text/{year}
*.jpg,*.png -> Pictures/{year}/{month}
*.mp4 -> Videos/{year}/{month}
*.mp3 -> Music/{year}
*.zip -> Archives/{year}
*.exe -> Installers/{year}
*.tmp,*.crdownload,*.part -> quarantine
RULES

now_ns() { date +%s%N; }
field() { grep -m1 "\"$2\"" "$1" | tr -dc '0-9'; }

echo "Mailroom benchmark: $FILES files, $(( total_bytes / 1024 / 1024 )) MiB, 24 destination months"
echo "Binary: $BIN"
t0=$(now_ns)
"$BIN" check --folder "$DIR" --json > "$WORK/check.json"
t_check=$(( ($(now_ns) - t0) / 1000000 ))
t0=$(now_ns)
"$BIN" sort --yes --folder "$DIR" --json > "$WORK/sort.json"
t_sort=$(( ($(now_ns) - t0) / 1000000 ))
t0=$(now_ns)
"$BIN" runs --json > "$WORK/runs.json"
t_runs=$(( ($(now_ns) - t0) / 1000000 ))
t0=$(now_ns)
"$BIN" undo --json > "$WORK/undo.json"
t_undo=$(( ($(now_ns) - t0) / 1000000 ))

echo "check (scan + plan) : ${t_check} ms  -> $(field "$WORK/check.json" files_to_move) files planned, $(field "$WORK/check.json" bytes_to_move) bytes"
echo "sort --yes (moves)  : ${t_sort} ms  -> $(field "$WORK/sort.json" files_moved) moved, $(field "$WORK/sort.json" quarantined) quarantined"
echo "runs (list history) : ${t_runs} ms"
echo "undo (moves back)   : ${t_undo} ms  -> $(field "$WORK/undo.json" restored) restored, completed=$(grep -m1 '"completed"' "$WORK/undo.json" | tr -dc 'a-z' | sed 's/^completed//')"
