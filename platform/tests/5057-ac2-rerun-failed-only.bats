#!/usr/bin/env bats
# @test-type: integration — drives the built werk-test binary against fixture run folders; no store, no dagu
# @domain: tests
# @card: #5057 AC2 · owner: kade
# #5057 AC2 — a role reruns only the suites that failed in the last run of the SAME commit,
# and the round goes green only when every suite that run planned has a green result.
# Jeff 2026-11-30 19:15 on #5056: "why do we rerun the model for one flaking test" —
# cicd 03570rGcx4HAz5N9ceqPVr had 43 suites green and 1 red (public-apex-page-routes.bats).
#
# `werk-test rerun-plan <card> <role> --head <sha>` reads the card's newest finished run folder
# (its own `meta`: card, role, head, started) and prints `rerun-of <trace> attempt <n>` and one
# `unit <kind>\t<path>` per suite to run again: every failed suite and every planned suite that
# never ran. Anything else is refused (exit 2) with the reason.
#
# NEGATIVE PROOFS: another commit is refused; a run with no verdict is refused; a suite that never
# ran is rerun, never counted green; a rerun whose earlier run cannot be read is not green.

setup() {
  BIN="${WERK_TEST_BIN:-$BATS_TEST_DIRNAME/../../target/$(id -un)/release/werk-test}"
  [ -x "$BIN" ] || { echo "werk-test not built at $BIN"; return 1; }
  T="$BATS_TEST_TMPDIR"
  export WERK_TEST_RUNS="$T/runs"
  HEAD=3f8e2e0db0000000000000000000000000000000
}

# a finished run: run <trace> <card> <role> <head> <started> <verdict|-> ; units and ran-unit from stdin-free args
run_folder() {
  local d="$WERK_TEST_RUNS/$1"; mkdir -p "$d"
  printf 'card\t%s\nrole\t%s\nhead\t%s\nstarted\t%s\n' "$2" "$3" "$4" "$5" > "$d/meta"
  printf 'bats\tplatform/tests/a.bats\nbats\tplatform/tests/b.bats\nbats\tplatform/tests/public-apex-page-routes.bats\n' > "$d/units"
  printf 'unmatched\t0\nfailed\tbats:platform/tests/public-apex-page-routes.bats\nsecs\tbats:platform/tests/a.bats\t1.0\nsecs\tbats:platform/tests/b.bats\t1.0\nsecs\tbats:platform/tests/public-apex-page-routes.bats\t22.7\n' > "$d/ran-unit"
  [ "$6" = "-" ] || printf '%s\n' "$6" > "$d/verdict"
}

plan() { run "$BIN" rerun-plan "$@"; }

@test "AC2: the plan reruns only the suite that failed, on the same commit, and names the run it reruns" {
  run_folder 03570rGcx4HAz5N9ceqPVr 5056 wren "$HEAD" 1796100000 1
  plan 5056 wren --head "$HEAD"
  [ "$status" -eq 0 ] || { echo "$output"; return 1; }
  echo "$output" | grep -qxF 'rerun-of 03570rGcx4HAz5N9ceqPVr attempt 1' || { echo "$output"; return 1; }
  echo "$output" | grep -qxF "$(printf 'unit bats\tplatform/tests/public-apex-page-routes.bats')" || { echo "$output"; return 1; }
  [ "$(echo "$output" | grep -c '^unit ')" -eq 1 ] || { echo "$output"; return 1; }
}

@test "AC2 NEGATIVE: a rerun on a different commit is refused, naming both commits" {
  run_folder 03570rGcx4HAz5N9ceqPVr 5056 wren "$HEAD" 1796100000 1
  plan 5056 wren --head 1111111111111111111111111111111111111111
  [ "$status" -eq 2 ] || { echo "status $status: $output"; return 1; }
  echo "$output" | grep -q '3f8e2e0db' && echo "$output" | grep -q '111111111' || { echo "$output"; return 1; }
  ! echo "$output" | grep -q '^unit ' || return 1
}

@test "AC2 NEGATIVE: a suite the run planned but never ran is rerun, never counted green" {
  run_folder 03570rGcx4HAz5N9ceqPVr 5056 wren "$HEAD" 1796100000 1
  printf 'bats\tplatform/tests/never.bats\n' >> "$WERK_TEST_RUNS/03570rGcx4HAz5N9ceqPVr/units"
  plan 5056 wren --head "$HEAD"
  [ "$status" -eq 0 ] || { echo "$output"; return 1; }
  echo "$output" | grep -qxF "$(printf 'unit bats\tplatform/tests/never.bats')" || { echo "$output"; return 1; }
  [ "$(echo "$output" | grep -c '^unit ')" -eq 2 ] || { echo "$output"; return 1; }
}

@test "AC2 NEGATIVE: a run that never finished (no verdict) is refused" {
  run_folder 03570rGcx4HAz5N9ceqPVr 5056 wren "$HEAD" 1796100000 -
  plan 5056 wren --head "$HEAD"
  [ "$status" -eq 2 ] || { echo "status $status: $output"; return 1; }
  echo "$output" | grep -q 'no verdict' || { echo "$output"; return 1; }
}

@test "AC2: the run reread is the card's newest by its own start, for this role only; old folders without meta are skipped" {
  run_folder older 5056 wren "$HEAD" 1796000000 1
  run_folder newest 5056 wren "$HEAD" 1796100000 1
  run_folder otherrole 5056 kade "$HEAD" 1796200000 1
  run_folder othercard 5099 wren "$HEAD" 1796300000 1
  mkdir -p "$WERK_TEST_RUNS/nometa"
  plan 5056 wren --head "$HEAD"
  [ "$status" -eq 0 ] || { echo "$output"; return 1; }
  echo "$output" | grep -qxF 'rerun-of newest attempt 1' || { echo "$output"; return 1; }
}

@test "AC2: a rerun of a rerun counts its attempt and reruns only what is still red" {
  run_folder first 5056 wren "$HEAD" 1796100000 1
  run_folder second 5056 wren "$HEAD" 1796100500 1
  printf 'first\t1\n' > "$WERK_TEST_RUNS/second/rerun-of"
  printf 'bats\tplatform/tests/public-apex-page-routes.bats\n' > "$WERK_TEST_RUNS/second/units"
  plan 5056 wren --head "$HEAD"
  [ "$status" -eq 0 ] || { echo "$output"; return 1; }
  echo "$output" | grep -qxF 'rerun-of second attempt 2' || { echo "$output"; return 1; }
  [ "$(echo "$output" | grep -c '^unit ')" -eq 1 ] || { echo "$output"; return 1; }
}

# the round's verdict across the chain: every suite the first run planned needs a green result
round() { run "$BIN" rerun-verdict "$1"; }

@test "AC2: the round is green when the rerun turns the one red suite green and the first run's others were green" {
  run_folder first 5056 wren "$HEAD" 1796100000 1
  d="$WERK_TEST_RUNS/rerun"; mkdir -p "$d"
  printf 'card\t5056\nrole\twren\nhead\t%s\nstarted\t1796100500\n' "$HEAD" > "$d/meta"
  printf 'first\t1\n' > "$d/rerun-of"
  printf 'bats\tplatform/tests/public-apex-page-routes.bats\n' > "$d/units"
  printf 'unmatched\t0\nsecs\tbats:platform/tests/public-apex-page-routes.bats\t20.1\n' > "$d/ran-unit"
  round rerun
  [ "$status" -eq 0 ] || { echo "status $status: $output"; return 1; }
  echo "$output" | grep -q '3 of 3 suites green' || { echo "$output"; return 1; }
  echo "$output" | grep -q 'public-apex-page-routes.bats green on rerun attempt 1' || { echo "$output"; return 1; }
}

@test "AC2 NEGATIVE: the round stays red while the rerun suite is still red" {
  run_folder first 5056 wren "$HEAD" 1796100000 1
  d="$WERK_TEST_RUNS/rerun"; mkdir -p "$d"
  printf 'card\t5056\nrole\twren\nhead\t%s\nstarted\t1796100500\n' "$HEAD" > "$d/meta"
  printf 'first\t1\n' > "$d/rerun-of"
  printf 'bats\tplatform/tests/public-apex-page-routes.bats\n' > "$d/units"
  printf 'unmatched\t0\nfailed\tbats:platform/tests/public-apex-page-routes.bats\nsecs\tbats:platform/tests/public-apex-page-routes.bats\t20.1\n' > "$d/ran-unit"
  round rerun
  [ "$status" -eq 1 ] || { echo "status $status: $output"; return 1; }
  echo "$output" | grep -q '2 of 3 suites green' || { echo "$output"; return 1; }
  echo "$output" | grep -q 'public-apex-page-routes.bats red on rerun attempt 1' || { echo "$output"; return 1; }
}

@test "AC2 NEGATIVE: a rerun whose earlier run cannot be read is unmeasured, never green" {
  d="$WERK_TEST_RUNS/rerun"; mkdir -p "$d"
  printf 'card\t5056\nrole\twren\nhead\t%s\nstarted\t1796100500\n' "$HEAD" > "$d/meta"
  printf 'gone\t1\n' > "$d/rerun-of"
  printf 'bats\tplatform/tests/public-apex-page-routes.bats\n' > "$d/units"
  printf 'unmatched\t0\nsecs\tbats:platform/tests/public-apex-page-routes.bats\t20.1\n' > "$d/ran-unit"
  round rerun
  [ "$status" -ne 0 ] || { echo "$output"; return 1; }
  echo "$output" | grep -qi 'unmeasured' && echo "$output" | grep -q 'gone' || { echo "$output"; return 1; }
}

# the scope step's own decision about a request (`werk-test rerun-take` calls the function scope calls)
take() { run "$BIN" rerun-take 5056 wren --head "$1"; }

@test "AC2: a request on this commit narrows the run to the red suite, and is consumed" {
  run_folder 03570rGcx4HAz5N9ceqPVr 5056 wren "$HEAD" 1796100000 1
  printf '03570rGcx4HAz5N9ceqPVr\t%s\n' "$HEAD" > "$WERK_TEST_RUNS/rerun-5056"
  take "$HEAD"
  [ "$status" -eq 0 ] || { echo "$output"; return 1; }
  echo "$output" | grep -qF 'werk-test: rerun of 03570rGcx4HAz5N9ceqPVr attempt 1: 1 suite(s) — platform/tests/public-apex-page-routes.bats' || { echo "$output"; return 1; }
  [ ! -e "$WERK_TEST_RUNS/rerun-5056" ] || { echo "request left behind"; return 1; }
}

@test "AC2 NEGATIVE: a request whose commit is not HEAD runs the card's normal scope, says why, and is consumed" {
  run_folder 03570rGcx4HAz5N9ceqPVr 5056 wren "$HEAD" 1796100000 1
  printf '03570rGcx4HAz5N9ceqPVr\t%s\n' "$HEAD" > "$WERK_TEST_RUNS/rerun-5056"
  take 2222222222222222222222222222222222222222
  [ "$status" -eq 0 ] || { echo "$output"; return 1; }
  echo "$output" | grep -qF 'werk-test: rerun request ignored (the request was for 3f8e2e0db, the werk is at 222222222); running the full scope' || { echo "$output"; return 1; }
  [ ! -e "$WERK_TEST_RUNS/rerun-5056" ] || { echo "request left behind: it would narrow a later run"; return 1; }
}

@test "AC2 NEGATIVE: a request naming a run that is not the newest is ignored, never narrowed" {
  run_folder older 5056 wren "$HEAD" 1796000000 1
  run_folder newest 5056 wren "$HEAD" 1796100000 1
  printf 'older\t%s\n' "$HEAD" > "$WERK_TEST_RUNS/rerun-5056"
  take "$HEAD"
  echo "$output" | grep -qF 'rerun request ignored (the request names run older, the newest run is newest)' || { echo "$output"; return 1; }
  ! echo "$output" | grep -q 'werk-test: rerun of' || return 1
}

# the one sanctioned verb: werk-rerun asks werk-test and leaves the request; the role starts the run with /cw
verb_env() {
  export CHORUS_HOME="$T/home" CHORUS_WERK_BASE="$T/werks" CHORUS_ROLE=wren WERK_TEST_BIN="$BIN"
  W="$CHORUS_WERK_BASE/wren-5056"; mkdir -p "$W" "$CHORUS_HOME"
  git -C "$W" init -q && git -C "$W" config user.email t@t && git -C "$W" config user.name t
  git -C "$W" commit -q --allow-empty -m base
  WHEAD="$(git -C "$W" rev-parse HEAD)"
  # a stand-in dagu that records any enqueue: werk-rerun must never start a run itself
  export DAGU="$T/dagu"
  printf '#!/bin/sh\necho "$@" > "%s/started"\n' "$T" > "$DAGU"; chmod +x "$DAGU"
}

@test "AC2: werk-rerun leaves the request for this commit, starts nothing itself, and names /cw as the start" {
  verb_env
  run_folder 03570rGcx4HAz5N9ceqPVr 5056 wren "$WHEAD" 1796100000 1
  run "$BATS_TEST_DIRNAME/../scripts/werk-rerun" 5056
  [ "$status" -eq 0 ] || { echo "$output"; return 1; }
  [ ! -e "$T/started" ] || { echo "werk-rerun enqueued a run itself: $(cat "$T/started")"; return 1; }
  echo "$output" | grep -qF 'start it the ordinary way: /cw 5056' || { echo "$output"; return 1; }
  [ "$(cat "$WERK_TEST_RUNS/rerun-5056")" = "$(printf '03570rGcx4HAz5N9ceqPVr\t%s' "$WHEAD")" ] || { cat "$WERK_TEST_RUNS/rerun-5056"; return 1; }
  echo "$output" | grep -qF 'reruns 1 suite(s) of run 03570rGcx4HAz5N9ceqPVr' || { echo "$output"; return 1; }
  echo "$output" | grep -qF 'platform/tests/public-apex-page-routes.bats' || { echo "$output"; return 1; }
}

@test "AC2 NEGATIVE: werk-rerun on a new commit starts nothing and leaves no request" {
  verb_env
  run_folder 03570rGcx4HAz5N9ceqPVr 5056 wren "$HEAD" 1796100000 1
  run "$BATS_TEST_DIRNAME/../scripts/werk-rerun" 5056
  [ "$status" -ne 0 ] || { echo "$output"; return 1; }
  echo "$output" | grep -q 'a new commit needs a full run' || { echo "$output"; return 1; }
  [ ! -e "$T/started" ] && [ ! -e "$WERK_TEST_RUNS/rerun-5056" ] || return 1
}

# gate-code 2026-12-01 09:02 (rerun.rs:88): werk-test writes `secs` for an unmeasured suite too, and
# its `unmeasured` line as `<path> — <reason>`, never as a unit key
@test "AC2 NEGATIVE: a suite with a secs line but reported unmeasured is rerun, never counted green" {
  run_folder 03570rGcx4HAz5N9ceqPVr 5056 wren "$HEAD" 1796100000 1
  printf 'unmeasured\tplatform/tests/b.bats — not built\n' >> "$WERK_TEST_RUNS/03570rGcx4HAz5N9ceqPVr/ran-unit"
  plan 5056 wren --head "$HEAD"
  [ "$status" -eq 0 ] || { echo "$output"; return 1; }
  echo "$output" | grep -qxF "$(printf 'unit bats\tplatform/tests/b.bats')" || { echo "$output"; return 1; }
}

@test "AC2 NEGATIVE: the round counts a secs-but-unmeasured suite unmeasured, not green" {
  run_folder first 5056 wren "$HEAD" 1796100000 1
  d="$WERK_TEST_RUNS/rerun"; mkdir -p "$d"
  printf 'card\t5056\nrole\twren\nhead\t%s\nstarted\t1796100500\n' "$HEAD" > "$d/meta"
  printf 'first\t1\n' > "$d/rerun-of"
  printf 'bats\tplatform/tests/public-apex-page-routes.bats\n' > "$d/units"
  printf 'unmatched\t0\nsecs\tbats:platform/tests/public-apex-page-routes.bats\t0.1\nunmeasured\tplatform/tests/public-apex-page-routes.bats — not built\n' > "$d/ran-unit"
  round rerun
  [ "$status" -eq 2 ] || { echo "status $status: $output"; return 1; }
  echo "$output" | grep -qF 'public-apex-page-routes.bats unmeasured' || { echo "$output"; return 1; }
}

@test "AC2 NEGATIVE: a run unmeasured outside the suites is never rerun or carried: a full run is needed" {
  run_folder 03570rGcx4HAz5N9ceqPVr 5056 wren "$HEAD" 1796100000 1
  printf 'unmeasured\tplatform/tests — ran nothing\n' > "$WERK_TEST_RUNS/03570rGcx4HAz5N9ceqPVr/ran-ui"
  plan 5056 wren --head "$HEAD"
  [ "$status" -eq 2 ] || { echo "status $status: $output"; return 1; }
  echo "$output" | grep -q 'outside the suites' || { echo "$output"; return 1; }
}

# a step run's world: a git werk with an empty diff, every store and probe on a dead port, a
# stub werk-demo first on PATH, HOME and CHORUS_HOME out of reach
step_world() {
  export CHORUS_WERK_BASE="$T/werks" HOME="$T/h" OWL_API_TESTS="http://127.0.0.1:9/tests" \
    FUSEKI_QUERY="http://127.0.0.1:9/q" ATHENA_MAKE_URL="http://127.0.0.1:9" \
    WERK_STACK_PROBES="x=http://127.0.0.1:9/" WERK_STACK_PROBE_TIMEOUT=1
  # #5175 — this hermetic world unsets CHORUS_HOME, so werk-test cannot classify the werk
  # by git_common_dir and refuses "home-unset". The seam stands in for a real run, where
  # CHORUS_HOME is always set (main.rs: WERK_TEST_KIND only steers the home-unset test path).
  export WERK_TEST_KIND=chorus
  unset CHORUS_HOME CHORUS_STATE_DIR CHORUS_TRACE_ID WERK_TEST_TREE WERK_TEST_REPLAY
  W="$CHORUS_WERK_BASE/kade-5057"; mkdir -p "$W" "$HOME" "$T/bin"
  git -C "$W" init -q && git -C "$W" config user.email t@t && git -C "$W" config user.name t
  git -C "$W" commit -q --allow-empty -m a && git -C "$W" commit -q --allow-empty -m b
  WHEAD="$(git -C "$W" rev-parse HEAD)"
  printf '#!/bin/sh\necho "$@" >> "%s/demo-calls"\n' "$T" > "$T/bin/werk-demo"; chmod +x "$T/bin/werk-demo"
  export PATH="$T/bin:$PATH"
}

# gate-code note: a folder scope runs in again must not keep a rerun-of no request asked for
@test "AC2 NEGATIVE: scope run again with no request removes a stale rerun-of, so the verdict is not a round" {
  step_world; mkdir -p "$WERK_TEST_RUNS/again"; printf 'old\t1\n' > "$WERK_TEST_RUNS/again/rerun-of"
  CHORUS_TRACE_ID=again run "$BIN" scope 5057 kade --scope=diff
  [ "$status" -eq 0 ] || { echo "status $status: $output"; return 1; }
  [ -e "$WERK_TEST_RUNS/again/meta" ] || { echo "scope did not finish: $output"; return 1; }
  [ ! -e "$WERK_TEST_RUNS/again/rerun-of" ] || { echo "stale rerun-of kept: $output"; return 1; }
}

# gate-code note: only dagu's scope step takes the request; a hand run in one process leaves it
@test "AC2 NEGATIVE: a hand run (no step) never takes or narrows on the rerun request" {
  step_world; mkdir -p "$WERK_TEST_RUNS"; printf 'somerun\t%s\n' "$WHEAD" > "$WERK_TEST_RUNS/rerun-5057"
  run "$BIN" 5057 kade
  [ -e "$WERK_TEST_RUNS/rerun-5057" ] || { echo "the hand run consumed the request: $output"; return 1; }
  ! echo "$output" | grep -q 'rerun request\|rerun of ' || { echo "$output"; return 1; }
}
