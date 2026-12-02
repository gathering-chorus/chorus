#!/usr/bin/env bats
# @test-type: unit — the model file or the rows plan against a fixture of the door (LAND_LIVE_JSON);
# dry run, no store, no network, the runner is never called
# @domain: principles
# @card: #5056 AC2 · owner: wren
# Covers: platform/scripts/land-5056-rows
# What Jeff sees on the principles page: principles' own design doc, registered as a row and linked from its Domain row;
# and no hand-written fold note left standing in for a fold (AC4's row write rides the same change).
# Shared setup, named so a change to it runs this suite: platform/tests/5056-helpers.bash

load 5056-helpers

setup() { setup_5056; }

@test "AC2: on today's door the plan adds the design doc, then links principles to its own doc and removes the notes" {
  door_before
  run python3 "$S"
  [ "$status" -eq 0 ] || { echo "$output"; return 1; }
  echo "$output" | grep -q '^ADD    documents/domain-design-principles  ' || { echo "$output"; return 1; }
  echo "$output" | grep -qF 'CHANGE domains/principles  {"foldNote": null, "hasDesignDoc": "domain-design-principles"}' || { echo "$output"; return 1; }
  echo "$output" | grep -qF ', 1 change, 0 delete' || { echo "$output"; return 1; }
  echo "$output" | grep -qF 'nothing written (dry run)' || { echo "$output"; return 1; }
  # the document is written before the link that names it
  doc=$(echo "$output" | grep -n '^ADD    documents/' | cut -d: -f1); link=$(echo "$output" | grep -n '^CHANGE domains/principles' | cut -d: -f1)
  [ "$doc" -lt "$link" ] || { echo "the link (line $link) is planned before its document (line $doc)"; return 1; }
}

@test "AC2: once the land has run the document and the link are not written again" {
  door_after
  run python3 "$S"
  [ "$status" -eq 0 ] || { echo "$output"; return 1; }
  echo "$output" | grep -q '^SAME   documents/domain-design-principles' || { echo "$output"; return 1; }
  echo "$output" | grep -q '^SAME   domains/principles' || { echo "$output"; return 1; }
  echo "$output" | grep -qF '0 add, 0 change, 0 delete' || { echo "$output"; return 1; }
}

@test "AC2: the design doc the row names is in the repo, and says what the domain is now and what is next" {
  f="$ROOT/platform/api/public/loom/principles-domain-design.html"
  [ -s "$f" ] || { echo "missing $f"; return 1; }
  grep -q '<h2>Now</h2>' "$f" || return 1
  grep -q '<h2>Next</h2>' "$f" || return 1
}

@test "AC4: a principles row that carries no fold note is not written for one" {
  cat > "$T/live.json" <<'JSON'
{"businessdecisions": [], "documents": [], "domains": [{"name": "principles", "hasDesignDoc": "document-loom-subproduct-design"}]}
JSON
  LAND_LIVE_JSON="$T/live.json" run python3 "$S"
  [ "$status" -eq 0 ] || { echo "$output"; return 1; }
  echo "$output" | grep -qF 'CHANGE domains/principles  {"hasDesignDoc": "domain-design-principles"}' || { echo "$output"; return 1; }
  ! echo "$output" | grep -q 'foldNote' || return 1
}

@test "AC2 NEGATIVE: a door that already holds the document but still links Loom's is not called done: the link is still planned" {
  door_after
  python3 - "$T/live.json" <<'PY'
import json, sys
d = json.load(open(sys.argv[1]))
d["domains"][0]["hasDesignDoc"] = "document-loom-subproduct-design"
json.dump(d, open(sys.argv[1], "w"))
PY
  run python3 "$S"
  [ "$status" -eq 0 ] || { echo "$output"; return 1; }
  echo "$output" | grep -q '^SAME   documents/domain-design-principles' || { echo "$output"; return 1; }
  echo "$output" | grep -qF 'CHANGE domains/principles  {"hasDesignDoc": "domain-design-principles"}' || { echo "$output"; return 1; }
  echo "$output" | grep -qF '0 add, 1 change, 0 delete' || { echo "$output"; return 1; }
}
