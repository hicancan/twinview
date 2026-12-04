#!/usr/bin/env bash
set -euo pipefail
if [[ $# -ne 5 ]]; then
  echo 'usage: solar-compare.sh BASE_BIN CANDIDATE_BIN PACK CAMERA OUTPUT_DIR' >&2
  exit 2
fi
base=$(realpath "$1")
candidate=$(realpath "$2")
data=$(realpath "$3")
camera=$(realpath "$4")
out=$(realpath -m "$5")
for path in "$base" "$candidate"; do test -x "$path"; done
for path in "$data/manifest.json" "$data/twin.pack" "$camera"; do test -f "$path"; done
mkdir -p -- "$out"
sha256sum "$base" "$candidate" "$data/manifest.json" "$data/twin.pack" "$camera" >"$out/source.sha256"
for variant in base candidate; do
  binary=${!variant}
  for preset in morning twilight night; do
    case "$preset" in
      morning) instant=2026-06-21T09:00:00+08:00 ;;
      twilight) instant=2026-12-21T17:00:00+08:00 ;;
      night) instant=2026-06-22T00:00:00+08:00 ;;
    esac
    "$binary" --data "$data" --camera "$camera" --time "$instant" \
      --out "$out/$variant-$preset.png" >"$out/$variant-$preset.json"
  done
  command=("$binary" --data "$data" --bench --time 2026-06-21T09:00:00+08:00 --width 960 --height 540)
  if [[ -x /usr/bin/time ]]; then
    /usr/bin/time -f 'peak_rss_kib=%M' -o "$out/$variant-rss.txt" "${command[@]}" >"$out/$variant-timing.json"
  else
    "${command[@]}" >"$out/$variant-timing.json"
  fi
done
