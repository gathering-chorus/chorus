#!/usr/bin/env bats
# @test-type: unit — the rows plan against a fixture of the door (LAND_LIVE_JSON) and the werk's own
# value and principle sources; dry run, no store, no network, the runner is never called
# @domain: principles
# @card: #5047 AC1 · owner: wren
# Covers: platform/scripts/land-5047-rows
# What Jeff sees: every principle a value says it is expressed by is one the principles API
# serves. On 2026-11-30 15 of the 20 links named XP principles that #4358 removed; Jeff said drop.

setup() {
  ROOT="$(cd "$BATS_TEST_DIRNAME/../.." && pwd)"
  S="$ROOT/platform/scripts/land-5047-rows"
  T="$BATS_TEST_TMPDIR"
  VALUES="$ROOT/roles/wren/ontology/values-4006.ttl"
  PRINCIPLES="$ROOT/roles/wren/ontology/principles-instances-3749.ttl"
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
  {"name": "xp-value-feedback", "expressedBy": ["https://jeffbridwell.com/chorus#hemenway-observe"]}
 ]}
EOF
  export LAND_LIVE_JSON="$T/live.json"
}

# the principles a values file links to that the principles file does not define, one per line
dead_in_source() {
  riot --output=nt "$PRINCIPLES" | grep -F '<https://jeffbridwell.com/chorus#Principle> .' | sed 's/^<[^#]*#\([^>]*\)>.*/\1/' | sort -u > "$T/served"
  riot --output=nt "$1" | grep -F '<https://jeffbridwell.com/chorus#expressedBy>' | sed 's/.*#\([^>]*\)> \.$/\1/' | sort -u > "$T/linked"
  [ -s "$T/served" ] || { echo "no principle read from $PRINCIPLES"; return 2; }
  [ -s "$T/linked" ] || { echo "no expressedBy link read from $1"; return 2; }
  comm -13 "$T/served" "$T/linked"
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
  echo "$output" | grep -qF '0 dead of 2 links on 2 values' || { echo "$output"; return 1; }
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

@test "AC1: the values source in the repo links only to principles the principles source defines" {
  run dead_in_source "$VALUES"
  [ "$status" -eq 0 ] || { echo "$output"; return 1; }
  [ -z "$output" ] || { echo "dead links in $VALUES:"; echo "$output"; return 1; }
  # all five values still hold a link (ValueShape: at least one)
  [ "$(riot --output=nt "$VALUES" | grep -cF '<https://jeffbridwell.com/chorus#expressedBy>')" -eq 5 ]
}

@test "AC1 NEGATIVE: the source check names a removed principle when a value links to one" {
  sed 's/chorus:expressedBy chorus:hemenway-connect ;/chorus:expressedBy chorus:hemenway-connect , chorus:xp-flow ;/' "$VALUES" > "$T/bad.ttl"
  ! cmp -s "$VALUES" "$T/bad.ttl" || { echo "the fixture did not change the file"; return 1; }
  run dead_in_source "$T/bad.ttl"
  [ "$status" -eq 0 ] || { echo "$output"; return 1; }
  [ "$output" = "xp-flow" ] || { echo "got: $output"; return 1; }
}
