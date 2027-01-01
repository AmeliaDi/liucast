#!/usr/bin/env bash
set -euo pipefail

if [[ $# != 5 || ( $1 != injected && $1 != observe ) ]]; then
    echo 'Usage: bash gpu-recovery-evidence.sh injected|observe LIUCAST PRIMARY SPARE NEW_EVIDENCE_DIR' >&2
    exit 2
fi

mode=$1
liucast=$2
primary=$3
spare=$4
evidence=$5
for program in "$liucast" timeout tee ffmpeg ffprobe awk stat readlink; do
    command -v -- "$program" >/dev/null || { printf 'Missing executable: %s\n' "$program" >&2; exit 2; }
done

render_device() {
    local node=$1 numbers major minor entry
    [[ -c $node ]] || return 1
    numbers=$(stat -Lc '%t:%T' -- "$node") || return 1
    [[ $numbers =~ ^([[:xdigit:]]+):([[:xdigit:]]+)$ ]] || return 1
    major=$((16#${BASH_REMATCH[1]}))
    minor=$((16#${BASH_REMATCH[2]}))
    entry=$(readlink -e -- "/sys/dev/char/$major:$minor") || return 1
    [[ ${entry##*/} =~ ^renderD[0-9]+$ && -L $entry/device ]] || return 1
    readlink -e -- "$entry/device"
}

devices=()
for node in "$primary" "$spare"; do
    if ! device=$(render_device "$node"); then
        printf 'Cannot identify the DRM render device for %s\n' "$node" >&2
        exit 2
    fi
    devices+=("$device")
done
if [[ ${devices[0]} == "${devices[1]}" ]]; then
    echo 'Primary and spare must resolve to different devices in sysfs.' >&2
    exit 2
fi
mkdir -- "$evidence"
printf 'primary\t%s\t%s\nspare\t%s\t%s\n' \
    "$primary" "${devices[0]}" "$spare" "${devices[1]}" > "$evidence/devices.tsv"
recording=$evidence/recovery.mkv
probe=(gpu-recovery-test "$primary" "$spare" "$recording")
deadline=30s
if [[ $mode == observe ]]; then
    probe+=(--observe-device-error-ms 90000)
    deadline=100s
fi

if ! timeout --kill-after=10s "$deadline" "$liucast" "${probe[@]}" 2>&1 | tee -- "$evidence/encoder.log"; then
    printf 'GPU probe failed or timed out; see %s\n' "$evidence/encoder.log" >&2
    exit 1
fi
ffmpeg -nostdin -v error -xerror -i "$recording" -fps_mode passthrough -f null -
ffprobe -v error -select_streams v:0 -show_entries stream=time_base -of csv=p=0 "$recording" > "$evidence/video-time-base.txt"
if [[ $(<"$evidence/video-time-base.txt") != 1/1000 ]]; then
    echo 'Expected millisecond video time base in recovery MKV.' >&2
    exit 1
fi
ffprobe -v error -select_streams v:0 -show_entries packet=pts,flags -of csv=p=0 "$recording" > "$evidence/video-packets.csv"
awk -F, '{ print $1 }' "$evidence/video-packets.csv" > "$evidence/video-pts.txt"
awk -F, '
     NR == FNR {
           if ($0 ~ /^gpu-recovery-test: fallback IDR pts_ms=[0-9]+$/) {
               sub(/^.*=/, ""); idr = $0; markers++
           }
           next
     }
     $1 ~ /^-?[0-9]+$/ && (!n || $1 > prev) {
           if (markers == 1 && $1 == idr && $2 ~ /^K/ && n > 0) recovered = n + 1
           prev = $1; n++; next
     }
     { bad = 1; exit }
     END { if (bad || !recovered || recovered >= n) {
               print "Expected strictly increasing PTS with the fallback IDR between video packets" > "/dev/stderr"; exit 1
           }
           printf "Decoded %d video packets; fallback keyframe at %s ms, followed by %d packets\n", n, idr, n - recovered }' \
    "$evidence/encoder.log" "$evidence/video-packets.csv"
if [[ $mode == observe ]]; then
    echo 'Correlate encoder.log with approved lab device-loss evidence before claiming physical recovery.'
fi
