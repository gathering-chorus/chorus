#!/usr/bin/env bats
# @test-type: integration — drives the built werk-test binary and werk-rerun against fixture run folders; no store, no dagu
# @domain: tests
# @card: #5057 AC5 · owner: kade
# #5057 AC5 — a run red only after its tests (demo, deploy, env-up) is run again without a test
# round and without anyone typing a dagu command. Jeff 2026-12-01 08:18: "fix in 5057!!!!" —
# cicd run 2 had 29/29 green and stopped at demo-validate on a policy query timeout; the only
# printed way on was a dagu retry nobody may run, so a whole round repeated.
#
# `werk-rerun <card>` on a commit whose last run's tests were green leaves a carry request: the
# next run (`/cw <card>`) plans no suite, carries that run's green, and goes on to the demo.
# werk-demo keeps a commit's passed gates for a new run (round + patch keyed, lib.rs:1426).
#
# NEGATIVE PROOFS: another commit is refused; a run whose tests were red is never carried (its red
# suites rerun, AC2); a carried run that cannot be read is unmeasured, never green; a carry is never
# "ran nothing, unmeasured" either.

setup() {
  BIN="${WERK_TEST_BIN:-$BATS_TEST_DIRNAME/../../target/$(id -un)/release/werk-test}"
  [ -x "$BIN" ] || { echo "werk-test not built at $BIN"; return 1; }
  T="$BATS_TEST_TMPDIR"
  export WERK_TEST_RUNS="$T/runs"
  HEAD=234a7431744754a4dbb42864590d377826d7ca49
}

# a finished run whose 3 suites all passed (verdict 0), as cicd run 2 at 08:08
green_run() {
  local d="$WERK_TEST_RUNS/$1"; mkdir -p "$d"
  printf 'card\t5057\nrole\tkade\nhead\t%s\nstarted\t%s\n' "$2" "${3:-1796100000}" > "$d/meta"
  printf 'bats\tplatform/tests/a.bats\nbats\tplatform/tests/b.bats\nbats\tplatform/tests/c.bats\n' > "$d/units"
  printf 'unmatched\t0\nsecs\tbats:platform/tests/a.bats\t1\nsecs\tbats:platform/tests/b.bats\t1\nsecs\tbats:platform/tests/c.bats\t1\n' > "$d/ran-unit"
  echo 0 > "$d/verdict"
}

@test "AC5: a green test run on this commit plans a carry: no suite, the run it carries, attempt 1" {
  green_run 03578i5D1RfPZBfx2drf9Q "$HEAD"
  run "$BIN" rerun-plan 5057 kade --head "$HEAD"
  [ "$status" -eq 0 ] || { echo "$output"; return 1; }
  echo "$output" | grep -qxF 'rerun-of 03578i5D1RfPZBfx2drf9Q attempt 1' || { echo "$output"; return 1; }
  ! echo "$output" | grep -q '^unit ' || { echo "a carry reruns no suite: $output"; return 1; }
}

@test "AC5: werk-rerun leaves the carry request and names /cw; it starts nothing" {
  export CHORUS_HOME="$T/home" CHORUS_WERK_BASE="$T/werks" CHORUS_ROLE=kade WERK_TEST_BIN="$BIN" DAGU="$T/dagu"
  W="$CHORUS_WERK_BASE/kade-5057"; mkdir -p "$W" "$CHORUS_HOME"
  git -C "$W" init -q && git -C "$W" config user.email t@t && git -C "$W" config user.name t && git -C "$W" commit -q --allow-empty -m x
  WHEAD="$(git -C "$W" rev-parse HEAD)"
  printf '#!/bin/sh\necho "$@" > "%s/started"\n' "$T" > "$DAGU"; chmod +x "$DAGU"
  green_run 03578i5D1RfPZBfx2drf9Q "$WHEAD"
  run "$BATS_TEST_DIRNAME/../scripts/werk-rerun" 5057
  [ "$status" -eq 0 ] || { echo "$output"; return 1; }
  echo "$output" | grep -qF "tests green on run 03578i5D1RfPZBfx2drf9Q at ${WHEAD:0:9}; the next run carries them and goes to the demo" || { echo "$output"; return 1; }
  echo "$output" | grep -qF 'start it the ordinary way: /cw 5057' || { echo "$output"; return 1; }
  [ -e "$WERK_TEST_RUNS/rerun-5057" ] && [ ! -e "$T/started" ] || return 1
}

@test "AC5 NEGATIVE: a carry on another commit is refused and leaves no request" {
  green_run 03578i5D1RfPZBfx2drf9Q "$HEAD"
  run "$BIN" rerun-request 5057 kade --head 1111111111111111111111111111111111111111
  [ "$status" -eq 2 ] || { echo "status $status: $output"; return 1; }
  [ ! -e "$WERK_TEST_RUNS/rerun-5057" ] || return 1
}

@test "AC5 NEGATIVE: a run whose tests were red is never carried: its red suite reruns (AC2)" {
  green_run 03578i5D1RfPZBfx2drf9Q "$HEAD"
  printf 'failed\tbats:platform/tests/b.bats\n' >> "$WERK_TEST_RUNS/03578i5D1RfPZBfx2drf9Q/ran-unit"
  echo 1 > "$WERK_TEST_RUNS/03578i5D1RfPZBfx2drf9Q/verdict"
  run "$BIN" rerun-plan 5057 kade --head "$HEAD"
  [ "$status" -eq 0 ] || { echo "$output"; return 1; }
  echo "$output" | grep -qxF "$(printf 'unit bats\tplatform/tests/b.bats')" || { echo "$output"; return 1; }
}

# the carrying run: its own folder plans nothing and names the run it carries
carry_run() {
  local d="$WERK_TEST_RUNS/carry"; mkdir -p "$d"
  printf 'card\t5057\nrole\tkade\nhead\t%s\nstarted\t1796100500\n' "$HEAD" > "$d/meta"
  printf '%s\t1\n' "$1" > "$d/rerun-of"
  : > "$d/units"
}

@test "AC5: the carrying run's round is green from the run it carries, and says so" {
  green_run first "$HEAD"
  carry_run first
  run "$BIN" rerun-verdict carry
  [ "$status" -eq 0 ] || { echo "status $status: $output"; return 1; }
  echo "$output" | grep -qF 'round: 3 of 3 suites green' || { echo "$output"; return 1; }
  echo "$output" | grep -qF 'carried from first' || { echo "$output"; return 1; }
}

@test "AC5 NEGATIVE: a carried run that cannot be read is unmeasured, never green" {
  carry_run gone
  run "$BIN" rerun-verdict carry
  [ "$status" -eq 2 ] || { echo "status $status: $output"; return 1; }
  echo "$output" | grep -qi 'unmeasured' || { echo "$output"; return 1; }
}

@test "AC5 NEGATIVE: a carry's own 'ran nothing' never decides; the round does (both ways)" {
  run "$BIN" rerun-final-exit --own 2 --planned 0 --round 0
  [ "$output" = "0" ] || { echo "carry with a green round: $output"; return 1; }
  run "$BIN" rerun-final-exit --own 2 --planned 0 --round 2
  [ "$output" = "2" ] || { echo "carry with an unreadable round: $output"; return 1; }
  run "$BIN" rerun-final-exit --own 2 --planned 1 --round 0
  [ "$output" = "2" ] || { echo "a rerun that planned a suite and measured nothing stays unmeasured: $output"; return 1; }
  run "$BIN" rerun-final-exit --own 1 --planned 0 --round 0
  [ "$output" = "1" ] || { echo "a red of its own always stands: $output"; return 1; }
}

@test "AC5: a carry of a carry reads the first run, and names it" {
  green_run first "$HEAD"
  carry_run first
  d="$WERK_TEST_RUNS/carry2"; mkdir -p "$d"
  printf 'card\t5057\nrole\tkade\nhead\t%s\nstarted\t1796100900\n' "$HEAD" > "$d/meta"
  printf 'carry\t2\n' > "$d/rerun-of"; : > "$d/units"
  run "$BIN" rerun-verdict carry2
  [ "$status" -eq 0 ] || { echo "status $status: $output"; return 1; }
  echo "$output" | grep -qF 'tests carried from first' || { echo "$output"; return 1; }
  echo 0 > "$WERK_TEST_RUNS/carry/verdict"; echo 0 > "$d/verdict"
  run "$BIN" rerun-plan 5057 kade --head "$HEAD"
  echo "$output" | grep -qxF 'rerun-of carry2 attempt 3' || { echo "$output"; return 1; }
}

# what Jeff reads: /cws and the demo brief say a carry is a carry; the red-demo alert names the verbs
cws_py() {
  cat > "$T/cws.py" <<'PY'
import importlib.machinery, importlib.util, sys
loader = importlib.machinery.SourceFileLoader("cws", sys.argv[1])
spec = importlib.util.spec_from_loader("cws", loader)
cws = importlib.util.module_from_spec(spec)
loader.exec_module(cws)
if sys.argv[2] == "note":
    print(cws.rerun_note(sys.argv[3]) or "")
else:
    cws.child_runs = lambda run, node: []
    node = {"step": {"name": sys.argv[3]}, "statusLabel": "failed"}
    print(cws.retry_line("cicd", "03578i5D1RfPZBfx2drf9Q", node, [], {"name": "cicd", "dagRunId": "x", "params": "CARD=5057 ROLE=kade"}))
PY
}

@test "AC5: /cws says the tests were carried, from which run" {
  green_run first "$HEAD"; carry_run first; cws_py
  run python3 -I "$T/cws.py" "$BATS_TEST_DIRNAME/../scripts/chorus-werk-status" note carry
  [ "$output" = "tests carried from first, attempt 1" ] || { echo "got: $output"; return 1; }
}

@test "AC5: the demo brief says the tests were carried, from which run" {
  DEMO="${WERK_DEMO_BIN:-$BATS_TEST_DIRNAME/../../target/$(id -un)/release/werk-demo}"
  [ -x "$DEMO" ] || { echo "werk-demo not built"; return 1; }
  green_run first "$HEAD"; carry_run first
  PATH="$(dirname "$BIN"):$PATH" run "$DEMO" rerun-note carry
  echo "$output" | grep -qF 'tests carried from first' || { echo "$output"; return 1; }
}

@test "AC5: a run red at the demo, deploy or env-up step names werk-rerun then /cw, never a dagu retry" {
  cws_py
  for step in skill-werk-demo-pipeline skill-werk-deploy-demo skill-werk-deploy-env-up; do
    run python3 -I "$T/cws.py" "$BATS_TEST_DIRNAME/../scripts/chorus-werk-status" line "$step"
    echo "$output" | grep -qF 'carry the green tests: platform/scripts/werk-rerun 5057, then /cw 5057' || { echo "$step: $output"; return 1; }
    ! echo "$output" | grep -qE 'dagu .*retry' || { echo "$step: $output"; return 1; }
  done
}

# gate-code: /cws <card> passes `{}` as the node when no step of the run matches the stopped one
@test "AC5: a stopped cicd run with no matching step names no line and does not crash" {
  cat > "$T/nostep.py" <<'PY'
import importlib.machinery, importlib.util, sys
loader = importlib.machinery.SourceFileLoader("cws", sys.argv[1])
spec = importlib.util.spec_from_loader("cws", loader)
cws = importlib.util.module_from_spec(spec)
loader.exec_module(cws)
print(repr(cws.retry_line("cicd", "03578i5D1RfPZBfx2drf9Q", {}, [], {"name": "cicd", "dagRunId": "x", "params": "CARD=5057 ROLE=kade"})))
PY
  run python3 -I "$T/nostep.py" "$BATS_TEST_DIRNAME/../scripts/chorus-werk-status"
  [ "$status" -eq 0 ] && [ "$output" = "None" ] || { echo "status $status: $output"; return 1; }
}

# gate-code: the /cws card line's tests part, for a carry that has no suite events of its own
@test "AC5: the /cws card line says a carry is a carry even with no suite events (NEGATIVE: a run that is no rerun shows nothing)" {
  green_run first "$HEAD"; carry_run first
  cat > "$T/line.py" <<'PY'
import importlib.machinery, importlib.util, sys
loader = importlib.machinery.SourceFileLoader("cws", sys.argv[1])
spec = importlib.util.spec_from_loader("cws", loader)
cws = importlib.util.module_from_spec(spec)
loader.exec_module(cws)
print(cws.with_rerun(cws.tests_summary(cws.tests_state([])), sys.argv[2]))
PY
  run python3 -I "$T/line.py" "$BATS_TEST_DIRNAME/../scripts/chorus-werk-status" carry
  [ "$output" = "tests carried from first, attempt 1" ] || { echo "got: $output"; return 1; }
  run python3 -I "$T/line.py" "$BATS_TEST_DIRNAME/../scripts/chorus-werk-status" first
  [ "$status" -eq 0 ] && [ -z "$output" ] || { echo "got: $output"; return 1; }
}

# a step run's world: a git werk with an empty diff, every store and probe on a dead port, a
# stub werk-demo first on PATH that records its arguments, HOME and CHORUS_HOME out of reach
step_world() {
  export CHORUS_WERK_BASE="$T/werks" HOME="$T/h" OWL_API_TESTS="http://127.0.0.1:9/tests" \
    FUSEKI_QUERY="http://127.0.0.1:9/q" ATHENA_MAKE_URL="http://127.0.0.1:9" \
    WERK_STACK_PROBES="x=http://127.0.0.1:9/" WERK_STACK_PROBE_TIMEOUT=1
  unset CHORUS_HOME CHORUS_STATE_DIR CHORUS_TRACE_ID WERK_TEST_TREE WERK_TEST_REPLAY
  W="$CHORUS_WERK_BASE/kade-5057"; mkdir -p "$W" "$HOME" "$T/bin"
  git -C "$W" init -q && git -C "$W" config user.email t@t && git -C "$W" config user.name t
  git -C "$W" commit -q --allow-empty -m a && git -C "$W" commit -q --allow-empty -m b
  WHEAD="$(git -C "$W" rev-parse HEAD)"
  printf '#!/bin/sh\necho "$@" >> "%s/demo-calls"\n' "$T" > "$T/bin/werk-demo"; chmod +x "$T/bin/werk-demo"
  export PATH="$T/bin:$PATH"
}

# a carry's run folder as scope leaves it: no suite, no type, rerun-of the run it carries
carry_folder() {
  local d="$WERK_TEST_RUNS/$1"; mkdir -p "$d"
  printf 'card\t5057\nrole\tkade\nhead\t%s\nstarted\t1796200000\n' "$HEAD" > "$d/meta"
  : > "$d/units"; echo selected > "$d/jest"; : > "$d/types"; : > "$d/uncovered"; : > "$d/rows"
  echo fallback > "$d/source"; echo up > "$d/stack"
  printf '%s\t1\n' "$2" > "$d/rerun-of"
}

# gate-code blocker: the report step writes the demo's tests badge; it must decide as the verdict does
@test "AC5: the report step records a carry's demo test-result from the round (pass), not its own 'ran nothing'" {
  step_world; green_run first "$HEAD"; carry_folder carry first
  CHORUS_TRACE_ID=carry run "$BIN" report 5057 kade
  [ "$status" -eq 0 ] || { echo "status $status: $output"; return 1; }
  grep -qx 'test-result 5057 pass.*' "$T/demo-calls" || { echo "demo calls: $(cat "$T/demo-calls" 2>/dev/null)"; return 1; }
}

@test "AC5 NEGATIVE: the report step records fail for a carry whose carried run cannot be read" {
  step_world; carry_folder carry gone
  CHORUS_TRACE_ID=carry run "$BIN" report 5057 kade
  [ "$status" -eq 0 ] || { echo "status $status: $output"; return 1; }
  grep -qx 'test-result 5057 fail.*' "$T/demo-calls" || { echo "demo calls: $(cat "$T/demo-calls" 2>/dev/null)"; return 1; }
}
