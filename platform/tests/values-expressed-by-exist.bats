#!/usr/bin/env bats
# @test-type: unit — the rows plan against a fixture of the door (LAND_LIVE_JSON); dry run, no store,
# no network, the runner is never called
# @domain: principles
# @card: #5047 AC1 · owner: wren
# Covers: platform/scripts/land-5047-rows
# What Jeff sees: every principle a value says it is expressed by is one the principles API
# serves. On 2026-11-30 15 of the 20 links named XP principles that #4358 removed; Jeff said drop.
# The rows live in the store (#4432); roles/wren/ontology/values-4006.ttl is their August seed, loaded by
# nothing, and is left as it is: changing it makes the model pipeline load it as model (run 2, 13:40).

setup() {
  ROOT="$(cd "$BATS_TEST_DIRNAME/../.." && pwd)"
  S="$ROOT/platform/scripts/land-5047-rows"
  T="$BATS_TEST_TMPDIR"
}

# the door as it stood on 2026-11-30 11:47, cut to two values and three principles
today() {
  cat > "$T/live.json" <<'EOF'
{"principles": [{"name": "hemenway-connect"}, {"name": "hemenway-observe"}, {"name": "hemenway-get-a-yield"}],
 "values": [
  {"name": "xp-value-communication", "expressedBy": ["hemenway-connect", "xp-flow", "xp-humanity", "xp-reflection"]},
  {"name": "xp-value-feedback", "expressedBy": ["hemenway-observe", "xp-failure", "xp-improvement", "xp-quality"]}
 ]}
EOF
  export LAND_LIVE_JSON="$T/live.json"
}

# the same door once the land has run
fixed() {
  cat > "$T/live.json" <<'EOF'
{"principles": [{"name": "hemenway-connect"}, {"name": "hemenway-observe"}],
 "values": [
  {"name": "xp-value-communication", "expressedBy": "hemenway-connect"},
  {"name": "xp-value-courage", "expressedBy": "chorus:hemenway-connect"},
  {"name": "xp-value-feedback", "expressedBy": ["https://jeffbridwell.com/chorus#hemenway-observe"]}
 ]}
EOF
  export LAND_LIVE_JSON="$T/live.json"
}

@test "AC1: the plan keeps each value's living principle and drops the removed ones, nothing written" {
  today
  run python3 "$S"
  [ "$status" -eq 0 ] || { echo "$output"; return 1; }
  echo "$output" | grep -qF 'CHANGE values/xp-value-communication  {"expressedBy": ["hemenway-connect"]}' || { echo "$output"; return 1; }
  echo "$output" | grep -qF 'CHANGE values/xp-value-feedback  {"expressedBy": ["hemenway-observe"]}' || { echo "$output"; return 1; }
  echo "$output" | grep -qF '0 add, 2 change, 0 delete' || { echo "$output"; return 1; }
  echo "$output" | grep -qF 'nothing written (dry run)' || { echo "$output"; return 1; }
}

@test "AC1: once the land has run there is nothing left to write, whichever way the door spells a link" {
  fixed
  run python3 "$S"
  [ "$status" -eq 0 ] || { echo "$output"; return 1; }
  echo "$output" | grep -qF '0 add, 0 change, 0 delete' || { echo "$output"; return 1; }
}

@test "AC1: --check passes on a door where every link names a served principle" {
  fixed
  run python3 "$S" --check
  [ "$status" -eq 0 ] || { echo "$output"; return 1; }
  echo "$output" | grep -qF '0 dead of 3 links on 3 values' || { echo "$output"; return 1; }
}

@test "AC1 NEGATIVE: --check fails on a value naming a principle that does not exist, and names it" {
  today
  run python3 "$S" --check
  [ "$status" -eq 1 ] || { echo "status $status"; echo "$output"; return 1; }
  echo "$output" | grep -qF 'DEAD   values/xp-value-communication -> xp-flow' || { echo "$output"; return 1; }
  echo "$output" | grep -qF '6 dead of 8 links on 2 values' || { echo "$output"; return 1; }
}

@test "AC1 NEGATIVE: a value whose every link is dead stops the plan (a value needs one principle), nothing planned" {
  cat > "$T/live.json" <<'EOF'
{"principles": [{"name": "hemenway-connect"}],
 "values": [{"name": "xp-value-courage", "expressedBy": ["xp-failure", "xp-reflection"]}]}
EOF
  LAND_LIVE_JSON="$T/live.json" run python3 "$S"
  [ "$status" -eq 2 ] || { echo "status $status"; echo "$output"; return 1; }
  echo "$output" | grep -qF 'xp-value-courage' || { echo "$output"; return 1; }
  ! echo "$output" | grep -q '^CHANGE' || return 1
}

@test "AC1 NEGATIVE: a door serving no principles is unreadable, not a reason to drop every link" {
  cat > "$T/live.json" <<'EOF'
{"principles": [], "values": [{"name": "xp-value-courage", "expressedBy": ["hemenway-connect"]}]}
EOF
  LAND_LIVE_JSON="$T/live.json" run python3 "$S" --check
  [ "$status" -eq 2 ] || { echo "status $status"; echo "$output"; return 1; }
  echo "$output" | grep -qF 'the door serves no principle' || { echo "$output"; return 1; }
  LAND_LIVE_JSON="$T/live.json" run python3 "$S"
  [ "$status" -eq 2 ] || { echo "status $status"; echo "$output"; return 1; }
  ! echo "$output" | grep -q '^CHANGE' || return 1
}

@test "AC1 NEGATIVE: --check fails on a value with no link at all, and refuses to run beside --apply" {
  cat > "$T/live.json" <<'EOF'
{"principles": [{"name": "hemenway-connect"}],
 "values": [{"name": "xp-value-courage", "expressedBy": ""}, {"name": "xp-value-respect", "expressedBy": "hemenway-connect"}]}
EOF
  LAND_LIVE_JSON="$T/live.json" run python3 "$S" --check
  [ "$status" -eq 1 ] || { echo "status $status"; echo "$output"; return 1; }
  echo "$output" | grep -qF 'NOLINK values/xp-value-courage' || { echo "$output"; return 1; }
  LAND_LIVE_JSON="$T/live.json" run python3 "$S" --check --apply
  [ "$status" -eq 2 ] || { echo "status $status"; echo "$output"; return 1; }
  echo "$output" | grep -qF 'takes no other flag' || { echo "$output"; return 1; }
}
