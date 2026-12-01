#!/usr/bin/env bats
# @test-type: integration — chorus-werk-status loaded as a module and the built werk-demo binary, against fixture run folders; no dagu
# @domain: pipelines
# @card: #5057 AC4 · owner: kade
# #5057 AC4 — a rerun is shown as a rerun: /cws names which suites of which run it reran, and the
# demo brief names every suite that went green only on a rerun, with the attempt (Wren 06:42:
# "no retry-until-green in the dark … Jeff decides with that in front of him"). A green by rerun is
# never mistaken for a full run.
#
# NEGATIVE PROOFS: a run that is no rerun shows no rerun note; a suite green in the first run is
# not named as green "on a rerun".

setup() {
  T="$BATS_TEST_TMPDIR"
  export WERK_TEST_RUNS="$T/runs"
  CWS="$BATS_TEST_DIRNAME/../scripts/chorus-werk-status"
  DEMO="${WERK_DEMO_BIN:-$BATS_TEST_DIRNAME/../../target/$(id -un)/release/werk-demo}"
  WT="${WERK_TEST_BIN:-$BATS_TEST_DIRNAME/../../target/$(id -un)/release/werk-test}"
  HEAD=3f8e2e0db0000000000000000000000000000000
  mkdir -p "$WERK_TEST_RUNS/first" "$WERK_TEST_RUNS/rerun"
  printf 'card\t5056\nrole\twren\nhead\t%s\nstarted\t1796100000\n' "$HEAD" > "$WERK_TEST_RUNS/first/meta"
  printf 'bats\tplatform/tests/a.bats\nbats\tplatform/tests/b.bats\nbats\tplatform/tests/public-apex-page-routes.bats\n' > "$WERK_TEST_RUNS/first/units"
  printf 'unmatched\t0\nfailed\tbats:platform/tests/public-apex-page-routes.bats\nsecs\tbats:platform/tests/a.bats\t1\nsecs\tbats:platform/tests/b.bats\t1\nsecs\tbats:platform/tests/public-apex-page-routes.bats\t22\n' > "$WERK_TEST_RUNS/first/ran-unit"
  echo 1 > "$WERK_TEST_RUNS/first/verdict"
  printf 'card\t5056\nrole\twren\nhead\t%s\nstarted\t1796100500\n' "$HEAD" > "$WERK_TEST_RUNS/rerun/meta"
  printf 'first\t1\n' > "$WERK_TEST_RUNS/rerun/rerun-of"
  printf 'bats\tplatform/tests/public-apex-page-routes.bats\n' > "$WERK_TEST_RUNS/rerun/units"
  printf 'unmatched\t0\nsecs\tbats:platform/tests/public-apex-page-routes.bats\t20\n' > "$WERK_TEST_RUNS/rerun/ran-unit"
  echo 0 > "$WERK_TEST_RUNS/rerun/verdict"
  cat > "$T/note.py" <<'EOF'
import importlib.machinery, importlib.util, sys
loader = importlib.machinery.SourceFileLoader("cws", sys.argv[1])
spec = importlib.util.spec_from_loader("cws", loader)
cws = importlib.util.module_from_spec(spec)
loader.exec_module(cws)
print(cws.rerun_note(sys.argv[2]) or "")
EOF
}

@test "AC4: /cws names a rerun as a rerun — which run, which attempt, how many suites" {
  run python3 -I "$T/note.py" "$CWS" rerun
  [ "$status" -eq 0 ] || { echo "$output"; return 1; }
  [ "$output" = "rerun of first, attempt 1: 1 of 3 suites" ] || { echo "got: $output"; return 1; }
}

@test "AC4 NEGATIVE: a run that is no rerun has no rerun note" {
  run python3 -I "$T/note.py" "$CWS" first
  [ "$status" -eq 0 ] && [ -z "$output" ] || { echo "got: $output"; return 1; }
}

@test "AC4: the demo brief names the suite green only on a rerun, with its attempt" {
  [ -x "$DEMO" ] && [ -x "$WT" ] || { echo "werk-demo or werk-test not built"; return 1; }
  PATH="$(dirname "$WT"):$PATH" run "$DEMO" rerun-note rerun
  [ "$status" -eq 0 ] || { echo "$output"; return 1; }
  echo "$output" | grep -qF 'green only on a rerun: platform/tests/public-apex-page-routes.bats (attempt 1)' || { echo "$output"; return 1; }
  ! echo "$output" | grep -qF 'a.bats' || { echo "a first-run green is named as a rerun green: $output"; return 1; }
}

@test "AC4 NEGATIVE: the demo brief says nothing about reruns for a run that is no rerun" {
  [ -x "$DEMO" ] && [ -x "$WT" ] || { echo "werk-demo or werk-test not built"; return 1; }
  PATH="$(dirname "$WT"):$PATH" run "$DEMO" rerun-note first
  [ "$status" -eq 0 ] && [ -z "$output" ] || { echo "got: $output"; return 1; }
}

# Wren 09:06 (gate-code note 13): /cws and werk-demo each walk the rerun chain with their own copy of
# the rule; fed one chain, they must name the same first run, so the copies cannot drift silently
@test "AC4: /cws and the demo brief name the same first run for one carry-of-a-carry chain" {
  [ -x "$DEMO" ] && [ -x "$WT" ] || { echo "werk-demo or werk-test not built"; return 1; }
  echo 0 > "$WERK_TEST_RUNS/first/verdict"
  printf 'unmatched\t0\nsecs\tbats:platform/tests/a.bats\t1\nsecs\tbats:platform/tests/b.bats\t1\nsecs\tbats:platform/tests/public-apex-page-routes.bats\t22\n' > "$WERK_TEST_RUNS/first/ran-unit"
  for c in carry1 carry2; do
    mkdir -p "$WERK_TEST_RUNS/$c"; : > "$WERK_TEST_RUNS/$c/units"
    printf 'card\t5056\nrole\twren\nhead\t%s\nstarted\t1796101000\n' "$HEAD" > "$WERK_TEST_RUNS/$c/meta"
  done
  printf 'first\t1\n' > "$WERK_TEST_RUNS/carry1/rerun-of"; printf 'carry1\t2\n' > "$WERK_TEST_RUNS/carry2/rerun-of"
  run python3 -I "$T/note.py" "$CWS" carry2
  cws_run="$(echo "$output" | sed -n 's/^tests carried from \([^,]*\),.*/\1/p')"
  PATH="$(dirname "$WT"):$PATH" run "$DEMO" rerun-note carry2
  demo_run="$(echo "$output" | sed -n 's/.*tests carried from \([^ ·,]*\).*/\1/p')"
  [ -n "$cws_run" ] && [ "$cws_run" = "$demo_run" ] && [ "$cws_run" = first ] || { echo "cws='$cws_run' demo='$demo_run'"; return 1; }
}
