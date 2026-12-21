#!/usr/bin/env bash
# aws-wine-diary-idle-stop.sh (#5123 R3) — the AWS box stops itself when nobody uses it.
#   decide <idle-min> <uptime-min> [deploy-min]   PURE: prints stop|stay and why (tested without a box)
#   run                              ON THE BOX, every minute from a systemd timer (installed by
#                                    `install`): measures idle and uptime, and on `stop` calls
#                                    `shutdown -h now` — the instance's default shutdown behavior is stop
#                                    (not terminate), so the box needs no EC2 right of its own.
#   install                          ON THE BOX: writes the service + timer units and enables the timer.
# Idle = minutes since the diary last served a request (the newest line in wine-diary-api's journal).
# Limits: WD_IDLE_MIN (default 30), WD_MAX_MIN (default 240, a hard cap however busy).
# Library's /wine-diary/ never runs this; it is the AWS box's only.
set -uo pipefail
IDLE_MAX="${WD_IDLE_MIN:-30}"; UP_MAX="${WD_MAX_MIN:-240}"; DEPLOY_MAX="${WD_DEPLOY_MAX_MIN:-60}"

decide() {
  local idle="$1" up="$2" deploying="${3:-}"
  # each measurement on its own: an empty one must not hide behind the other's digits
  for n in "$idle" "$up"; do
    case "$n" in ""|*[!0-9]*) echo "stay: cannot read idle '$idle' or uptime '$up' (never stops on a guess)"; return 0;; esac
  done
  # #5143: a start or deploy in progress is not idle (a 30+ min deploy step read as idle and the box
  # stopped under it). The mark is honoured for DEPLOY_MAX minutes (default 60, longer than any start
  # or full deploy), so a deploy that died without clearing it holds the box at most that long.
  if [ "$up" -ge "$UP_MAX" ]; then echo "stop: up ${up} min, at the ${UP_MAX}-min cap"
  elif [ -n "$deploying" ] && [ "$deploying" -lt "$DEPLOY_MAX" ] 2>/dev/null; then echo "stay: a start or deploy is running (${deploying} min)"
  elif [ "$idle" -ge "$IDLE_MAX" ]; then echo "stop: idle ${idle} min (limit ${IDLE_MAX})"
  else echo "stay: idle ${idle} of ${IDLE_MAX} min, up ${up} of ${UP_MAX} min"; fi
}

case "${1:-}" in
  decide) decide "${2:-}" "${3:-}" "${4:-}" ;;
  run)
    now=$(date +%s)
    boot=$(awk '{print int($1)}' /proc/uptime 2>/dev/null)
    # idle = no DIARY request (Silas 17:53): the newest request line the diary logged (it names the
    # HTTP method), never CPU, SSH or the tunnel's own keep-alives
    # #5143: -b, THIS boot only. Without it a box started hours after its last use read the previous
    # boot's last request, counted hours of idle, and stopped itself minutes after the start.
    last=$(journalctl -b -u wine-diary-api -o short-unix --no-pager -g '(GET|POST|PUT|PATCH|DELETE) /' 2>/dev/null | tail -1 | awk '{print int($1)}')
    # no request since boot: idle counts from boot
    [ -n "$last" ] && [ "$last" -gt 0 ] || last=$(( now - ${boot:-0} ))
    mark="${WD_DEPLOY_MARK:-/run/wine-diary-deploying}"   # /run is cleared at boot
    dep=; [ -f "$mark" ] && dep=$(( (now - $(stat -c %Y "$mark" 2>/dev/null || echo "$now")) / 60 ))
    v=$(decide $(( (now - last) / 60 )) $(( ${boot:-x} / 60 )) "$dep")
    logger -t wine-diary-idle-stop "$v"
    case "$v" in stop:*) /usr/sbin/shutdown -h now "wine-diary idle stop: $v" ;; esac
    ;;
  install)
    cat > /etc/systemd/system/wine-diary-idle-stop.service <<UNIT
[Unit]
Description=wine-diary idle stop check (#5123 R3)
[Service]
Type=oneshot
Environment=WD_IDLE_MIN=${IDLE_MAX} WD_MAX_MIN=${UP_MAX} WD_DEPLOY_MAX_MIN=${DEPLOY_MAX}
ExecStart=/bin/bash /opt/wine-diary/idle-stop.sh run
UNIT
    cat > /etc/systemd/system/wine-diary-idle-stop.timer <<UNIT
[Unit]
Description=wine-diary idle stop, every minute (#5123 R3)
[Timer]
OnBootSec=5min
OnUnitActiveSec=1min
[Install]
WantedBy=timers.target
UNIT
    systemctl daemon-reload && systemctl enable --now wine-diary-idle-stop.timer
    ;;
  *) echo "usage: $0 decide <idle-min> <uptime-min> [deploy-min] | run | install"; exit 2 ;;
esac
