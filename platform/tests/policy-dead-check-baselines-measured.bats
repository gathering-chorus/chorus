#!/usr/bin/env bats
# @test-type: contract — reads the policy plan and dry-runs land-5059-rows against a fake door; no store, no network.
# @domain: policies
# @card: #5059
# @owner: silas
#
# #5059 AC4 — each of the three rewritten checks carries the count measured on 2026-12-02 as its
# baseline, and its row says so, so the first nonzero count is the baseline and not a red sensor.

# Shared setup, named so a change to it runs this suite: platform/tests/5059-helpers.bash
load 5059-helpers
LAND="$ROOT/platform/scripts/land-5059-rows"

# exits 1 naming any of the three whose baseline is not the "baseline N" its comment states
stated_matches() {
  python3 - "$1" <<'PY'
import json, re, sys
want = {"one-home-per-subject": "113", "step-implemented": "0", "qual-stdout-to-loki-no-log-files": "236"}
bad = []
for r in json.load(open(sys.argv[1])):
    if r["name"] in want:
        m = re.search(r"Measured 2026-12-02: .*?baseline (\d+)\.", r["comment"])
        if not m or m.group(1) != r["baseline"] or r["baseline"] != want[r["name"]]:
            bad.append(r["name"])
print(bad); sys.exit(1 if bad else 0)
PY
}

@test "each baseline is the measured count, stated on the row" {
  run stated_matches "$CHECKS"
  [ "$status" -eq 0 ] || { echo "$output"; return 1; }
}

@test "negative proof: a baseline that differs from the stated count is caught" {
  python3 -c "
import json; r=json.load(open('$CHECKS'))
[x.__setitem__('baseline','0') for x in r if x['name']=='one-home-per-subject']
json.dump(r, open('$BATS_TEST_TMPDIR/bad.json','w'))"
  run stated_matches "$BATS_TEST_TMPDIR/bad.json"
  [ "$status" -eq 1 ] || return 1
  [[ "$output" == *"one-home-per-subject"* ]] || return 1
}

@test "the land changes exactly the three rows plus the folded domain-properties-declared, and writes nothing on a dry run" {
  python3 -c "
import json
live = [{'name': n, 'baseline': '0', 'checkSpec': 'old'} for n in ('one-home-per-subject','step-implemented','qual-stdout-to-loki-no-log-files','domain-properties-declared','edge-follows-node')]
json.dump({'policies': live}, open('$BATS_TEST_TMPDIR/live.json','w'))"
  printf '#!/bin/sh\necho "$*" >> %s/runner.log\n' "$BATS_TEST_TMPDIR" > "$BATS_TEST_TMPDIR/runner"; chmod +x "$BATS_TEST_TMPDIR/runner"
  LAND_LIVE_JSON="$BATS_TEST_TMPDIR/live.json" CHORUS_RUNNER="$BATS_TEST_TMPDIR/runner" run python3 "$LAND"
  [ "$status" -eq 0 ] || { echo "$output"; return 1; }
  [[ "$output" == *"0 add, 4 change, 0 delete"* ]] || { echo "$output"; return 1; }
  [[ "$output" != *"edge-follows-node"* ]] || return 1
  [ ! -f "$BATS_TEST_TMPDIR/runner.log" ] || return 1
}

@test "negative proof: an unreadable door is exit 2 and no plan" {
  LAND_LIVE_JSON="$BATS_TEST_TMPDIR/nope.json" run python3 "$LAND"
  [ "$status" -eq 2 ] || return 1
}
