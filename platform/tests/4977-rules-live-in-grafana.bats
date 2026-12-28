#!/usr/bin/env bats
# @test-type: integration — reads Loki (convergence.call events) for the live case; fixtures for the rest
# @domain: alerts
# @card: #4977 · owner: silas
# Checks platform/services/convergence-land/src/lib.rs (call_event repeat=) through its Loki events.
#
# #4977 AC6 — after the land, Grafana holds each of the seven row-made rules (five from the land, the crawler's two from Kade's run) with its one-year
# repeat wait. #4977 went Proven at 06:07 on 2026-11-15 with none of its rules in Grafana,
# because no check read Grafana (Wren 07:01). convergence-land now reads every landed rule
# back from Grafana's API and refuses a wrong wait; its call event carries repeat=<what
# Grafana holds>. This check reads those events: the newest landing of each rule must be ok
# with repeat=8760h. A rule never landed, refused, or holding another wait fails.

# the crawler's two land from Kade's account after the land (land-4977-rows --kade --apply, Kade
# 07:08): without them here, Proven could recur with them never landed
RULES="bedroom-disk-full fuseki-memory-high buzz-shadow-not-matching sensor-run-red shacl-above-baseline crawler-out-of-sync crawler-sync-quiet"

setup() {
  ROOT="$(cd "$BATS_TEST_DIRNAME/../.." && pwd)"
}

# Loki query_range JSON on stdin; prints one line per rule, exits 1 if any is not held with 8760h
verdict() {
  python3 -c '
import json, re, sys
want = sys.argv[1].split()
UNIT = {"y": 31536000, "w": 604800, "d": 86400, "h": 3600, "m": 60, "s": 1}
def secs(d):  # Grafana renders 8760h as 1y (Prometheus duration form)
    parts = re.findall(r"(\d+)([ywdhms])", d or "")
    return sum(int(n) * UNIT[u] for n, u in parts) if parts and "".join(n + u for n, u in parts) == d else None
newest = {}
for s in json.load(sys.stdin).get("data", {}).get("result", []):
    for ts, line in s.get("values", []):
        try: e = json.loads(line)
        except ValueError: continue
        if e.get("event") != "convergence.call" or e.get("op") != "alert": continue
        if e.get("dry_run") == "true": continue  # a dry run reads nothing back
        t = e.get("target")
        if t in want and int(ts) > newest.get(t, (0,))[0]:
            newest[t] = (int(ts), e)
bad = 0
for r in want:
    if r not in newest:
        print(f"NEVER LANDED {r}"); bad = 1; continue
    e = newest[r][1]
    if e.get("outcome") != "ok":
        print("REFUSED %s: %s" % (r, e.get("reason", ""))); bad = 1
    elif secs(e.get("repeat")) != 8760 * 3600:
        print("WRONG WAIT %s: Grafana holds %s" % (r, e.get("repeat", "no read-back"))); bad = 1
    else:
        print(f"held {r} 8760h")
sys.exit(bad)
' "$RULES"
}

event() { # <target> <outcome> [repeat|-] [dry]
  local r="$3"; [ "$r" = "-" ] && r=""
  local e="{\"event\":\"convergence.call\",\"op\":\"alert\",\"target\":\"$1\",\"outcome\":\"$2\"${r:+,\"repeat\":\"$r\"}${4:+,\"dry_run\":\"true\"}}"
  printf '%s' "$e" | python3 -c 'import json,sys; print(json.dumps(sys.stdin.read()))'
}

fixture() { # lines of: <ts> <target> <outcome> [repeat]
  local vals="" sep=""
  while read -r ts t o r d; do
    [ -n "$ts" ] || continue
    vals="$vals$sep[\"$ts\",$(event "$t" "$o" "$r" "$d")]"; sep=","
  done
  printf '{"data":{"result":[{"values":[%s]}]}}' "$vals"
}

all_held() { local n=1; for r in $RULES; do echo "$n $r ok 8760h"; n=$((n + 1)); done; }

# The Grafana-JSON adapter (#5175): turn Grafana's /provisioning/alert-rules array into the one
# convergence.call event per rule that verdict() reads — the rule's notification_settings.repeat_interval
# becomes the event's repeat; a rule absent from the array yields no event (verdict() → NEVER LANDED).
# Shared so the live case and its negative proof exercise the SAME adapter (Borg Queen 12-28).
grafana_json_to_events() { # <rules.json> <events.json>
  python3 -c '
import json, sys
rules = {r.get("uid"): r for r in json.load(open(sys.argv[1]))}
vals = []
for u in sys.argv[2].split():
    r = rules.get(u)
    if r is None:
        continue
    rep = (r.get("notification_settings") or {}).get("repeat_interval")
    e = {"event": "convergence.call", "op": "alert", "target": u, "outcome": "ok"}
    if rep:
        e["repeat"] = rep
    vals.append(["1", json.dumps(e)])  # nonzero: verdict() keeps newest by strict ts > 0
json.dump({"data": {"result": [{"values": vals}]}}, open(sys.argv[3], "w"))
' "$1" "$RULES" "$2"
}

@test "seven rules each landed with Grafana holding 8760h read as held" {
  run bash -c "$(declare -f verdict event fixture all_held); RULES='$RULES'; all_held | fixture | verdict"
  [ "$status" -eq 0 ] || { echo "$output"; return 1; }
  [ "$(grep -c '^held ' <<<"$output")" -eq 7 ] || { echo "$output"; return 1; }
}

# NEGATIVE PROOF: each way a rule can be missing from Grafana fails, naming the rule
@test "a rule never landed, refused, read back with no wait, or with 4h fails" {
  for bad in "never" "9 shacl-above-baseline refused" "9 shacl-above-baseline ok" "9 shacl-above-baseline ok 4h"; do
    run bash -c "$(declare -f verdict event fixture all_held); RULES='$RULES'; { all_held | grep -v shacl; [ '$bad' = never ] || echo '$bad'; } | fixture | verdict"
    [ "$status" -eq 1 ] || { echo "$bad: $output"; return 1; }
    [[ "$output" == *"shacl-above-baseline"* ]] || { echo "$output"; return 1; }
  done
}

# Grafana renders a one-year wait as 1y; held is judged in seconds, not by the string
@test "a rule Grafana reads back as 1y is held" {
  run bash -c "$(declare -f verdict event fixture all_held); RULES='$RULES'; { all_held | grep -v bedroom; echo '9 bedroom-disk-full ok 1y'; } | fixture | verdict"
  [ "$status" -eq 0 ] || { echo "$output"; return 1; }
}

# NEGATIVE PROOF: a dry run after a refusal is not a landing (the land dry-runs every rule first)
@test "a dry run newer than a refused landing does not hide the refusal" {
  run bash -c "$(declare -f verdict event fixture all_held); RULES='$RULES'; { all_held | grep -v bedroom; echo '8 bedroom-disk-full refused'; echo '9 bedroom-disk-full ok - dry'; } | fixture | verdict"
  [ "$status" -eq 1 ] || { echo "$output"; return 1; }
  [[ "$output" == *"REFUSED bedroom-disk-full"* ]] || { echo "$output"; return 1; }
}

# NEGATIVE PROOF: the newest landing decides; an old good one does not hide a newer refusal
@test "a newer refused landing after a held one fails" {
  run bash -c "$(declare -f verdict event fixture all_held); RULES='$RULES'; { all_held; echo '99 bedroom-disk-full refused'; } | fixture | verdict"
  [ "$status" -eq 1 ] || { echo "$output"; return 1; }
  [[ "$output" == *"REFUSED bedroom-disk-full"* ]] || { echo "$output"; return 1; }
}

# The live check (#5175, Wren 12:32): read Grafana's alert rules DIRECTLY, not Loki's
# convergence.call events. The Loki form used a 720 h query window; once the land's events aged
# past it the check went red while Grafana still held the one-year waits. Grafana's provisioning
# API is live and served on localhost, so this is provable on a card's werk too — no skip. Each
# rule's notification_settings.repeat_interval is fed to the same verdict() the fixtures prove, so
# Grafana's "1y" rendering and a literal "8760h" are judged identically (by seconds).
@test "after the land: Grafana holds the seven with 8760h (read directly from Grafana API)" {
  json="$(curl -sf -m 20 "${GRAFANA_URL:-http://localhost:3100}/api/v1/provisioning/alert-rules")" \
    || { echo "Grafana unreadable — unmeasured, not held"; return 1; }
  printf '%s' "$json" > "$BATS_TEST_TMPDIR/rules.json"
  grafana_json_to_events "$BATS_TEST_TMPDIR/rules.json" "$BATS_TEST_TMPDIR/events.json"
  run bash -c "$(declare -f verdict); RULES='$RULES'; verdict < '$BATS_TEST_TMPDIR/events.json'"
  [ "$status" -eq 0 ] || { echo "$output"; return 1; }
  [ "$(grep -c '^held ' <<<"$output")" -eq 7 ] || { echo "$output"; return 1; }
}

# NEGATIVE PROOF (#5175, Borg Queen 12-28): the Grafana-JSON adapter above can go RED, not only
# green. A synthetic provisioning JSON stands in for Grafana's API with shacl-above-baseline ABSENT
# and sensor-run-red holding 4h (not the one-year wait); the SAME adapter + verdict() must name both
# — the missing rule as NEVER LANDED, the wrong wait as WRONG WAIT. Without this, "read directly from
# Grafana" would pass vacuously if the adapter dropped a rule or misread the wait.
@test "a rule missing from Grafana or holding a repeat wait other than 8760h fails" {
  python3 -c '
import json, sys
out = []
for u in sys.argv[1].split():
    if u == "shacl-above-baseline": continue  # absent from Grafana → NEVER LANDED
    rep = "4h" if u == "sensor-run-red" else "1y"  # a wait other than the one year → WRONG WAIT
    out.append({"uid": u, "notification_settings": {"repeat_interval": rep}})
json.dump(out, open(sys.argv[2], "w"))
' "$RULES" "$BATS_TEST_TMPDIR/rules.json"
  grafana_json_to_events "$BATS_TEST_TMPDIR/rules.json" "$BATS_TEST_TMPDIR/events.json"
  run bash -c "$(declare -f verdict); RULES='$RULES'; verdict < '$BATS_TEST_TMPDIR/events.json'"
  [ "$status" -eq 1 ] || { echo "expected red, got:"; echo "$output"; return 1; }
  [[ "$output" == *"NEVER LANDED shacl-above-baseline"* ]] || { echo "missing rule not named: $output"; return 1; }
  [[ "$output" == *"WRONG WAIT sensor-run-red"* ]] || { echo "wrong wait not named: $output"; return 1; }
}
