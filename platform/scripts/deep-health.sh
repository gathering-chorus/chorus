#!/usr/bin/env bash
# deep-health.sh — subprocess liveness, not wrapper alive (#2228)
# Runs on 5-min cron. Alerts via nudge --force on failure.
# #4446 — each run logs service.started, then service.stopped or service.failed (com.chorus.deep-health).
. "$(dirname "${BASH_SOURCE[0]}")/lib/service-lifecycle.sh"
service_lifecycle_job com.chorus.deep-health "$@"
set -euo pipefail

CHORUS_ROOT="${CHORUS_ROOT:-/Users/jeffbridwell/CascadeProjects/chorus}"
OPS_NUDGE="${HEALTH_OPS_NUDGE:-${CHORUS_ROOT}/platform/scripts/ops-nudge}"
CHORUS_LOG="${HEALTH_CHORUS_LOG:-${CHORUS_ROOT}/platform/scripts/chorus-log}"
ALERT_ROLE="silas"
# #4141 — the nudge recipient (ops owner) is one thing; the spine actor is
# another. Automation never signs the spine as a role (#3860): see the emit at the end.

# #4138 — a monitor that dies mid-run must say so in its own output. Three
# times this script exited under set -e with ZERO lines and the silence read as
# "not run" (#3369, the 09-04 boot-herd line, the 09-10 refused probe). The
# summary flag is set right before each terminal message; anything else that
# ends the script prints one line naming the exit and the line, and nudges ops.
_SUMMARY_PRINTED=0
_on_exit() {
  local rc=$? line="${BASH_LINENO[0]:-?}"
  [ "$_SUMMARY_PRINTED" -eq 1 ] && return 0
  echo "deep-health: DIED before summary (exit $rc near line $line) — the monitor itself is broken, not the box"
  "$OPS_NUDGE" "$ALERT_ROLE" "deep-health: DIED before summary (exit $rc near line $line)" 2>/dev/null || true
  [ "$rc" -ne 0 ] || rc=70
  exit "$rc"
}
trap _on_exit EXIT


# #2808: bash `nudge` retired in #2804/#2809. Use ops-nudge (pulse-direct).
FAILURES=()
WARNINGS=()

now=$(date +%s)

# --- 0. Alert suppression check (#2305) ---
# #4332 — overridable so a test never touches the real suppress file
SUPPRESS_FILE="${CHORUS_ALERT_SUPPRESS_FILE:-/tmp/chorus-alert-suppress}"
if [ -f "$SUPPRESS_FILE" ]; then
  expiry=$(cat "$SUPPRESS_FILE" 2>/dev/null || echo 0)
  if [ "$expiry" -gt "$now" ] 2>/dev/null; then
    remaining=$(( expiry - now ))
    _SUMMARY_PRINTED=1
    echo "deep-health: suppressed (${remaining}s remaining — planned restart)"
    exit 0
  fi
  # Expired — remove and continue normally
  rm -f "$SUPPRESS_FILE"
fi

# --- 0.5. Fuseki liveness (#2033) ---
# #3948 — retry + down-vs-unmeasurable, same as the endpoint loop.
FUSEKI_CODE="000"; fuseki_exit=0
for attempt in 1 2; do
  fuseki_exit=0; FUSEKI_CODE=$(curl -s --max-time 3 -o /dev/null -w '%{http_code}' "http://localhost:3030/$/ping" 2>/dev/null) || fuseki_exit=$?
  [ "$fuseki_exit" -eq 0 ] && [ "$FUSEKI_CODE" = "200" ] && break
  [ "$attempt" -eq 1 ] && sleep 2
done
if [ "$fuseki_exit" -ne 0 ] || [ "$FUSEKI_CODE" != "200" ]; then
  if [ "$fuseki_exit" -eq 28 ]; then
    WARNINGS+=("fuseki: UNMEASURABLE — timed out 2x at 3s — not proven down (#3753)")
  else
    FAILURES+=("fuseki: DOWN — code=${FUSEKI_CODE} exit=${fuseki_exit} after retry — ontology, SHACL, domain context broken")
  fi
fi

# --- 1. Session watcher: fswatch subprocess alive ---
if pgrep -f "fswatch.*\.jsonl" > /dev/null 2>&1; then
  : # fswatch alive
else
  FAILURES+=("session-watcher: fswatch subprocess dead — sessions not indexing")
fi

# --- 2. Hooks shim binary exists (#2020, #2032) ---
# The shim is invoked per-call by Claude Code, not a persistent daemon.
# No PID check needed — just verify the binary exists and is executable.
# #2478 — resolution via the shared lib (parity-pinned with the TS resolver)
source "$(dirname "$0")/lib/resolve-shim.sh"
SHIM_BIN="$(resolve_shim_path)"
if [ ! -x "$SHIM_BIN" ]; then
  FAILURES+=("chorus-hooks: shim binary missing or not executable")
fi

# --- 3. Log freshness: a LOADED agent that stopped writing (#4057) ---
# Was: walk every *.log on disk and warn on mtime. That made the check a
# function of the FILESYSTEM, not of what is running — 20 of 28 warnings on
# 2026-09-01 were logs belonging to agents retired months ago (werk-sync 2759h,
# posture-capture 3526h, session-health 3295h). A warning nobody can clear means
# health never goes green and never goes red. Jeff: "grey does not work for me."
#
# Now: launchctl is the source of truth. For each LOADED com.chorus.* /
# com.gathering.* agent we resolve its own StandardOutPath from its plist and
# ask whether IT went silent. A log file with no loaded agent is not a finding
# at all — it is a file to delete, and deep-health is not the deleter.
LOG_DIR="${HEALTH_LOG_DIR:-$HOME/Library/Logs/Chorus}"
HEALTH_LOG_FILE="${HEALTH_LOG_FILE:-$LOG_DIR/deep-health.log}"   # #4138 seam — a test brings its own world
mkdir -p "$(dirname "$HEALTH_LOG_FILE")" 2>/dev/null || true
HEALTH_PLIST_DIR="${HEALTH_PLIST_DIR:-$HOME/Library/LaunchAgents}"
# Test seam: a file of labels, one per line, standing in for `launchctl list`.
# Without it these checks can only be exercised against the real machine, which
# is how the old ones went years without anyone noticing they measured nothing.
HEALTH_AGENT_LIST="${HEALTH_AGENT_LIST:-}"
# Test seam: never let a fixture run clobber the live pulse artifact (#3528 —
# a test brings its own world).
HEALTH_JSON_OUT="${HEALTH_JSON_OUT:-/tmp/deep-health-latest.json}"
STALE_2H=$((now - 7200))
STALE_25H=$((now - 90000))
STALE_8D=$((now - 691200))

# Skip: stderr-only logs, own log, agents that don't use stdout, or one-shot/event-driven/retired jobs (#4719)
SKIP_LOGS="deep-health.log inject-health.log watchdog.log jeff-input-monitor.log launchagent-metrics.log chorus-bridge.stdout.log chorus-api.log chorus-hooks.stdout.log clearing-probe-stdout.log inject-watcher.log harvest-exporter.log roles-up.log mcp-config-herald.log building-pipeline.log embed-worker.log log-sync.log infra-alert.log posture-capture.log"
STDERR_LOGS="clearing-probe-stderr.log chorus-bridge.stderr.log chorus-hooks.stderr.log"
# Persistent daemons — silence is healthy when the process is alive.
# Format: "logname:launchctl_label" — check PID via launchctl, skip mtime.
LIVENESS_LOGS="chorus-bridge.log:com.chorus.clearing shim-wrapper.log:com.chorus.hooks"
# Daily jobs — 25h threshold instead of 2h
DAILY_LOGS="context-cache-daily.log fuseki-perf.log perf-baseline-nightly.log alert-notifier.log alert-runner.log rsync-backup.log lance-maintain.log"
# Weekly / multi-day jobs — 8 day threshold (#4719: security-scan-weekly)
WEEKLY_LOGS="context-cache-weekly.log disk-trend.log fuseki-compact.log alert-delivery-test.log cruft-scan.log security-scan-weekly.log"

# --- Deferred services (#3820, #4719) — off BY DECISION, not broken. -----------
deferred_reason() {  # deferred_reason <name> — echoes the reason, or nothing
  case "$1" in
    buzz-relay-http|*buzz*) echo "deferred per #3674 (Buzz-as-substrate is a chosen 'later', not now)" ;;
    *) echo "" ;;
  esac
}

# Labels currently LOADED in launchd. Empty output is itself a finding.
loaded_agent_labels() {
  if [ -n "$HEALTH_AGENT_LIST" ]; then
    awk '{print ($NF ~ /^com\./ ? $NF : $1)}' "$HEALTH_AGENT_LIST" 2>/dev/null || true
  else
    launchctl list 2>/dev/null | awk 'NR>1 {print $3}' \
      | grep -E '^com\.(chorus|gathering)\.' || true
  fi
}

# A loaded agent's own declared stdout path, read from its plist. No guessing a
# filename from the label — the plist is the only thing that knows.
# An agent's own declared cadence, in seconds. StartInterval is explicit;
# StartCalendarInterval means "on a clock" which in this stack is always daily
# or weekly, so it gets the day bound. RunAtLoad-only daemons have neither and
# fall through to the default.
#
# WHY DERIVE. The DAILY_LOGS / WEEKLY_LOGS lists below are hand-maintained, and
# the day this check started FAILING instead of warning, that gap got loud:
# tm-thin, seed-probe and the daily-* jobs are all on 12h/24h cadences and none
# of them were on the list, so a normal 11h gap read as an outage. A threshold
# that has to be remembered is a threshold that is wrong — the same defect as
# the five hand-kept package lists in the test runner. The plist already knows.
agent_interval_s() {
  local plist="$HEALTH_PLIST_DIR/$1.plist"
  [ -f "$plist" ] || return 1
  local iv
  iv=$(/usr/libexec/PlistBuddy -c "Print :StartInterval" "$plist" 2>/dev/null || true)
  if [ -n "$iv" ]; then echo "$iv"; return 0; fi
  if /usr/libexec/PlistBuddy -c "Print :StartCalendarInterval" "$plist" >/dev/null 2>&1; then
    echo 86400; return 0
  fi
  return 1
}

# Is this a PERSISTENT daemon rather than a scheduled job? KeepAlive, or no
# cadence at all, means it is meant to sit there running. For those, silence in
# a stdout log is not evidence of anything — loki, fuseki, mysql and the werk
# MCP daemons all log elsewhere or only on events. The right question is whether
# the process is alive, which launchctl answers directly.
#
# This is the same move as the cadence threshold above: LIVENESS_LOGS was a
# TWO-ENTRY hand list, and everything not on it got mtime-judged whether that
# made sense or not. The plist already says which kind of thing it is.
agent_is_persistent() {
  local plist="$HEALTH_PLIST_DIR/$1.plist"
  [ -f "$plist" ] || return 1
  local ka
  ka=$(/usr/libexec/PlistBuddy -c "Print :KeepAlive" "$plist" 2>/dev/null || true)
  if [ -n "$ka" ]; then
    [ "$ka" != "false" ] && return 0
    return 1
  fi
  /usr/libexec/PlistBuddy -c "Print :StartInterval" "$plist" >/dev/null 2>&1 && return 1
  /usr/libexec/PlistBuddy -c "Print :StartCalendarInterval" "$plist" >/dev/null 2>&1 && return 1
  return 1
}

# Is the label actually running right now? "-" in column 1 means loaded but not
# running. #3369: a missing label must never be fatal under set -e.
agent_pid() {
  if [ -n "$HEALTH_AGENT_LIST" ]; then
    awk -v l="$1" '$NF==l && NF>=3 {print $1}' "$HEALTH_AGENT_LIST" 2>/dev/null | head -1 || true
  else
    launchctl list 2>/dev/null | awk -v l="$1" '$3==l {print $1}' | head -1 || true
  fi
}

agent_exit_code() {
  if [ -n "$HEALTH_AGENT_LIST" ]; then
    awk -v l="$1" '$NF==l && NF>=3 {print $2}' "$HEALTH_AGENT_LIST" 2>/dev/null | head -1 || true
  else
    launchctl list 2>/dev/null | awk -v l="$1" '$3==l {print $2}' | head -1 || true
  fi
}

# #4879 — say what happened. launchd reports a signal death as a negative
# status and a normal exit as the job's own code. Only a signal, or a job that
# never started (126/127 exec failure, 78 EX_CONFIG), is a crash. A job that
# ran and exited non-zero "exited", and the alert carries the last line it
# wrote (data, not diagnosis): on 11-03 three jobs read "crashed" all day while
# each had finished and reported findings.
exit_failure() {
  local label="$1" ec="$2"
  if [ "$ec" -lt 0 ] 2>/dev/null; then echo "crashed: $label (signal ${ec#-})"; return; fi
  case "$ec" in 126|127|78) echo "crashed: $label (exit $ec)"; return;; esac
  local plist="$HEALTH_PLIST_DIR/$label.plist" last="" f
  for f in $(/usr/libexec/PlistBuddy -c "Print :StandardErrorPath" "$plist" 2>/dev/null) \
           $(/usr/libexec/PlistBuddy -c "Print :StandardOutPath" "$plist" 2>/dev/null); do
    [ -r "$f" ] || continue
    last=$(tail -n 20 "$f" 2>/dev/null | sed $'s/\x1b\\[[0-9;]*m//g' | tr -d '\\\000-\010\013-\037\177' | awk 'NF{l=$0} END{print l}' | cut -c1-140)
    [ -n "$last" ] && break
  done
  if [ -n "$last" ]; then echo "exited: $label (exit $ec) — $last"; else echo "exited: $label (exit $ec)"; fi
}

agent_stdout_path() {
  local plist="$HEALTH_PLIST_DIR/$1.plist"
  [ -f "$plist" ] || return 1
  /usr/libexec/PlistBuddy -c "Print :StandardOutPath" "$plist" 2>/dev/null
}

_loaded_labels=$(loaded_agent_labels)
if [ -z "$_loaded_labels" ]; then
  FAILURES+=("log-freshness: launchctl listed no com.chorus.* agents — cannot measure any log")
fi

while IFS= read -r label; do
  [ -n "$label" ] || continue

  # Skip deferred agents (#3674, #4719)
  if [ -n "$(deferred_reason "$label")" ]; then
    continue
  fi

  log=$(agent_stdout_path "$label") || {
    FAILURES+=("log-freshness: $label is loaded but its plist declares no StandardOutPath — it cannot be observed")
    continue
  }
  [ -n "$log" ] || continue
  name=$(basename "$log")

  # Skip own log and stderr-only logs
  [[ " $SKIP_LOGS " == *" $name "* ]] && continue
  [[ " $STDERR_LOGS " == *" $name "* ]] && continue

  # Event-driven: check process liveness, not log freshness
  liveness_match=""
  for entry in $LIVENESS_LOGS; do
    lname="${entry%%:*}"
    llabel="${entry##*:}"
    if [ "$name" = "$lname" ]; then
      liveness_match="$llabel"
      break
    fi
  done
  if [ -n "$liveness_match" ]; then
    # grep no-match exits 1; under set -e that killed the whole script with
    # zero output (#3369 — the 6am daily-signal-scan crash). Never let a
    # missing label be fatal.
    pid=$(launchctl list 2>/dev/null | grep "$liveness_match" | awk '{print $1}' || true)
    if [ "$pid" = "-" ] || [ -z "$pid" ]; then
      FAILURES+=("liveness: $name — process $liveness_match not running")
    fi
    continue
  fi

  # Check for crash / non-zero exit code (#4704, #4719: only when not running)
  _ec=$(agent_exit_code "$label")
  _pid=$(agent_pid "$label")
  if [ -n "$_ec" ] && [ "$_ec" != "-" ] && [ "$_ec" -ne 0 ] 2>/dev/null; then
    if [ -z "$_pid" ] || [ "$_pid" = "-" ]; then
      FAILURES+=("$(exit_failure "$label" "$_ec")")
    fi
  fi

  # Persistent daemon: ask launchd whether it is alive, not whether it spoke.
  if agent_is_persistent "$label"; then
    _p=$(agent_pid "$label")
    if [ -z "$_p" ] || [ "$_p" = "-" ]; then
      FAILURES+=("liveness: $label is loaded but not running")
    fi
    continue
  fi

  # A loaded agent whose log does not exist has never written. That is silence.
  if [ ! -f "$log" ]; then
    FAILURES+=("log-freshness: $label is loaded but $name does not exist — never wrote")
    continue
  fi

  size=$(stat -f %z "$log" 2>/dev/null || echo 0)
  mtime=$(stat -f %m "$log" 2>/dev/null || echo 0)

  # For StartInterval jobs, judge by launchd exit 0; check age only if the log has content (#4704).
  # If size is 0 and exit code was not non-zero, the job ran cleanly without emitting stdout noise.
  if [ "$size" -eq 0 ]; then
    continue
  fi

  # Threshold: the agent's own cadence first, hand lists only as override.
  # Three missed intervals is the bar (#4704).
  interval_s=$(agent_interval_s "$label" || true)
  if [[ " $WEEKLY_LOGS " == *" $name "* ]]; then
    threshold=$STALE_8D
  elif [[ " $DAILY_LOGS " == *" $name "* ]]; then
    threshold=$STALE_25H
  elif [ -n "$interval_s" ] && [ "$interval_s" -gt 0 ] 2>/dev/null; then
    threshold=$(( now - (interval_s * 3) ))
  else
    threshold=$STALE_2H
  fi

  if [ "$mtime" -lt "$threshold" ]; then
    age_h=$(( (now - mtime) / 3600 ))
    FAILURES+=("log-freshness: $name is ${age_h}h stale — $label is loaded")
  fi
done <<< "$_loaded_labels"

# --- 4. Loki reachability from Bedroom (direct LAN, no tunnel — #1988) ---
# #3714 — three states, not one. This was a single string compare with `|| true`
# swallowing ssh's result, so an unreachable/asleep Bedroom, a slow SSH, and a
# genuinely unreachable Loki all reported the SAME sentence: "Bedroom cannot
# reach Loki" — a cause the probe never measured. Verified 2026-07-30: Bedroom
# fetches /ready by that exact mDNS name in 60ms while this probe was failing.
# Exit-code-is-verdict (#3571), applied here too.
bedroom_loki=$(ssh -o ConnectTimeout=5 -o BatchMode=yes bedroom \
  "curl -sf --max-time 3 http://Jeffs-Mac-Mini-M1-3.local:3102/ready 2>/dev/null" 2>/dev/null) \
  && ssh_rc=0 || ssh_rc=$?
# #4692 — under set -e an unguarded rc 28 (curl's timeout, relayed by ssh)
# killed the run here before its summary: "DIED before summary (exit 28 near
# line 276)", six times on 10-22 while Bedroom reached Loki in 0.1 s.
if [ "$ssh_rc" -eq 28 ]; then
  WARNINGS+=("loki-bedroom-slow: Bedroom got no answer from Loki /ready within 3s (rc=28)")
elif [ "$ssh_rc" -eq 255 ]; then
  # 255 is ssh's own transport failure — says nothing about Loki.
  WARNINGS+=("loki-bedroom-unknown: ssh to bedroom failed (rc=255) — Loki reachability NOT measured")
elif [ "$ssh_rc" -ne 0 ]; then
  FAILURES+=("loki-bedroom: ssh ok, curl to Jeffs-Mac-Mini-M1-3.local:3102/ready failed (rc=$ssh_rc)")
elif [ "$bedroom_loki" != "ready" ]; then
  FAILURES+=("loki-bedroom: /ready answered '${bedroom_loki:-<empty>}', expected 'ready'")
fi

# --- 5. Session index freshness (#2270) ---
# Query actual message timestamps, not file mtime. Only alert during working hours.
INDEX_DB="$HOME/.chorus/index.db"
current_hour=$(date +%H)
if [ -f "$INDEX_DB" ] && [ "$current_hour" -ge 8 ] && [ "$current_hour" -lt 22 ]; then
  # Get newest message timestamp from the database (retry once if locked)
  last_ts=$(sqlite3 "$INDEX_DB" "SELECT timestamp FROM messages ORDER BY timestamp DESC LIMIT 1;" 2>/dev/null || echo "")
  if [ -z "$last_ts" ]; then
    sleep 2
    last_ts=$(sqlite3 "$INDEX_DB" "SELECT timestamp FROM messages ORDER BY timestamp DESC LIMIT 1;" 2>/dev/null || echo "")
  fi
  if [ -z "$last_ts" ]; then
    # DB still locked or empty — fall back to file mtime
    idx_mtime=$(stat -f %m "$INDEX_DB" 2>/dev/null || echo 0)
    idx_age=$((now - idx_mtime))
    if [ "$idx_age" -gt 7200 ]; then
      age_h=$((idx_age / 3600))
      FAILURES+=("session-index: DB locked/empty, file ${age_h}h stale. Fix: check fswatch, check lock file")
    fi
  elif [ -n "$last_ts" ]; then
    # Convert ISO timestamp to epoch
    last_epoch=$(date -j -f "%Y-%m-%dT%H:%M:%S" "${last_ts%%.*}" +%s 2>/dev/null || echo 0)
    idx_age=$((now - last_epoch))
    if [ "$idx_age" -gt 7200 ]; then
      age_h=$((idx_age / 3600))
      lockfile_status="no lock"
      [ -f "$HOME/.chorus/watcher.lock" ] && lockfile_status="LOCKED ($(( (now - $(stat -f %m "$HOME/.chorus/watcher.lock")) ))s)"
      fswatch_status="dead"
      pgrep -f "fswatch.*\.jsonl" > /dev/null 2>&1 && fswatch_status="alive"
      FAILURES+=("session-index: last indexed ${age_h}h ago (${last_ts}). fswatch: ${fswatch_status}, lockfile: ${lockfile_status}. Fix: check fswatch, check lock file, run chorus-index.sh sessions")
    fi
  else
    FAILURES+=("session-index: no messages in index.db — indexer never ran or DB corrupt")
  fi
fi

# --- 6. Cloudflare tunnel ---
if ! pgrep -f "cloudflared tunnel run" > /dev/null 2>&1; then
  FAILURES+=("cloudflare-tunnel: not running — seeds cannot arrive via SMS")
fi

# --- 7. Chorus API reachable ---
# #3948 — same treatment as the endpoint loop: retry once, record what was
# seen, and split DOWN from UNMEASURABLE. This exact check false-fired at
# 20:37 on 2026-08-20 while the API answered 200 in 3.84s under load.
api_code="000"; api_exit=0
for attempt in 1 2; do
  api_exit=0; api_code=$(curl -s --max-time 5 -o /dev/null -w "%{http_code}" http://localhost:3340/api/chorus/health 2>/dev/null) || api_exit=$?
  [ "$api_exit" -eq 0 ] && [ "$api_code" = "200" ] && break
  [ "$attempt" -eq 1 ] && sleep 2
done
if [ "$api_exit" -ne 0 ] || [ "$api_code" != "200" ]; then
  if [ "$api_exit" -eq 28 ]; then
    WARNINGS+=("chorus-api: UNMEASURABLE — timed out 2x at 5s — not proven down (#3753)")
  else
    FAILURES+=("chorus-api: DOWN — code=${api_code} exit=${api_exit} after retry — team search, seeds, and context broken")
  fi
fi

# --- 8. Gathering app reachable ---
# Post #2122: Gathering lives on :3001; Caddy edge-proxy owns :3000. /health
# returns 401 unauthorized by design (auth-gated), so check / for 200/301/302.
# #4138 — each curl carries its own || : a refused port under set -e killed the
# whole run here (exit 7, 10-12). HEALTH_GATHERING_URL / HEALTH_CADDY_URL are
# the hermetic test's seams.
GATHERING_URL="${HEALTH_GATHERING_URL:-http://localhost:3002/}"
GATHERING_AT="${GATHERING_URL#*://}"; GATHERING_AT="${GATHERING_AT%%/*}"
GATHERING_CODE=$(curl -s --max-time 5 -o /dev/null -w '%{http_code}' "$GATHERING_URL" 2>/dev/null) || true
if ! [[ "$GATHERING_CODE" =~ ^(200|204|301|302)$ ]]; then
  FAILURES+=("gathering-app: ${GATHERING_AT} returned ${GATHERING_CODE:-000} — app down (post-#2122 moved from :3000 to :3002 when Caddy took :3000)")
fi
# Caddy edge-proxy (#2122) fronts :3000, routes /borg/* to chorus-api.
CADDY_URL="${HEALTH_CADDY_URL:-http://localhost:3000/}"
CADDY_AT="${CADDY_URL#*://}"; CADDY_AT="${CADDY_AT%%/*}"
CADDY_CODE=$(curl -s --max-time 5 -o /dev/null -w '%{http_code}' "$CADDY_URL" 2>/dev/null) || true
if ! [[ "$CADDY_CODE" =~ ^(200|204|301|302)$ ]]; then
  FAILURES+=("caddy-edge: ${CADDY_AT} returned ${CADDY_CODE:-000} — edge proxy down, inbound bookmarks broken")
fi

# --- 9. Nudge delivery (post-#2808: ops-nudge wrapper, not bash nudge) ---
if [ ! -x "$OPS_NUDGE" ]; then
  FAILURES+=("ops-nudge: helper not found or not executable at $OPS_NUDGE")
fi

# --- 10. Critical services: must be loaded and running ---
CRITICAL_SERVICES=(
  # Library — core
  "com.gathering.app:gathering-app:main application"
  "com.gathering.fuseki:fuseki:knowledge graph"
  "com.gathering.vikunja:vikunja:board"
  "com.security.css:css:SOLID CSS server (shared-security, #3835 — extracted from gathering)"
  "com.gathering.wordpress:wordpress:blog"
  "com.gathering.mysql:mysql:database"
  # Library — observability
  "com.gathering.loki:loki:log storage"
  "com.gathering.grafana:grafana:dashboards"
  "com.gathering.promtail:promtail:log shipping"
  "com.gathering.prometheus:prometheus:metrics"
  "com.gathering.alertmanager:alertmanager:alert routing"
  "com.gathering.blackbox-exporter:blackbox:endpoint probing"
  "com.gathering.node-exporter:node-exporter:host metrics"
  "com.gathering.mysqld-exporter:mysqld-exporter:mysql metrics"
  # Library — chorus
  "com.chorus.api:chorus-api:team search and context"
  "com.chorus.clearing:clearing:team chat"
  "com.chorus.hooks:chorus-hooks:session hooks"
  "com.chorus.session-watcher:session-watcher:session indexing"
  "com.chorus.alert-notifier:alert-notifier:alert delivery"
  "com.gathering.codebase-graph-watcher:graph-watcher:codebase graph"
)

for entry in "${CRITICAL_SERVICES[@]}"; do
  IFS=: read -r label name desc <<< "$entry"
  line=$(launchctl list 2>/dev/null | grep "$label" || true)
  if [ -z "$line" ]; then
    FAILURES+=("$name: not loaded — $desc down")
  else
    pid=$(echo "$line" | awk '{print $1}')
    exit_code=$(echo "$line" | awk '{print $2}')
    if [ "$pid" = "-" ]; then
      # No PID = not running. Exit 0 means cron that ran fine, skip those.
      if [ "$exit_code" != "0" ]; then
        FAILURES+=("$name: not running (exit $exit_code) — $desc down")
      fi
    fi
  fi
done

# --- 10b. Completeness: every chorus agent on disk MUST be loaded (#3444) ---
# No hardcoded allowlist to drift: the plist's EXISTENCE is the declaration
# "should run". Retiring an agent = DELETE its plist, so on-disk-but-not-loaded
# is always an anomaly. Catches the silent deaths (embed-worker, watchdog, ...)
# that the curated CRITICAL_SERVICES list (#10) structurally cannot see.
# #4719: Retired worktree LaunchAgents (#2640) and retired log-harvest.
RETIRED_PLISTS="com.chorus.api.werk.abby-normal com.chorus.athena-make.werk.abby-normal com.chorus.clearing.werk.abby-normal com.chorus.hooks.werk.abby-normal com.chorus.log-harvest"
for plist in "$HOME"/Library/LaunchAgents/com.chorus.*.plist; do
  [ -f "$plist" ] || continue
  label=$(basename "$plist" .plist)
  [[ " $RETIRED_PLISTS " == *" $label "* ]] && continue
  if ! launchctl list "$label" >/dev/null 2>&1; then
    FAILURES+=("$label: plist on disk but NOT loaded — silent death (load it, or delete the plist if retired)")
  fi
done

# --- 11. HTTP health endpoints ---
# Format: url|name|desc (pipe-delimited to avoid colon collision with URLs)
HEALTH_ENDPOINTS=(
  # Library — core
  "http://localhost:3000/health|gathering-app-http|main app"
  "http://localhost:3340/api/chorus/health|chorus-api-http|team search"
  "http://localhost:3030/$/ping|fuseki-http|SPARQL"
  "http://localhost:3456/api/v1/info|vikunja-http|board API"
  "http://localhost:3470/health|clearing-http|team chat"
  "http://localhost:3475/health|messaging-http|team messaging"
  # Library — observability
  "http://localhost:3102/ready|loki-http|log queries"
  "http://localhost:3100/api/health|grafana-http|dashboards"
  "http://localhost:9090/-/healthy|prometheus-http|metrics queries"
  "http://localhost:9093/-/healthy|alertmanager-http|alert routing"
  "http://localhost:9115/metrics|blackbox-http|endpoint probing"
  "http://localhost:9101/metrics|node-exporter-http|host metrics"
  # Bedroom
  "http://Jeffs-Mac-mini.local:3001/|images-api-http|Bedroom photos"
  "http://Jeffs-Mac-mini.local:11434/api/tags|ollama-http|semantic search"
  # Bedroom — Buzz relay (#3695). Probe the LAN IP: the relay is HOST-ROUTED
  # (the BUZZ_DOMAIN host selects the community; localhost/127.0.0.1 404s by
  # design), so the IP is the correct health surface, not a fragile shortcut.
  "http://192.168.86.242:3000/_liveness|buzz-relay-http|Buzz relay (team messaging substrate)"
)

# --- 11b. LanceDB sync drift (#1920 — replaces mtime check) ---
# Check producer-consumer gap: SQLite rows vs LanceDB vectors.
# Drift > 0 with no activity = fine. Drift > threshold = degraded search.
LANCE_DRIFT_THRESHOLD=5000
lance_health=$(curl -sf --max-time 5 http://localhost:3340/api/chorus/health/detail 2>/dev/null || echo "")
if [ -n "$lance_health" ]; then
  lance_unembedded=$(echo "$lance_health" | python3 -c "import sys,json; print(json.load(sys.stdin).get('unembedded',0))" 2>/dev/null || echo 0)
  if [ "$lance_unembedded" -gt "$LANCE_DRIFT_THRESHOLD" ]; then
    FAILURES+=("lancedb: ${lance_unembedded} unembedded messages — semantic search degraded")
  fi
fi

# --- 11c. Vikunja log freshness (#1856) ---
VIKUNJA_LOG="/Users/jeffbridwell/Library/Logs/Gathering/vikunja.log"
if [ ! -f "$VIKUNJA_LOG" ]; then
  WARNINGS+=("vikunja: log file missing")
elif [ -z "$(find "$VIKUNJA_LOG" -mmin -60 2>/dev/null)" ]; then
  WARNINGS+=("vikunja: log not updated in 1h — service may be stalled")
fi

# --- 11d. Vikunja auth probe — cards CLI 401 detection (#2147) ---
# `timeout` does not exist on this machine (no coreutils) — the old
# `timeout 8 cards ...` exit-127'd, and under set -e a failing $() assignment
# is fatal, so every run died HERE with no output and the auth check below
# was unreachable (#3369). Guard the substitution; capture the real exit.
CARDS_EXIT=0
CARDS_BIN="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)/cards"
[ -x "$CARDS_BIN" ] || CARDS_BIN="cards"   # PATH fallback for symlinked deploys
CARDS_OUT=$("$CARDS_BIN" list --limit 1 2>&1) || CARDS_EXIT=$?
# Anchor on the API's auth-error shape, not bare "401|403" — card titles,
# latencies (6.401ms), and ids substring-matched and fired false alarms (#3369).
if echo "$CARDS_OUT" | grep -qE "status[= ]40[13]|code=40[13]|HTTP[/ ]?[0-9.]* ?40[13]|Unauthorized|Forbidden|invalid token"; then
  # REAL auth failure — the API answered with 401/403. This is the token alarm.
  FAILURES+=("vikunja-auth: cards CLI auth failure — check VIKUNJA_API_TOKEN (env unset, token expired, or wrapper edited)")
elif [ "$CARDS_EXIT" -eq 127 ]; then
  # 127 = command-not-found: the cards CLI (or one of its deps) isn't on THIS
  # run's PATH — the cron-context probe-misconfig (#3405). That is a PROBE
  # problem, not a Vikunja outage; vikunja-http (check 11) owns reachability.
  # Distinguishing probe-misconfig from service-down is ADR-043's contract.
  WARNINGS+=("vikunja-auth-probe: cards CLI not runnable here (exit 127 — PATH/dep) — probe-misconfig, NOT a Vikunja failure")
elif [ "$CARDS_EXIT" -ne 0 ]; then
  # Other nonzero with no auth-error shape: inconclusive. Warn, never blanket-
  # claim 'Vikunja down' (vikunja-http already covers a real outage).
  WARNINGS+=("vikunja-auth-probe: cards CLI exit ${CARDS_EXIT} with no auth-error in output — probe inconclusive")
fi

# --- 11e. Deferred services (#3820) — off BY DECISION, not broken. -----------
# A service the team has deliberately kept down (e.g. Buzz, deferred per the
# Gall's-Law call on #3674) must not fire a FAILURE every run — that trains
# everyone to ignore reds, the exact broken-monitor tax the zero-red bar exists
# to prevent. Down-while-deferred is a named WARNING. But honesty runs both
# ways: a deferred service that ANSWERS is also a warning (unexpected-up — the
# decision may be stale), never silent. The reason travels so the readout says
# WHY it is muted, not just that it is.
#


# #4138 seams — HEALTH_ENDPOINTS_FILE replaces the list above (one url|name|desc
# per line, empty file = probe nothing) so a test never touches a live port;
# HEALTH_FAULT_INJECT kills the run here so the DIED-before-summary line is provable.
if [ -n "${HEALTH_ENDPOINTS_FILE:-}" ]; then
  HEALTH_ENDPOINTS=()
  while IFS= read -r _l; do [ -n "$_l" ] && HEALTH_ENDPOINTS+=("$_l"); done < "$HEALTH_ENDPOINTS_FILE"
fi
if [ -n "${HEALTH_FAULT_INJECT:-}" ]; then false; fi
for entry in "${HEALTH_ENDPOINTS[@]+"${HEALTH_ENDPOINTS[@]}"}"; do
  [ -n "$entry" ] || continue
  IFS='|' read -r url name desc <<< "$entry"
  # #3948 — one 5s curl was the whole verdict, and six times it called a
  # healthy Clearing "unreachable — team chat broken" (a busy box stalls one
  # connect and the banner goes DEGRADED). The probe now: records WHAT it saw
  # (code + latency, never a bare word), retries once on failure, and splits
  # DOWN (refused / non-200 — degrades) from UNMEASURABLE (timeout under load,
  # #3753 — warns, never degrades).
  reachable=0; probe_code="000"; probe_ms="?"; probe_exit=0
  for attempt in 1 2; do
    t0=$(python3 -c 'import time; print(int(time.time()*1000))')
    # #4138 — `x=$(cmd); rc=$?` under set -e dies on the failing substitution
    # BEFORE $? is read (the #3369 / 09-04 boot-herd class). curl exit 7 on a
    # refused Bedroom port killed the whole report with zero output.
    probe_exit=0; probe_code=$(curl -s --max-time 5 -o /dev/null -w "%{http_code}" "$url" 2>/dev/null) || probe_exit=$?
    t1=$(python3 -c 'import time; print(int(time.time()*1000))')
    probe_ms=$((t1 - t0))
    if [ "$probe_exit" -eq 0 ] && [ "$probe_code" -ge 200 ] && [ "$probe_code" -lt 400 ]; then
      reachable=1; break
    fi
    [ "$attempt" -eq 1 ] && sleep 2
  done
  deferred_why="$(deferred_reason "$name")"
  if [ -n "$deferred_why" ]; then
    if [ "$reachable" -eq 1 ]; then
      WARNINGS+=("$name: UNEXPECTEDLY UP while deferred — $deferred_why; the deferral decision may be stale")
    else
      WARNINGS+=("$name: expected-down, $deferred_why")
    fi
    continue
  fi
  if [ "$reachable" -eq 0 ]; then
    if [ "$probe_exit" -eq 28 ]; then
      # curl 28 = timed out: the box (or path) was too slow to answer in 5s,
      # twice. That is a measurement failure, not proof the service is down.
      WARNINGS+=("$name: UNMEASURABLE — timed out 2x at 5s (last ${probe_ms}ms) — $desc not proven down (#3753)")
    else
      FAILURES+=("$name: DOWN — code=${probe_code} exit=${probe_exit} after retry (${probe_ms}ms) — $desc broken")
    fi
  fi
done

# --- 12. (Bedroom endpoints folded into check 11 above) ---

# --- 13. Alert delivery test freshness (#2274) ---
DELIVERY_LOG="$HOME/Library/Logs/Chorus/alert-delivery-test.log"
STALE_8D=$((now - 691200))
if [ -f "$DELIVERY_LOG" ]; then
  delivery_mtime=$(stat -f %m "$DELIVERY_LOG" 2>/dev/null || echo 0)
  if [ "$delivery_mtime" -lt "$STALE_8D" ]; then
    delivery_age_d=$(( (now - delivery_mtime) / 86400 ))
    FAILURES+=("alert-delivery: last run ${delivery_age_d}d ago — weekly cron may be dead. Fix: bash platform/scripts/alert-delivery-test.sh")
  else
    # Read the LATEST run's verdict, not a whole-file FAIL scan. The old check
    # grepped the entire log for FAIL and took the last match — which surfaced
    # the OLDEST-surviving FAIL (a 2026-05-12 entry) while today's run passed
    # (#3405). The test writes one `RESULT:` line per run; the last is current.
    last_result=$(grep "RESULT:" "$DELIVERY_LOG" | tail -1)
    if [ -n "$last_result" ] && ! echo "$last_result" | grep -q "all passed"; then
      FAILURES+=("alert-delivery: latest run did not pass — ${last_result}")
    fi
  fi
else
  FAILURES+=("alert-delivery: test never run — run platform/scripts/alert-delivery-test.sh to baseline")
fi

# --- 14. Dashboard content validation (#2278) — weekly ---
DASH_HEALTH_LOG="$HOME/Library/Logs/Chorus/dashboard-health.log"
if [ -f "$DASH_HEALTH_LOG" ]; then
  dash_mtime=$(stat -f %m "$DASH_HEALTH_LOG" 2>/dev/null || echo 0)
  if [ "$dash_mtime" -lt "$STALE_8D" ]; then
    dash_age_d=$(( (now - dash_mtime) / 86400 ))
    FAILURES+=("dashboard-health: last run ${dash_age_d}d ago — weekly check may be dead")
  elif grep -q "FAIL" "$DASH_HEALTH_LOG" 2>/dev/null; then
    last_fail=$(grep "FAIL" "$DASH_HEALTH_LOG" | tail -1)
    FAILURES+=("dashboard-health: $last_fail")
  fi
fi

# --- 15. Standards surface freshness (#2268; #3405 re-home) ---
# The chorus-standards.html surface was retired off gathering-docs by the
# chorus-out-of-gathering migration (#2969/#3361). The generator is a transform
# whose seed moved; the artifact has no current home until it re-lands in the
# chorus-api tree with #3361. Until then a missing/stale surface is a tracked
# WARNING (a known migration gap), NOT a service-down FAILURE that nudges
# nightly. The probe target follows the artifact once #3361 re-homes it.
STANDARDS_HTML="/Users/jeffbridwell/CascadeProjects/jeff-bridwell-personal-site/public/gathering-docs/chorus-standards.html"
STALE_48H=$((now - 172800))
if [ -f "$STANDARDS_HTML" ]; then
  standards_mtime=$(stat -f %m "$STANDARDS_HTML" 2>/dev/null || echo 0)
  if [ "$standards_mtime" -lt "$STALE_48H" ]; then
    standards_age_h=$(( (now - standards_mtime) / 3600 ))
    WARNINGS+=("standards-surface: chorus-standards.html is ${standards_age_h}h stale (#3361 re-home pending) — regenerate, or migrate the probe target to the chorus-api home.")
  fi
else
  WARNINGS+=("standards-surface: chorus-standards.html absent at the gathering path — retired by the chorus-out-of-gathering migration (#3361), not yet re-homed. Probe target follows the artifact once it lands in chorus-api.")
fi

# --- 15b. Borg page data-present probes (#2124) ---
# /borg/* pages return 200 even when aggregators error. borg-health-check.sh
# probes each backing API against a contract and alerts when data assertions
# fail, not just when HTTP fails.
BORG_HEALTH="${CHORUS_ROOT}/platform/scripts/borg-health-check.sh"
if [ -x "$BORG_HEALTH" ]; then
  while IFS= read -r line; do
    case "$line" in
      FAIL*)
        # New, untracked failure — real alert
        FAILURES+=("borg-health: ${line#FAIL }")
        ;;
      WARN*)
        # Known failure, tracked by a card — status visible, no nudge
        WARNINGS+=("borg-health: ${line#WARN }")
        ;;
    esac
  done < <("$BORG_HEALTH" 2>/dev/null || true)
fi

# --- 16. Shadow logs in /tmp/ (DEC-114) ---
TMP_LOGS=$(find /tmp -maxdepth 1 -name "*.log" -size +0c 2>/dev/null | wc -l | tr -d ' ')
if [ "$TMP_LOGS" -gt 0 ]; then
  TMP_LIST=$(find /tmp -maxdepth 1 -name "*.log" -size +0c -exec basename {} \; 2>/dev/null | head -5 | tr '\n' ', ' | sed 's/,$//')
  WARNINGS+=("shadow-logs: ${TMP_LOGS} log file(s) in /tmp/ — DEC-114 violation: ${TMP_LIST}")
fi

# --- 17. Bind-posture: internal services must not listen on 0.0.0.0 (#3390, ADR-012 intent) ---
# A decision made in ADR-012 (bind localhost) was lost in the ADR-019 native
# migration. This guard makes the regression visible + un-losable: internal
# services that have NO cross-machine consumer must bind 127.0.0.1, never *.
# LAN-EXCEPTION ports (documented, allowed on 0.0.0.0): 3340 chorus-api
# (Bedroom→Library ops), 3102 loki (Bedroom promtail), 3471 clearing-HTTPS
# (LAN mic #1782), 3000 caddy (tunnel front). Everything else internal = localhost.
LOCALHOST_ONLY_PORTS="3344 3352 3475 3030 3306"  # mcp, messaging, fuseki, mysqld (NOT 3470: clearing serves LAN intentionally for the phone URL #3366 — its hole is unauth-LAN, an auth-model question, not bind)
for port in $LOCALHOST_ONLY_PORTS; do
  # match a listener bound to all-interfaces (*:port or 0.0.0.0:port), not 127.0.0.1
  if lsof -nP -iTCP:"$port" -sTCP:LISTEN 2>/dev/null | grep -qE "(\*|0\.0\.0\.0):${port}\b"; then
    svc=$(lsof -nP -iTCP:"$port" -sTCP:LISTEN 2>/dev/null | awk 'NR==2{print $1}')
    WARNINGS+=("bind-posture: ${svc:-service} on :${port} listens on 0.0.0.0 — internal service should bind 127.0.0.1 (#3390/ADR-012). Set CHORUS_BIND=127.0.0.1.")
  fi
done

# --- 18. Fuseki anon-write LOCK (#3630) — the store must refuse unauthenticated writes ---
# The 62GB source-of-truth store accepts anonymous localhost writes today (204,
# proven live 2026-07-09). This probe is the acceptance oracle for #3630: it
# attempts an UNAUTHENTICATED SPARQL UPDATE into a throwaway graph. If the write
# SUCCEEDS (2xx) the anon hole is OPEN — a FAILURE that stays red until the LOCK
# lands and cannot silently reopen. If it's REFUSED (401/403) the LOCK holds.
# Post-flip the INSERT is refused, so this probe writes NOTHING to the store; it
# only self-cleans the throwaway graph on the pre-lock path where the write lands.
ANON_PROBE_GRAPH="urn:chorus:health/anon-write-probe"
ANON_CODE=$(curl -s -o /dev/null -w '%{http_code}' --max-time 5 \
  -X POST "http://localhost:3030/pods/update" \
  -H "Content-Type: application/sparql-update" \
  --data-binary "INSERT DATA { GRAPH <${ANON_PROBE_GRAPH}> { <urn:chorus:health/probe> <urn:chorus:health/at> \"deep-health\" } }" 2>/dev/null || echo "000")
case "$ANON_CODE" in
  2*)
    # The anon write landed — the hole is open. Clean up the probe triple (also
    # anon; it works precisely because the hole is still open).
    curl -s -o /dev/null --max-time 5 -X POST "http://localhost:3030/pods/update" \
      -H "Content-Type: application/sparql-update" \
      --data-binary "DROP GRAPH <${ANON_PROBE_GRAPH}>" 2>/dev/null || true
    FAILURES+=("fuseki-anon-write: :3030/pods/update accepted an UNAUTHENTICATED write (HTTP ${ANON_CODE}) — the 62GB source-of-truth store's anon-write LOCK is OPEN (#3630). Any local process can mutate the graph with no credential.")
    ;;
  401|403)
    : # refused — the LOCK holds. Healthy.
    ;;
  *)
    WARNINGS+=("fuseki-anon-write-probe: inconclusive (HTTP ${ANON_CODE:-000}) — could not confirm the store rejects anon writes (#3630 oracle). Fuseki reachability is owned by check 0.5/11.")
    ;;
esac

# --- Report ---
# Determine status: degraded (real failures), warning (only log-freshness), healthy (nothing)
# --- 19. Boot herd (#4027) ---
# Interval agents carrying RunAtLoad=true fire at boot alongside every service;
# 18 of them put the Library at load 527 on 2026-08-28 (3 hard crashes/2 days).
# Warning, not failure: nothing is down, the next boot is what it endangers.
# HEALTH_BOOT_AUDIT: seam for the suite — deep-health-summary.bats stubs an
# audit that REPORTS A FINDING, which is the only way to exercise the path
# below on a clean box.
_BOOT_AUDIT="${HEALTH_BOOT_AUDIT:-${CHORUS_ROOT}/platform/scripts/launchagent-boot-audit.sh}"
if [ -x "$_BOOT_AUDIT" ]; then
  # `_herd=$(audit); _herd_rc=$?` reads as if it captures the code. Under
  # `set -e` it never gets there: the assignment inherits the substitution's
  # non-zero status and kills the script, so a FINDING produced no report at
  # all (2026-09-04, four suites red behind one silent exit — same class as
  # #3369). Capture the code in the `||` branch, where set -e cannot fire.
  _herd_rc=0
  _herd=$("$_BOOT_AUDIT" 2>/dev/null) || _herd_rc=$?
  if [ "$_herd_rc" -eq 1 ]; then
    WARNINGS+=("boot-herd: $(grep -c '^boot-herd:' <<<"$_herd") interval LaunchAgent(s) RunAtLoad=true — fires at boot (#4027). Fix: launchagent-boot-audit.sh --fix")
  elif [ "$_herd_rc" -ne 0 ]; then
    WARNINGS+=("boot-herd: audit could not read ~/Library/LaunchAgents (rc=$_herd_rc)")
  fi
fi

# #3753 AC3 — load-aware reclassify. A probe timeout on a starved box measures
# the machine's mood, not the service (2026-08-05: "unreachable" paged for an
# app answering in 29ms). When the box is loaded RIGHT NOW, timeout-class
# failures downgrade to typed "unmeasurable under load" warnings — same tier
# precedent as #3820's deferred-services warnings, complementing #3948's
# per-probe retries. Response-code failures (real 500/404) and quiet-box
# timeouts stay failures. One predicate shared with the nightly:
# nightly-suites.sh --load-gate + nightly-load.conf.
_RECLASSIFY="${CHORUS_ROOT}/platform/scripts/load-reclassify.sh"
if [ ${#FAILURES[@]} -gt 0 ] && [ -x "$_RECLASSIFY" ]; then
  _kept=()
  while IFS= read -r _rl; do
    case "$_rl" in
      WARN\|*) WARNINGS+=("${_rl#WARN|}") ;;
      FAIL\|*) _kept+=("${_rl#FAIL|}") ;;
    esac
  done < <(printf '%s\n' "${FAILURES[@]}" | "$_RECLASSIFY")
  FAILURES=()
  [ ${#_kept[@]} -gt 0 ] && FAILURES=("${_kept[@]}")
fi

if [ ${#FAILURES[@]} -gt 0 ]; then
  STATUS="degraded"
elif [ ${#WARNINGS[@]} -gt 0 ]; then
  STATUS="warning"
else
  STATUS="healthy"
fi

# Write JSON for pulse.rs consumption
{
  echo -n '{"status":"'"$STATUS"'","failures":'"${#FAILURES[@]}"',"warning_count":'"${#WARNINGS[@]}"',"details":['
  sep=""
  if [ ${#FAILURES[@]} -gt 0 ]; then
    for f in "${FAILURES[@]}"; do
      echo -n "${sep}\"$(echo "$f" | sed 's/"/\\"/g')\""
      sep=","
    done
  fi
  echo -n '],"warnings":['
  sep=""
  if [ ${#WARNINGS[@]} -gt 0 ]; then
    for w in "${WARNINGS[@]}"; do
      echo -n "${sep}\"$(echo "$w" | sed 's/"/\\"/g')\""
      sep=","
    done
  fi
  echo -n '],"timestamp":"'"$(date -u '+%Y-%m-%dT%H:%M:%SZ')"'"}'
} > "${HEALTH_JSON_OUT:-/tmp/deep-health-latest.json}"

# #4957 — no failures left: every failure the last degraded run recorded is measured
# fixed, so close its case before the healthy/warning exits below (gate-code, 11-11:
# the close loop sat after them, so a fully-cleared set never closed its cases)
if [ ${#FAILURES[@]} -eq 0 ]; then
  _sf="${HEALTH_STATE_FILE:-/tmp/deep-health-last-failures.txt}"
  _ac="${HEALTH_ALERT_CASE:-${CHORUS_ROOT}/platform/scripts/alert-case}"
  if [ -x "$_ac" ]; then
    # #4085: every open subject, not only the last run's: a clear closes at most DRAIN+1 cases a
    # call, so a subject left with backlog is closed a little more on each healthy run until none is open
    _open=$("$_ac" subjects deep-health) || echo "deep-health: could not read the open cases" >&2
    # under set -euo pipefail every statement here ends 0: an `x && y` whose x is false would
    # end the loop (and the pipeline) 1 and kill a healthy run (code review, run 8)
    printf '%s\n' "$_open" | sort -u | while IFS= read -r gone; do
      if [ -n "$gone" ]; then "$_ac" close deep-health "$gone" >/dev/null || echo "deep-health: could not close the case for: $gone" >&2; fi
    done
    if [ -s "$_sf" ]; then : > "$_sf"; fi
  fi
fi

if [ "$STATUS" = "healthy" ]; then
  _SUMMARY_PRINTED=1
  echo "deep-health: all checks passed"
  exit 0
fi

if [ "$STATUS" = "warning" ]; then
  _SUMMARY_PRINTED=1
  echo "deep-health: all checks passed — ${#WARNINGS[@]} warning(s), no failures"
  echo "$(date '+%Y-%m-%d %H:%M') deep-health: ${#WARNINGS[@]} warning(s)" >> "$HEALTH_LOG_FILE"
  exit 0
fi

# degraded — real failures
MSG="deep-health: ${#FAILURES[@]} failure(s)"
for f in "${FAILURES[@]}"; do
  MSG="$MSG
  - $f"
done

_SUMMARY_PRINTED=1
echo "$MSG"
echo "$(date '+%Y-%m-%d %H:%M') $MSG" >> "$HEALTH_LOG_FILE"

# Edge-triggered alerting (#2124 follow-up):
# Only nudge when the failure set changes (new failure added or existing one
# resolved). Steady-state repeated failures are logged but not re-injected —
# they're already tracked by swat cards and the status is visible in pulse.
STATE_FILE="${HEALTH_STATE_FILE:-/tmp/deep-health-last-failures.txt}"
# #4879 — an "exited" failure carries the job's last log line, which changes
# run to run (run ids, times); dedup on the failure itself, not that detail.
CURRENT=$(printf '%s\n' "${FAILURES[@]}" | sed 's/ — .*//' | sort)
LAST=""
[ -f "$STATE_FILE" ] && LAST=$(cat "$STATE_FILE")
printf '%s' "$CURRENT" > "$STATE_FILE"

# #4957 — each failure is one AlertCase (alert deep-health, subject = the failure
# without its changing detail): a standing failure moves lastSeen on its open case,
# and a failure in LAST that is gone from CURRENT is measured fixed and closed. The
# role reads its cases in its context; nothing is typed into its pane.
ALERT_CASE="${HEALTH_ALERT_CASE:-${CHORUS_ROOT}/platform/scripts/alert-case}"
if [ -x "$ALERT_CASE" ]; then
  for f in "${FAILURES[@]}"; do
    "$ALERT_CASE" open deep-health "${f%% — *}" "$ALERT_ROLE" "$f" >/dev/null || echo "deep-health: could not record the case for: ${f%% — *}" >&2
  done
  # #4085: the open subjects, not LAST: a gone failure's backlog drains over runs (DRAIN+1 a call)
  _open=$("$ALERT_CASE" subjects deep-health) || echo "deep-health: could not read the open cases" >&2
  while IFS= read -r gone; do
    [ -n "$gone" ] || continue
    printf '%s\n' "$CURRENT" | grep -qxF -- "$gone" || "$ALERT_CASE" close deep-health "$gone" >/dev/null || echo "deep-health: could not close the case for: $gone" >&2
  done <<< "$(printf '%s\n' "$_open" | sort -u)"
fi

if [ "$CURRENT" = "$LAST" ]; then
  # #3753: "deduped", not "suppressed" — the alert-suppress.bats contract asserts
# "suppressed" appears ONLY for the /tmp suppress-file path; this dedup line
# sharing the word made those tests fail on any box with a standing failure set.
echo "deep-health: failure set unchanged — alert deduped (see $STATE_FILE)"
elif [ ! -x "$ALERT_CASE" ]; then
  "$OPS_NUDGE" "$ALERT_ROLE" "$MSG" 2>/dev/null || true
fi
"$CHORUS_LOG" ops.health.deep_check_failed system failures="${#FAILURES[@]}" 2>/dev/null || true
exit 0  # #4446 — a finding, not a failed run: ops.health.deep_check_failed above is the record
