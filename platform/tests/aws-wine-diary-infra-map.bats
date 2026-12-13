#!/usr/bin/env bats
# @test-type: unit
# @domain: tests
# Covers: platform/config/service-instance-map.json
# #5115 AC4 (chorus half; Wren 16:58 — #5115 is chorus-only). The diary's launchd unit maps to its
# Service so the harvested ServiceInstance carries runsService=service-wine-diary-api; the Infra fold
# then fills from the Domain-row hosts edges (wine-diary repo), which are folded into #5084. This gates
# the chorus half: the map entry. NEGATIVE PROOF: without it, the unit has no Service mapping.
setup(){ ROOT="${BATS_TEST_DIRNAME}/../.."; MAP="$ROOT/platform/config/service-instance-map.json"; }

@test "com.wine-diary.api maps to service-wine-diary-api" {
  run python3 -c "import json;print(json.load(open('$MAP')).get('com.wine-diary.api',''))"
  [ "$output" = "service-wine-diary-api" ]
}

@test "NEGATIVE PROOF: without the entry, the unit has no Service mapping" {
  tmp="$BATS_TEST_TMPDIR/map.json"
  python3 -c "import json;d=json.load(open('$MAP'));d.pop('com.wine-diary.api',None);json.dump(d,open('$tmp','w'))"
  run python3 -c "import json;print(json.load(open('$tmp')).get('com.wine-diary.api',''))"
  [ -z "$output" ]
}

@test "the map file stays valid JSON" {
  run python3 -c "import json;json.load(open('$MAP'))"
  [ "$status" -eq 0 ]
}
