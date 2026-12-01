#!/usr/bin/env bats
# @test-type: unit — loads chorus-werk-status as a module and calls retry_line on fixture cicd runs; no dagu
# @domain: pipelines
# @card: #5057 AC3 · owner: kade
# #5057 AC3 — a cicd run's failure alert (run-finished → chorus-werk-status --why → retry_line)
# names the verb a role may run, never a raw `dagu … retry` it may not. #5056 2026-11-30 19:09:
# the alert printed three dagu retry commands; roles are barred from them, so the only sanctioned
# way on was the whole model run and every suite again (Jeff: "why do we rerun the model for one
# flaking test").
#
# A red test step names both steps, `platform/scripts/werk-rerun <card>, then /cw <card>` (the verb
# leaves the request; chorus-werk is the one verified starter, Wren 07:16); any other red cicd step names
# `/cw <card>` after the fix. NEGATIVE: neither text holds a `dagu … retry` line; the land keeps
# its own verb (werk-land-retry on Jeff's recorded go).

setup() {
  CWS="$BATS_TEST_DIRNAME/../scripts/chorus-werk-status"
  T="$BATS_TEST_TMPDIR"
  cat > "$T/line.py" <<'EOF'
import importlib.machinery, importlib.util, sys
loader = importlib.machinery.SourceFileLoader("cws", sys.argv[1])
spec = importlib.util.spec_from_loader("cws", loader)
cws = importlib.util.module_from_spec(spec)
loader.exec_module(cws)
name, step, params = sys.argv[2], sys.argv[3], sys.argv[4]
# a child pipeline whose inner step failed: the case that printed three dagu retries on #5056
cws.child_runs = lambda run, node: [("cicd-test", "kid", [{"step": {"name": "skill-werk-test-verdict"}, "statusLabel": "failed"}], "sub")]
nodes = [{"step": {"name": s}} for s in ("skill-werk-build", "skill-werk-test-pipeline", "skill-werk-deploy-demo")]
node = {"step": {"name": step}, "statusLabel": "failed"}
print(cws.retry_line(name, "03570rGcx4HAz5N9ceqPVr", node, nodes, {"name": name, "dagRunId": "03570rGcx4HAz5N9ceqPVr", "params": params}))
EOF
}

line() { run python3 -I "$T/line.py" "$CWS" "$@"; }

@test "AC3: a red test step names werk-rerun for the card, and no dagu retry" {
  line cicd skill-werk-test-pipeline 'CARD=5056 ROLE=wren'
  [ "$status" -eq 0 ] || { echo "$output"; return 1; }
  echo "$output" | grep -qF 'platform/scripts/werk-rerun 5056, then /cw 5056' || { echo "$output"; return 1; }
  ! echo "$output" | grep -qE 'dagu .*retry' || { echo "a dagu retry is printed: $output"; return 1; }
}

@test "AC3 NEGATIVE: any other red cicd step names /cw after the fix, never a dagu retry" {
  line cicd skill-werk-build 'CARD=5056 ROLE=wren'
  [ "$status" -eq 0 ] || { echo "$output"; return 1; }
  echo "$output" | grep -qF '/cw 5056' || { echo "$output"; return 1; }
  ! echo "$output" | grep -qE 'dagu .*retry' || { echo "a dagu retry is printed: $output"; return 1; }
}

@test "AC3: a stopped land keeps its own verb on Jeff's recorded go" {
  line cicd-land skill-werk-merge 'CARD=5056 ROLE=wren'
  [ "$status" -eq 0 ] || { echo "$output"; return 1; }
  echo "$output" | grep -qF 'platform/scripts/werk-land-retry 5056' || { echo "$output"; return 1; }
}
