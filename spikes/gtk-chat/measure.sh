#!/usr/bin/env bash
# M0 measurements for the GTK spike. Usage:
#   measure.sh startup [app args...]   median of RUNS startup runs (default 10)
#   measure.sh idle [app args...]      PSS and CPU after SETTLE seconds, per GSK renderer
#   measure.sh scroll [app args...]    frame statistics while auto-scrolling
# Extra environment for the app can be passed as usual, e.g. GSK_RENDERER=cairo measure.sh startup
set -euo pipefail

root="$(cd "$(dirname "$0")/../.." && pwd)"
bin="${BIN:-$root/target/release/spike-gtk-chat}"
runs="${RUNS:-10}"

median() {
    sort -n | awk '{v[NR]=$1} END {if (NR==0) {print "-"; exit} m=(NR%2)?v[(NR+1)/2]:(v[NR/2]+v[NR/2+1])/2; print m}'
}

startup() {
    local out t0 dir
    dir="$(mktemp -d)"
    for i in $(seq "$runs"); do
        t0=$(date +%s%N)
        out=$(timeout 30 "$bin" --measure-startup "$@" 2>/dev/null)
        echo "$out" > "$dir/run$i"
        echo "exec_to_first_frame_ms=$(( ($(sed -n 's/^first_frame_epoch_ns=//p' <<<"$out") - t0) / 1000000 ))" >> "$dir/run$i"
    done
    echo "runs=$runs args=$* GSK_RENDERER=${GSK_RENDERER:-default}"
    for key in exec_to_first_frame_ms gtk_init_ms adw_init_ms startup_ms built_ms map_ms first_frame_ms first_frame_cpu_ms first_frame_rows_created; do
        printf '  %-24s median=%s\n' "$key" "$(cat "$dir"/run* | sed -n "s/^$key=//p" | median)"
    done
    rm -r "$dir"
}

# PSS instead of RSS: RSS counts shared GPU driver mappings in full.
idle() {
    local settle="${SETTLE:-10}" window="${CPU_WINDOW:-30}" hz pid t0 t1
    hz=$(getconf CLK_TCK)
    for renderer in ${RENDERERS:-ngl vulkan cairo}; do
        GSK_RENDERER="$renderer" "$bin" "$@" >/dev/null 2>&1 &
        pid=$!
        sleep "$settle"
        t0=$(awk '{print $14+$15}' "/proc/$pid/stat")
        sleep "$window"
        t1=$(awk '{print $14+$15}' "/proc/$pid/stat")
        printf 'renderer=%-7s pss_mb=%s rss_mb=%s idle_cpu_percent=%s\n' "$renderer" \
            "$(awk '/^Pss:/ {printf "%.1f", $2/1024}' "/proc/$pid/smaps_rollup")" \
            "$(awk '/^Rss:/ {printf "%.1f", $2/1024}' "/proc/$pid/smaps_rollup")" \
            "$(awk -v d=$((t1 - t0)) -v hz="$hz" -v w="$window" 'BEGIN {printf "%.2f", d * 100 / hz / w}')"
        kill "$pid"
        wait "$pid" 2>/dev/null || true
    done
}

scroll() {
    timeout 60 "$bin" --autoscroll "$@" 2>/dev/null | grep -E '^(frames|frame_ms|janky|history_loaded|autoscroll_rows)'
}

mode="${1:-}"
shift || true
case "$mode" in
    startup) startup "$@" ;;
    idle) idle "$@" ;;
    scroll) scroll "$@" ;;
    *) echo "Aufruf: $0 startup|idle|scroll [App-Optionen]" >&2; exit 2 ;;
esac
