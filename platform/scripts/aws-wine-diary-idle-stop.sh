#!/usr/bin/env bash
# aws-wine-diary-idle-stop.sh (#5123 R3) — runs ON the AWS diary box on a 1-minute systemd timer. The
# box stops itself when the diary has been idle, so a forgotten box never bills overnight. It calls
# `shutdown`, NOT `aws ec2 stop-instances`: the instance's shutdown behavior is the EC2 default "stop"
# (terraform does not set it to terminate), so the box needs no EC2 right of its own. Library's live
# diary is a different host and is never touched.
#
# Idle = no diary request for WD_IDLE_MIN minutes (default 30), read from the diary's journald. A hard
# uptime cap WD_MAX_MIN (default 240) is the backstop, so the box always stops even under odd activity.
#
# `--decide <last_req_epoch> <now_epoch> <boot_epoch>` prints "STOP <why>" or "STAY <why>" and makes NO
# system change — the seam the hermetic test drives (no box, no shutdown).
set -uo pipefail
IDLE_MIN="${WD_IDLE_MIN:-30}"
MAX_MIN="${WD_MAX_MIN:-240}"

decide() { # last_req now boot -> prints STOP/STAY + why
  local last="$1" now="$2" boot="$3"
  local idle_min=$(( (now - last) / 60 ))
  local up_min=$(( (now - boot) / 60 ))
  if [ "$up_min" -ge "$MAX_MIN" ]; then echo "STOP uptime ${up_min}m >= cap ${MAX_MIN}m"; return 0; fi
  if [ "$idle_min" -ge "$IDLE_MIN" ]; then echo "STOP idle ${idle_min}m >= limit ${IDLE_MIN}m"; return 0; fi
  echo "STAY idle ${idle_min}m < ${IDLE_MIN}m, uptime ${up_min}m < ${MAX_MIN}m"; return 0
}

if [ "${1:-}" = "--decide" ]; then
  [ $# -eq 4 ] || { echo "usage: $0 --decide <last_req_epoch> <now_epoch> <boot_epoch>" >&2; exit 2; }
  decide "$2" "$3" "$4"; exit 0
fi

now=$(date +%s)
boot=$(date -d "$(uptime -s)" +%s 2>/dev/null || echo "$now")
# the diary logs one line per request; the newest journald entry's time is the last activity. If
# journald cannot say, fall back to boot, so only the uptime cap applies — never a false "idle" stop.
last=$(journalctl -u wine-diary-api -n 1 -o short-unix --no-pager 2>/dev/null | awk 'END{print int($1)}')
[ -n "$last" ] && [ "$last" -gt 0 ] 2>/dev/null || last="$boot"
verdict=$(decide "$last" "$now" "$boot")
echo "idle-stop: $verdict"
case "$verdict" in
  STOP*) echo "idle-stop: stopping the box now"; sudo shutdown -h now "wine-diary-aws idle-stop" ;;
esac
