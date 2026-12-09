#!/usr/bin/env bats
# @test-type: unit
# @domain: security — the systems of record the nightly backs up
# #5108 AC1 — the store map names the live Wine Diary's backups folder for the nightly (a tar
# entry the existing files-backup ships to Bedroom), and no longer the retired Fuseki
# /wine-diary dataset or the old photo folder, which held none of the live data.

MAP="${BATS_TEST_DIRNAME}/../config/store-map.json"

# check MAP — prints what is wrong with the Wine Diary entries; silent when right
check() {
  python3 -I - "$1" <<'PY'
import json, sys
st = json.load(open(sys.argv[1]))["stores"]
by = {s["name"]: s for s in st}
for gone in ("fuseki-wine-diary", "wine-diary-photos"):
    if gone in by: print(f"retired entry still mapped: {gone}")
b = by.get("wine-diary-backups")
if not b: print("the Wine Diary backup is missing from the store map"); sys.exit()
v = b["match"].get("value", "")
if not (v.startswith("/") and v.endswith("/wine-diary/backups")): print(f"not the wine-diary account's backups folder: {v}")
if b.get("backup") != "tar" or b.get("role") != "systemOfRecord": print("not marked for the nightly tar")
if b.get("backupMinBytes", 0) < 18000000: print(f"floor {b.get('backupMinBytes')} is under the measured 18 MB")
if not b.get("backupMaxAgeHours"): print("no maximum age: a stopped api would still look backed up")
PY
}

@test "the store map ships the live Wine Diary backups folder and nothing retired" {
  run check "$MAP"
  [ "$status" -eq 0 ]
  [ -z "$output" ] || { echo "$output"; false; }
}

@test "NEGATIVE PROOF — with the entry removed, the check reports the Wine Diary backup missing" {
  python3 -I -c 'import json,sys; d=json.load(open(sys.argv[1])); d["stores"]=[s for s in d["stores"] if s["name"]!="wine-diary-backups"]; json.dump(d,open(sys.argv[2],"w"))' "$MAP" "$BATS_TEST_TMPDIR/map.json"
  run check "$BATS_TEST_TMPDIR/map.json"
  echo "$output" | grep -q "missing from the store map"
}

@test "NEGATIVE PROOF — a retired entry put back is reported" {
  python3 -I -c 'import json,sys; d=json.load(open(sys.argv[1])); d["stores"].append({"name":"fuseki-wine-diary","match":{}}); json.dump(d,open(sys.argv[2],"w"))' "$MAP" "$BATS_TEST_TMPDIR/map.json"
  run check "$BATS_TEST_TMPDIR/map.json"
  echo "$output" | grep -q "retired entry still mapped: fuseki-wine-diary"
}
