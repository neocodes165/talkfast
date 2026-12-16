#!/usr/bin/env bash
# Performance measurements of the app (PLAN.md, section 7). The app must be logged in
# (keyring and cache present), e.g. against the dev server filled by seed-dev-load.py.
# Usage:
#   measure-app.sh startup          median of RUNS starts (default 10) up to the room list
#   measure-app.sh idle [token]     PSS and CPU after SETTLE s (default 300) over CPU_WINDOW
#                                   s (default 60); with a token that room is open
#   measure-app.sh scroll <token>   frame times while scrolling the room upwards
# Extra environment for the app passes through, e.g. GSK_RENDERER=cairo.
set -euo pipefail

root="$(cd "$(dirname "$0")/.." && pwd)"
bin="${BIN:-$root/target/release/talkfast}"
runs="${RUNS:-10}"
app_id="${APP_ID:-org.example.TalkFast}"

# A running instance would receive the start as "activate" and the new process would
# exit at once without measuring.
if gdbus introspect --session --dest "$app_id" --object-path / >/dev/null 2>&1; then
    echo "TalkFast läuft bereits ($app_id). Bitte zuerst beenden." >&2
    exit 1
fi

median() {
    sort -n | awk '{v[NR]=$1} END {if (NR==0) {print "-"; exit} m=(NR%2)?v[(NR+1)/2]:(v[NR/2]+v[NR/2+1])/2; print m}'
}

startup() {
    local out t0
    # Global so that the EXIT trap still sees it after the function returned.
    dir="$(mktemp -d)"
    trap 'rm -rf "$dir"' EXIT
    for i in $(seq "$runs"); do
        t0=$(date +%s%N)
        out=$(TALKFAST_MEASURE=startup timeout 30 "$bin" 2>/dev/null) || true
        if grep -q '^logged_in=false' <<<"$out"; then
            echo "Nicht angemeldet: zuerst in der App anmelden." >&2
            exit 1
        fi
        if grep -q '^error=' <<<"$out"; then
            echo "Lauf $i: $(sed -n 's/^error=//p' <<<"$out")" >&2
            exit 1
        fi
        if ! grep -q '^rooms_frame_epoch_ns=' <<<"$out"; then
            echo "Lauf $i: keine Raumliste innerhalb von 30 s (leeres Konto oder Fenster nicht sichtbar?)" >&2
            exit 1
        fi
        {
            echo "$out"
            for frame in first_frame rooms_frame; do
                echo "exec_to_${frame}_ms=$(( ($(sed -n "s/^${frame}_epoch_ns=//p" <<<"$out") - t0) / 1000000 ))"
            done
        } > "$dir/run$i"
    done
    echo "runs=$runs GSK_RENDERER=${GSK_RENDERER:-default} rooms=$(sed -n 's/^rooms=//p' "$dir/run1")"
    for key in exec_to_first_frame_ms exec_to_rooms_frame_ms first_frame_ms rooms_frame_ms rooms_frame_cpu_ms; do
        printf '  %-24s median=%s\n' "$key" "$(cat "$dir"/run* | sed -n "s/^$key=//p" | median)"
    done
}

# PSS instead of RSS: RSS counts shared GPU driver mappings in full.
idle() {
    local room="${1:-}" settle="${SETTLE:-300}" window="${CPU_WINDOW:-60}" hz pid t0 t1
    hz=$(getconf CLK_TCK)
    for renderer in ${RENDERERS:-default cairo}; do
        if [ "$renderer" = default ]; then
            "$bin" >/dev/null 2>&1 &
        else
            GSK_RENDERER="$renderer" "$bin" >/dev/null 2>&1 &
        fi
        pid=$!
        sleep 1
        if ! kill -0 "$pid" 2>/dev/null; then
            echo "TalkFast hat sich sofort beendet (renderer=$renderer)." >&2
            exit 1
        fi
        if [ -n "$room" ]; then
            sleep 5
            gdbus call --session --dest "$app_id" --object-path "/${app_id//.//}" \
                --method org.gtk.Actions.Activate open-room "[<'$room'>]" '{}' >/dev/null
        fi
        sleep "$settle"
        t0=$(awk '{print $14+$15}' "/proc/$pid/stat")
        sleep "$window"
        t1=$(awk '{print $14+$15}' "/proc/$pid/stat")
        printf 'renderer=%-7s pss_mb=%s rss_mb=%s idle_cpu_percent=%s threads=%s\n' "$renderer" \
            "$(awk '/^Pss:/ {printf "%.1f", $2/1024}' "/proc/$pid/smaps_rollup")" \
            "$(awk '/^Rss:/ {printf "%.1f", $2/1024}' "/proc/$pid/smaps_rollup")" \
            "$(awk -v d=$((t1 - t0)) -v hz="$hz" -v w="$window" 'BEGIN {printf "%.2f", d * 100 / hz / w}')" \
            "$(ls "/proc/$pid/task" | wc -l)"
        kill "$pid"
        wait "$pid" 2>/dev/null || true
    done
}

scroll() {
    local room="${1:?Raum-Token angeben}"
    TALKFAST_MEASURE=scroll TALKFAST_MEASURE_ROOM="$room" \
        TALKFAST_MEASURE_SECONDS="${SECONDS_TO_SCROLL:-30}" timeout 120 "$bin" 2>/dev/null |
        grep -E '^(frames|frame_ms|janky|messages_loaded|logged_in)'
}

mode="${1:-}"
shift || true
case "$mode" in
    startup) startup ;;
    idle) idle "$@" ;;
    scroll) scroll "$@" ;;
    *)
        sed -n '2,10p' "$0" | sed 's/^# \{0,1\}//'
        exit 1
        ;;
esac
