#!/usr/bin/env bats
# @test-type: unit — the Wine Diary nightly's store-write plan against a stub door and runner; no live service
# @domain: pipelines
# Covers: platform/scripts/land-5189-rows
# #5189 AC2: land-5189-rows (applied by the land on Jeff's go) writes the Wine Diary nightly's rows,
# the same ones the chorus-make fixtures generate wine-diary-nightly.yaml from, and corrects the
# wine-diary Repository row's remote to the org the checkout really has. NEGATIVE PROOFS: a dry run
# writes nothing; a fixture that drifts from the plan is caught by field.

setup() {
  ROOT="$(cd "$(dirname "$BATS_TEST_FILENAME")/../.." && pwd)"
  PLAN="$ROOT/platform/scripts/land-5189-rows"
  F="$ROOT/platform/services/chorus-make/tests/fixtures"
  D="$BATS_TEST_TMPDIR/door"; mkdir -p "$D/code/repositories"
  printf '{"data": {"repoRemote": "https://github.com/WJeffBridwell/wine-diary.git"}, "links": {"ownedBy": "chorus:principal-silas"}}' > "$D/code/repositories/wine-diary"
  PORT_FILE="$BATS_TEST_TMPDIR/port"
  python3 -c '
import http.server, functools, sys, time
h = functools.partial(http.server.SimpleHTTPRequestHandler, directory=sys.argv[1])
h.log_message = lambda *a: None
s = http.server.HTTPServer(("127.0.0.1", 0), h)
open(sys.argv[2], "w").write(str(s.server_address[1]))
s.timeout, end = 1, time.time() + 20
while time.time() < end: s.handle_request()
' "$D" "$PORT_FILE" >/dev/null 2>&1 3>&- &
  SERVER_PID=$!
  for _ in $(seq 1 50); do [ -s "$PORT_FILE" ] && break; perl -e 'select(undef,undef,undef,0.1)'; done
  printf '#!/usr/bin/env bash\necho "$*" >> %s/calls\ncase "$2" in athena-add) echo "runner athena-add → 201";; *) echo "runner athena-set → 200";; esac\n' "$BATS_TEST_TMPDIR" > "$BATS_TEST_TMPDIR/runner"
  chmod +x "$BATS_TEST_TMPDIR/runner"
  export OWL_URL="http://127.0.0.1:$(cat "$PORT_FILE")" CHORUS_RUNNER="$BATS_TEST_TMPDIR/runner"
}

teardown() {
  kill "$SERVER_PID" 2>/dev/null || true
}

@test "a dry run lists the seven rows to add and the remote to change, and writes nothing" {
  run "$PLAN"
  [ "$status" -eq 0 ]
  [[ "$output" == *"ADD    pipelines/pipelines/wine-diary-nightly"* ]] || return 1
  [[ "$output" == *"CHANGE code/repositories/wine-diary"*"gathering-chorus/wine-diary.git"* ]] || return 1
  [[ "$output" == *"door writes 7 add, 1 change"*"nothing written (dry run)"* ]] || return 1
  [ ! -f "$BATS_TEST_TMPDIR/calls" ]
}

@test "--apply adds the rows and changes only the remote of silas's row" {
  run "$PLAN" --apply
  [ "$status" -eq 0 ]
  [ "$(grep -c '^call athena-add ' "$BATS_TEST_TMPDIR/calls")" -eq 7 ]
  grep -q '^call athena-set domain=code class=repositories id=wine-diary fields={"repoRemote": "https://github.com/gathering-chorus/wine-diary.git"}$' "$BATS_TEST_TMPDIR/calls"
  ! grep 'class=repositories' "$BATS_TEST_TMPDIR/calls" | grep -q ownedBy || return 1
}

@test "the plan's rows are the ones the chorus-make fixtures generate the pipeline from" {
  check() { python3 - "$PLAN" "$1" "$2" <<'PY'
import importlib.machinery, importlib.util, sys
sys.dont_write_bytecode = True
loader = importlib.machinery.SourceFileLoader("plan", sys.argv[1])
m = importlib.util.module_from_spec(importlib.util.spec_from_loader("plan", loader))
loader.exec_module(m)
pipe = dict(l.split("\t", 1) for l in open(sys.argv[3]).read().splitlines() if "\t" in l)
rows = {l.split("\t")[0]: l.split("\t") for l in open(sys.argv[2]).read().splitlines() if l and not l.startswith(("#", "step\t"))}
p = m.PIPELINES[0]
bad = []
for k, f in (("runQueue", "queue"), ("runSchedule", "schedule"), ("runParams", "params"), ("onExitRun", "onExit")):
    if p[k] != pipe[f]: bad.append(f"{f}: plan {p[k]!r}, fixture {pipe[f]!r}")
sk = {s["name"]: s for s in m.SKILLS}
ss = {s["name"]: s for s in m.STEPSKILLS}
c, t = rows["check"], rows["test"]
if (sk["wine-diary-nightly-check"]["implementedBy"], sk["wine-diary-nightly-check"]["arguments"]) != (c[6], c[7]): bad.append("check skill")
if sk["wine-diary-nightly-test"]["implementedBy"] != t[6]: bad.append("test skill")
if ss["wine-diary-nightly-test-1"]["withArguments"] != t[10]: bad.append(f"test withArguments: plan {ss['wine-diary-nightly-test-1']['withArguments']!r}, fixture {t[10]!r}")
print("\n".join(bad)); sys.exit(1 if bad else 0)
PY
  }
  run check "$F/wine-diary-nightly-rows.tsv" "$F/wine-diary-nightly-pipe.tsv"
  [ "$status" -eq 0 ] || { echo "$output"; return 1; }
  # NEGATIVE PROOF: a fixture whose schedule drifted from the plan is caught by field
  sed 's/0 1 \* \* \*/0 2 * * */' "$F/wine-diary-nightly-pipe.tsv" > "$BATS_TEST_TMPDIR/pipe.tsv"
  run check "$F/wine-diary-nightly-rows.tsv" "$BATS_TEST_TMPDIR/pipe.tsv"
  [ "$status" -eq 1 ]
  [[ "$output" == *"schedule: plan '0 1 * * *', fixture '0 2 * * *'"* ]] || return 1
}
