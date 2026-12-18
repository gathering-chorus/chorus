#!/usr/bin/env bash
# aws-wine-diary-idle-stop.sh (#5123 R3) — the AWS box stops itself when nobody uses it.
#   decide <idle-min> <uptime-min>   PURE: prints stop|stay and why (tested without a box)
#   run                              ON THE BOX, every minute from a systemd timer (installed by
#                                    `install`): measures idle and uptime, and on `stop` calls
#                                    `shutdown -h now` — the instance's default shutdown behavior is stop
#                                    (not terminate), so the box needs no EC2 right of its own.
#   install                          ON THE BOX: writes the service + timer units and enables the timer.
# Idle = minutes since the diary last served a request (the newest line in wine-diary-api's journal).
# Limits: WD_IDLE_MIN (default 30), WD_MAX_MIN (default 240, a hard cap however busy).
# Library's /wine-diary/ never runs this; it is the AWS box's only.
set -uo pipefail
IDLE_MAX="${WD_IDLE_MIN:-30}"; UP_MAX="${WD_MAX_MIN:-240}"

decide() {
  local idle="$1" up="$2"
  # each measurement on its own: an empty one must not hide behind the other's digits
  for n in "$idle" "$up"; do
    case "$n" in ""|*[!0-9]*) echo "stay: cannot read idle '$idle' or uptime '$up' (never stops on a guess)"; return 0;; esac
  done
  if [ "$up" -ge "$UP_MAX" ]; then echo "stop: up ${up} min, at the ${UP_MAX}-min cap"
  elif [ "$idle" -ge "$IDLE_MAX" ]; then echo "stop: idle ${idle} min (limit ${IDLE_MAX})"
  else echo "stay: idle ${idle} of ${IDLE_MAX} min, up ${up} of ${UP_MAX} min"; fi
}

case "${1:-}" in
  decide) decide "${2:-}" "${3:-}" ;;
  run)
    now=$(date +%s)
    boot=$(awk '{print int($1)}' /proc/uptime 2>/dev/null)
    # idle = no DIARY request (Silas 17:53): the newest request line the diary logged (it names the
    # HTTP method), never CPU, SSH or the tunnel's own keep-alives
    last=$(journalctl -u wine-diary-api -o short-unix --no-pager -g '(GET|POST|PUT|PATCH|DELETE) /' 2>/dev/null | tail -1 | awk '{print int($1)}')
    # no request since boot: idle counts from boot
    [ -n "$last" ] && [ "$last" -gt 0 ] || last=$(( now - ${boot:-0} ))
    v=$(decide $(( (now - last) / 60 )) $(( ${boot:-x} / 60 )))
    logger -t wine-diary-idle-stop "$v"
    case "$v" in stop:*) /usr/sbin/shutdown -h now "wine-diary idle stop: $v" ;; esac
    ;;
  install)
    cat > /etc/systemd/system/wine-diary-idle-stop.service <<UNIT
[Unit]
Description=wine-diary idle stop check (#5123 R3)
[Service]
Type=oneshot
Environment=WD_IDLE_MIN=${IDLE_MAX} WD_MAX_MIN=${UP_MAX}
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
  *) echo "usage: $0 decide <idle-min> <uptime-min> | run | install"; exit 2 ;;
esac
