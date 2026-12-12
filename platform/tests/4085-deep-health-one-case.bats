#!/usr/bin/env bats
# @test-type: unit — hermetic deep-health (the deep-health-hermetic.bats world) recording
# its cases through the real alert-case against a fake door; no live host, no live door.
# @domain: alerts
# @card: #4085
# Shared setup, named so a change to it runs this suite: platform/tests/4085-alert-fake-door.bash
#
# #4085 AC7 — deep-health opens a case only when its rule has none open. Measured 12-12
# 07:48: 54,303 open cases, about one a second, because alert-case looked a case up by the
# bare caseOf and the door reads it back as alert-<alert> (AC6).
# NEGATIVE PROOF: with the old lookup, two failing runs open two cases per failure.
load test_helper

DEEP_HEALTH="$CHORUS_ROOT/platform/scripts/deep-health.sh"

setup() {
  W="$BATS_TEST_TMPDIR"; T="$W"
  mkdir -p "$W/logs" "$W/agents" "$W/bin" "$W/home"
  printf '#!/bin/sh\nexit 0\n' > "$W/bin/noop"; chmod +x "$W/bin/noop"
  export HOME="$W/home" HEALTH_LOG_DIR="$W/logs" HEALTH_LOG_FILE="$W/logs/deep-health.log"
  export HEALTH_PLIST_DIR="$W/agents" HEALTH_AGENT_LIST="$W/loaded.txt"; : > "$W/loaded.txt"
  export HEALTH_JSON_OUT="$W/health.json" HEALTH_STATE_FILE="$W/state.txt"
  export HEALTH_OPS_NUDGE="$W/bin/noop" HEALTH_CHORUS_LOG="$W/bin/noop" HEALTH_BOOT_AUDIT="$W/bin/noop"
  export WERK_TEST_LOAD_STUB=0.1
  export HEALTH_GATHERING_URL=http://127.0.0.1:39494/ HEALTH_CADDY_URL=http://127.0.0.1:39495/
  export HEALTH_ENDPOINTS_FILE="$W/endpoints.txt"
  printf '%s\n' "http://127.0.0.1:39491/health|fixture-a|refused a" "http://127.0.0.1:39492/health|fixture-b|refused b" > "$W/endpoints.txt"
  load 4085-alert-fake-door
  alert_fake_door "$T"
}

# open cases per subject, as "subject count" lines, most first
per_subject() { python3 -c '
import json,sys,collections
c=collections.Counter(r["caseSubject"] for r in json.load(open(sys.argv[1])) if not r.get("caseClosedAt"))
[print(n,s) for s,n in c.most_common()]' "$T/rows.json"; }

two_runs() { "$DEEP_HEALTH" >/dev/null 2>&1; "$DEEP_HEALTH" >/dev/null 2>&1; }

@test "two failing runs: one case per failure, and a gone failure's backlog drains (16 then 14)" {
  # Wren 12-12 09:01: one world, two runs, for both AC7 claims (the suite ran deep-health 10 times)
  dup_fixture 30                                   # deep-health/a: 30 open, no longer failing here
  export HEALTH_ALERT_CASE="$CHORUS_ROOT/platform/scripts/alert-case" ALERT_CASE_DRAIN=15
  "$DEEP_HEALTH" >/dev/null 2>&1
  test "$(python3 -c 'import json,sys;print(sum(1 for r in json.load(open(sys.argv[1])) if r["caseSubject"]=="a" and not r.get("caseClosedAt")))' "$T/rows.json")" -eq 14
  "$DEEP_HEALTH" >/dev/null 2>&1
  grep -q '"status":"degraded"' "$W/health.json"
  test "$(open_cases)" -ge 1                       # the runs did record failures
  test "$(per_subject | awk '{print $1}' | sort -n | tail -1)" -eq 1
  test "$(open_of a)" = "[]"
}

@test "NEGATIVE PROOF: with the bare lookup the same two runs open two cases per failure" {
  old_alert_case "$CHORUS_ROOT/platform/scripts/alert-case" "$W/alert-case-old"
  export HEALTH_ALERT_CASE="$W/alert-case-old"
  two_runs
  test "$(open_cases)" -ge 2
  test "$(per_subject | awk '{print $1}' | sort -n | tail -1)" -eq 2
}

# the drain (Wren 12-12 07:53): one condition left with many open cases by the bare lookup
dup_fixture() {   # $1 open duplicates of deep-health/a, oldest firstSeen on the oldest
  python3 -c '
import json,sys
n=int(sys.argv[2])
rows=[{"name":f"a-{i:02d}","caseOf":"alert-deep-health","caseSubject":"a","firstSeen":f"2026-11-{i+1:02d}T00:00:00Z","lastSeen":f"2026-12-12T10:{i:02d}:00Z","stillTrue":True} for i in range(n)]
rows.append({"name":"b-0","caseOf":"alert-deep-health","caseSubject":"b","firstSeen":"2026-12-01T00:00:00Z","lastSeen":"2026-12-12T09:00:00Z","stillTrue":True})
json.dump(rows,open(sys.argv[1],"w"))' "$T/rows.json" "$1"
}
CASE="$CHORUS_ROOT/platform/scripts/alert-case"
open_of() { python3 -c 'import json,sys;print(sorted(r["name"] for r in json.load(open(sys.argv[1])) if not r.get("caseClosedAt") and r["caseSubject"]==sys.argv[2]))' "$T/rows.json" "$1"; }
first_of() { python3 -c 'import json,sys;print({r["name"]:r.get("firstSeen") for r in json.load(open(sys.argv[1]))}[sys.argv[2]])' "$T/rows.json" "$1"; }

@test "a firing drains its condition's duplicates: the newest stays open with the oldest firstSeen" {
  dup_fixture 5
  run "$CASE" open deep-health a silas "a down"
  test "$status" -eq 0
  echo "$output" | grep -qF "closed 4 duplicate(s)"
  test "$(open_of a)" = "['a-04']"
  test "$(first_of a-04)" = "2026-11-01T00:00:00Z"
  test "$(open_of b)" = "['b-0']"                  # another subject's case is not touched
}

@test "the drain is bounded per call and finishes over calls; the age survives each step" {
  dup_fixture 7
  export ALERT_CASE_DRAIN=2
  "$CASE" open deep-health a silas "a down"
  test "$(open_cases)" -eq 6                       # 7+1 open, 2 closed
  "$CASE" open deep-health a silas "a down"
  "$CASE" open deep-health a silas "a down"
  "$CASE" open deep-health a silas "a down"
  test "$(open_cases)" -eq 2                       # one for a, one for b
  test "$(python3 -c 'import json,sys;print(sum(1 for r in json.load(open(sys.argv[1])) if r["caseSubject"]=="a" and not r.get("caseClosedAt")))' "$T/rows.json")" -eq 1
}

@test "a clear closes every open case of the condition it reads" {
  dup_fixture 3
  run "$CASE" close deep-health a
  test "$status" -eq 0
  test "$(open_of a)" = "[]"
}

@test "NEGATIVE PROOF: without the drain the duplicates stay open" {
  dup_fixture 5
  sed 's/^      for d in \$dups; do$/      for d in ; do/' "$CASE" > "$W/nodrain"; chmod +x "$W/nodrain"
  test "$(grep -cF 'for d in $dups' "$W/nodrain")" -eq 0
  "$W/nodrain" open deep-health a silas "a down"
  test "$(open_cases)" -eq 6
}

@test "NEGATIVE PROOF: without the dating the kept case loses the condition's age" {
  dup_fixture 5
  sed 's/^if sys.argv\[3\]: b\["firstSeen"\]=sys.argv\[3\]$/pass/' "$CASE" > "$W/nodate"; chmod +x "$W/nodate"
  test "$(grep -cF 'b["firstSeen"]=sys.argv[3]' "$W/nodate")" -eq 0
  "$W/nodate" open deep-health a silas "a down"
  test "$(first_of a-04)" = "2026-11-05T00:00:00Z"
}

@test "a clear is bounded too: with 60 duplicates one close writes DRAIN+1 and says how many remain" {
  dup_fixture 60
  run "$CASE" close deep-health a
  test "$status" -eq 0
  test "$(python3 -c 'import json,sys;print(sum(1 for r in json.load(open(sys.argv[1])) if r.get("caseClosedAt")))' "$T/rows.json")" -eq 11
  echo "$output" | grep -qF "closed 11 case(s)"
  echo "$output" | grep -qF "at least 11 still open"
  ALERT_CASE_DRAIN=100 run "$CASE" close deep-health a
  echo "$output" | grep -qF "closed 49 case(s)"
  echo "$output" | grep -qF "; 0 still open"
}

@test "NEGATIVE PROOF: closing only last run's failures (the old loop) never closes the backlog" {
  dup_fixture 30
  mkdir -p "$W/old"; ln -s "$CHORUS_ROOT/platform/scripts/lib" "$W/old/lib"; ln -s "$CHORUS_ROOT/platform/scripts/cards" "$W/old/cards"
  python3 - "$DEEP_HEALTH" "$W/old/deep-health.sh" <<'PY'
import sys
t=open(sys.argv[1]).read()
new='  done <<< "$(printf \'%s\\n\' "$_open" | sort -u)"'
assert t.count(new)==1, "the drain loop moved: this proof proves nothing"
open(sys.argv[2],"w").write(t.replace(new,'  done <<< "$LAST"'))
PY
  chmod +x "$W/old/deep-health.sh"
  export HEALTH_ALERT_CASE="$CASE"
  "$W/old/deep-health.sh" >/dev/null 2>&1 || true  # one run: the new loop would close 11 here
  test "$(python3 -c 'import json,sys;print(sum(1 for r in json.load(open(sys.argv[1])) if r["caseSubject"]=="a" and not r.get("caseClosedAt")))' "$T/rows.json")" -eq 30
}

@test "a duplicate closes as a duplicate, naming the kept case, never as measured fixed" {
  dup_fixture 3
  "$CASE" open deep-health a silas "a down"
  python3 -c 'import json,sys;r={x["name"]:x for x in json.load(open(sys.argv[1]))};assert r["a-00"]["caseCause"]=="duplicate of a-02",r["a-00"]' "$T/rows.json"
}

@test "a clear closes the newest as the condition fixed, the rest as its duplicates" {
  dup_fixture 3
  "$CASE" close deep-health a
  python3 -c '
import json,sys
r={x["name"]:x for x in json.load(open(sys.argv[1]))}
assert not r["a-02"].get("caseCause","").startswith("duplicate"), r["a-02"]
assert r["a-00"]["caseCause"]=="duplicate of a-02", r["a-00"]' "$T/rows.json"
}

# the shipped healthy-path block (no failures this run), read from deep-health.sh and run alone
# under its own set -euo pipefail, then a marker: the block must end 0 (code review, #4085 run 8)
healthy_block() { python3 - "$1" <<'PY'
import sys
t=open(sys.argv[1]).read()
s=t.index('if [ ${#FAILURES[@]} -eq 0 ]; then'); e=t.index('if [ "$STATUS" = "healthy" ]; then', s)
print(t[s:e])
PY
}
run_healthy() {  # $1 = the script to read the block from; the open list is empty
  { echo 'set -euo pipefail'; echo 'FAILURES=()'; healthy_block "$1"; echo 'echo REACHED'; } > "$W/block.sh"
  printf '#!/bin/sh\nexit 0\n' > "$W/ac-empty"; chmod +x "$W/ac-empty"
  : > "$W/state.txt"
  HEALTH_ALERT_CASE="$W/ac-empty" HEALTH_STATE_FILE="$W/state.txt" CHORUS_ROOT="$CHORUS_ROOT" bash "$W/block.sh"
}

@test "a healthy run with no open cases and an empty state file ends 0 (the summary is reached)" {
  run run_healthy "$DEEP_HEALTH"
  test "$status" -eq 0
  test "$output" = "REACHED"
}

@test "NEGATIVE PROOF: the && form of the loop and the state-file clear kills that healthy run" {
  python3 - "$DEEP_HEALTH" "$W/dh-and.sh" <<'PY'
import sys
t=open(sys.argv[1]).read()
new='      if [ -n "$gone" ]; then "$_ac" close deep-health "$gone" >/dev/null || echo "deep-health: could not close the case for: $gone" >&2; fi'
assert t.count(new)==1, "the healthy loop moved: this proof proves nothing"
t=t.replace(new,'      [ -n "$gone" ] && { "$_ac" close deep-health "$gone" >/dev/null || echo "deep-health: could not close the case for: $gone" >&2; }')
new2='    if [ -s "$_sf" ]; then : > "$_sf"; fi'
assert t.count(new2)==1, "the state-file clear moved"
open(sys.argv[2],"w").write(t.replace(new2,'    [ -s "$_sf" ] && : > "$_sf"'))
PY
  run run_healthy "$W/dh-and.sh"
  test "$status" -ne 0
  test "$output" != "REACHED"
}
