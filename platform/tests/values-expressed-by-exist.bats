#!/usr/bin/env bats
# @test-type: unit — the rows plan against a fixture of the door (LAND_LIVE_JSON) and the two files
# the land ships; dry run, no store, no network, the runner is never called
# @domain: principles
# @card: #5047 AC1 · owner: wren
# Covers: platform/scripts/land-5047-rows
# What Jeff sees: every principle a value says it is expressed by is one the principles API
# serves. On 2026-11-30 15 of the 20 links named XP principles that #4358 removed; Jeff said drop.
# The first land (14:08) could not change the rows: the door 404s a Value keyed bare. Silas, 14:39:
# re-key. The model deploy retires the five bare rows (model-retirements.jsonl) and this script
# adds them as chorus:value-<name> (designing/domains/values/values-5047.json).
# roles/wren/ontology/values-4006.ttl is the rows' August seed, loaded by nothing, left as it is:
# changing it makes the model pipeline load it as model (run 2, 13:40).

setup() {
  ROOT="$(cd "$BATS_TEST_DIRNAME/../.." && pwd)"
  S="$ROOT/platform/scripts/land-5047-rows"
  PLAN="$ROOT/designing/domains/values/values-5047.json"
  RETIRE="$ROOT/designing/schemas/model-retirements.jsonl"
  T="$BATS_TEST_TMPDIR"
  export LAND_LIVE_JSON="$T/live.json"
}

# a door fixture: $1 = which values it serves (old | new | none), $2.. = principles to leave out
door() {
  python3 - "$PLAN" "$T/live.json" "$@" <<'PY'
import json, sys
plan, out, which, gone = json.load(open(sys.argv[1])), sys.argv[2], sys.argv[3], set(sys.argv[4:])
principles = sorted({l for r in plan for l in r["expressedBy"]} - gone)
if which == "old":    # as the door stood on 2026-11-30 11:47: bare names, three dead links each
    values = [{"name": "xp-value-" + r["name"], "label": r["label"], "comment": r["comment"],
               "expressedBy": r["expressedBy"] + ["xp-flow", "xp-humanity", "xp-reflection"]} for r in plan]
elif which == "new":  # once the land has run; a single link is served as a scalar
    values = [{"name": r["name"], "label": r["label"], "comment": r["comment"], "expressedBy": r["expressedBy"][0]} for r in plan]
else:
    values = []
json.dump({"principles": [{"name": p} for p in principles], "values": values}, open(out, "w"))
PY
}

# the subjects card 5047 retires from the values graph in a retirements file, one per line, sorted
retired() {
  python3 - "$1" <<'PY'
import json, sys
rows = [json.loads(l) for l in open(sys.argv[1]) if l.strip()]
for s in sorted(r["retire_subject"].rsplit("#", 1)[-1] for r in rows
                if r.get("card") == "5047" and r.get("graph") == "urn:chorus:domains:values"):
    print(s)
PY
}

@test "AC1: on today's door the plan adds the five values under names the door can find, one living principle each, nothing written" {
  door old
  run python3 "$S"
  [ "$status" -eq 0 ] || { echo "$output"; return 1; }
  for v in communication courage feedback respect simplicity; do
    echo "$output" | grep -q "^ADD    values/$v  " || { echo "no ADD for $v"; echo "$output"; return 1; }
  done
  ! echo "$output" | grep -q 'values/xp-' || { echo "a bare name is in the plan"; echo "$output"; return 1; }
  # the printed plan cuts a row at 160 characters, so the links are read from the plan file the
  # script writes from: one link per value, and the first test of the negatives proves a link
  # the door does not serve stops the plan
  links=$(python3 -c 'import json,sys; print("\n".join(l for r in json.load(open(sys.argv[1])) for l in r["expressedBy"]))' "$PLAN")
  [ "$(echo "$links" | grep -c .)" -eq 5 ] || { echo "$links"; return 1; }
  ! echo "$links" | grep -q '^xp-' || { echo "a removed principle is in the plan"; echo "$links"; return 1; }
  echo "$output" | grep -qF '5 add, 0 change, 0 delete' || { echo "$output"; return 1; }
  echo "$output" | grep -qF 'nothing written (dry run)' || { echo "$output"; return 1; }
}

@test "AC1: the same plan on the door the model deploy leaves (bare rows retired, none served yet)" {
  door none
  run python3 "$S"
  [ "$status" -eq 0 ] || { echo "$output"; return 1; }
  echo "$output" | grep -qF '5 add, 0 change, 0 delete' || { echo "$output"; return 1; }
}

@test "AC1: once the land has run there is nothing left to write" {
  door new
  run python3 "$S"
  [ "$status" -eq 0 ] || { echo "$output"; return 1; }
  echo "$output" | grep -qF '0 add, 0 change, 0 delete; 5 same' || { echo "$output"; return 1; }
}

@test "AC1 NEGATIVE: a planned link to a principle the door does not serve stops the plan, nothing planned" {
  door none hemenway-observe
  run python3 "$S"
  [ "$status" -eq 2 ] || { echo "status $status"; echo "$output"; return 1; }
  echo "$output" | grep -qF 'values/feedback would link to no served principle (hemenway-observe)' || { echo "$output"; return 1; }
  ! echo "$output" | grep -q '^ADD' || return 1
}

@test "AC1 NEGATIVE: a door serving no principles is unreadable, not a reason to write or to call links dead" {
  echo '{"principles": [], "values": [{"name": "courage", "expressedBy": ["hemenway-connect"]}]}' > "$T/live.json"
  run python3 "$S"
  [ "$status" -eq 2 ] || { echo "status $status"; echo "$output"; return 1; }
  ! echo "$output" | grep -q '^ADD' || return 1
  run python3 "$S" --check
  [ "$status" -eq 2 ] || { echo "status $status"; echo "$output"; return 1; }
  echo "$output" | grep -qF 'the door serves no principle' || { echo "$output"; return 1; }
}

@test "AC1: --check passes on the door the land leaves: every link names a served principle" {
  door new
  run python3 "$S" --check
  [ "$status" -eq 0 ] || { echo "$output"; return 1; }
  echo "$output" | grep -qF '0 dead of 5 links on 5 values' || { echo "$output"; return 1; }
}

@test "AC1 NEGATIVE: --check fails on today's door and names each dead link" {
  door old
  run python3 "$S" --check
  [ "$status" -eq 1 ] || { echo "status $status"; echo "$output"; return 1; }
  echo "$output" | grep -qF 'DEAD   values/xp-value-communication -> xp-flow' || { echo "$output"; return 1; }
  echo "$output" | grep -qF '15 dead of 20 links on 5 values' || { echo "$output"; return 1; }
  ! echo "$output" | grep -q '^NOLINK' || return 1
}

@test "AC1 NEGATIVE: --check fails on a value with no link at all, reads every spelling of a link, and refuses to run beside --apply" {
  cat > "$T/live.json" <<'EOF'
{"principles": [{"name": "hemenway-connect"}],
 "values": [{"name": "courage", "expressedBy": ""},
            {"name": "respect", "expressedBy": "chorus:hemenway-connect"},
            {"name": "feedback", "expressedBy": ["https://jeffbridwell.com/chorus#hemenway-connect"]}]}
EOF
  run python3 "$S" --check
  [ "$status" -eq 1 ] || { echo "status $status"; echo "$output"; return 1; }
  echo "$output" | grep -qF 'NOLINK values/courage' || { echo "$output"; return 1; }
  echo "$output" | grep -qF '0 dead of 2 links on 3 values; 1 with no link' || { echo "$output"; return 1; }
  run python3 "$S" --check --apply
  [ "$status" -eq 2 ] || { echo "status $status"; echo "$output"; return 1; }
  echo "$output" | grep -qF 'takes no other flag' || { echo "$output"; return 1; }
}

@test "AC1: the land retires exactly the five bare rows the plan adds back, and never a row it adds" {
  run retired "$RETIRE"
  [ "$status" -eq 0 ] || { echo "$output"; return 1; }
  want=$(python3 -c 'import json,sys; print("\n".join(sorted("xp-value-" + r["name"] for r in json.load(open(sys.argv[1])))))' "$PLAN")
  [ "$output" = "$want" ] || { echo "retired:"; echo "$output"; echo "planned:"; echo "$want"; return 1; }
  [ "$(echo "$output" | grep -c .)" -eq 5 ] || return 1
  ! echo "$output" | grep -q '^value-' || return 1
}

@test "AC1 NEGATIVE: a retirements file missing one of the five is seen as different from the plan" {
  grep -v 'chorus#xp-value-respect"' "$RETIRE" > "$T/short.jsonl"
  ! cmp -s "$RETIRE" "$T/short.jsonl" || { echo "the fixture did not change the file"; return 1; }
  run retired "$T/short.jsonl"
  [ "$status" -eq 0 ] || { echo "$output"; return 1; }
  [ "$(echo "$output" | grep -c .)" -eq 4 ] || { echo "$output"; return 1; }
  ! echo "$output" | grep -q 'xp-value-respect' || return 1
}
