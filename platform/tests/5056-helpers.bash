# @domain: principles
# #5056 — shared setup for the principles-page suites: the row script, its plan, the model
# files, and fixtures of the door before and after the land.
setup_5056() {
  ROOT="$(cd "$BATS_TEST_DIRNAME/../.." && pwd)"
  S="$ROOT/platform/scripts/land-5056-rows"
  PLAN="$ROOT/designing/domains/decisions/decisions-5056.json"
  MODEL="$ROOT/roles/silas/ontology/chorus.ttl"
  SHAPE="$ROOT/roles/wren/ontology/decisions-5056.ttl"
  T="$BATS_TEST_TMPDIR"
  C="https://jeffbridwell.com/chorus#"
}

# the domains that read a domain, by the model file's consumes edges, one per line
readers_of() {  # $1 model ttl, $2 domain
  riot --output=nt "$1" | grep -F "<${C}consumes> <${C}$2> ." | sed "s|^<${C}\([^>]*\)>.*|\1|" | sort -u
}

# the door as it stood on 2026-11-30 16:48: no decision rows, no design doc, Loom's link, three notes
door_before() {
  cat > "$T/live.json" <<'JSON'
{"businessdecisions": [], "documents": [],
 "domains": [{"name": "principles", "ownedBy": "principal-wren", "hasDesignDoc": "document-loom-subproduct-design",
              "foldNote": ["Decisions: 0 because none carries hasDomain", "Infrastructure: 0 because no environment row", "Services: no Service row names it yet"]}]}
JSON
  export LAND_LIVE_JSON="$T/live.json"
}

# the door once the land has run, built from the plan file
door_after() {
  python3 - "$PLAN" "$T/live.json" "$S" <<'PY'
import json, sys
plan = json.load(open(sys.argv[1]))
rows = None  # built below from the script's own FIELDS, so the fixture cannot drift from it
# the document row exactly as the script plans it (its own DESIGN_DOC), so the two cannot drift
import importlib.machinery, importlib.util
ld = importlib.machinery.SourceFileLoader("land5056", sys.argv[3])
m = importlib.util.module_from_spec(importlib.util.spec_from_loader("land5056", ld)); ld.exec_module(m)
doc = {"name": m.DESIGN_DOC[0][1], **m.DESIGN_DOC[0][2]}
# the door serves a one-valued link as a scalar
rows = [{"name": r["name"], **{k: r[k] for k in m.FIELDS if k != "hasDomain"}, "hasDomain": "principles", "ownedBy": "principal-wren"} for r in plan]
json.dump({"businessdecisions": rows, "documents": [doc],
           "domains": [{"name": "principles", "hasDesignDoc": "document-domain-design-principles"}]}, open(sys.argv[2], "w"))
PY
  export LAND_LIVE_JSON="$T/live.json"
}

# a copy of the plan with one change, for the refusals
plan_with() {  # $1 = python statement over `rows`
  python3 -c 'import json,sys; rows=json.load(open(sys.argv[1])); exec(sys.argv[3]); json.dump(rows, open(sys.argv[2],"w"))' "$PLAN" "$T/plan.json" "$1"
  export LAND_5056_PLAN="$T/plan.json"
}

