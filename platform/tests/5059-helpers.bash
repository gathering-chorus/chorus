# @domain: policies
# #5059 — shared by the four policy-*.bats of #5059: one planned check as the door's answer.
ROOT="$(cd "$BATS_TEST_DIRNAME/../.." && pwd)"
CHECKS="$ROOT/designing/data/policy-checks-4960.json"
PV="$ROOT/platform/scripts/policy-validate"
PCF="$ROOT/platform/scripts/policy-check-field"

# policy_as <name> <baseline> — the planned row, read from the plan (never restated here)
policy_as() {
  python3 - "$CHECKS" "$1" "$2" "$BATS_TEST_TMPDIR/p.json" <<'PY'
import json, sys
rows = [r for r in json.load(open(sys.argv[1])) if r["name"] == sys.argv[2]]
assert rows, f"{sys.argv[2]} is not in the plan"
r = dict(rows[0]); r["baseline"] = sys.argv[3]
json.dump({"data": [r]}, open(sys.argv[4], "w"))
PY
  export POLICIES_JSON="$BATS_TEST_TMPDIR/p.json"
}
