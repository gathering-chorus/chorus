#!/usr/bin/env bats
# @test-type: unit — a stand-in dagu and athena-deploy record and answer; a throwaway git werk; no live scheduler
# @domain: pipelines
# @card: #5057 AC1 · owner: kade
# #5057 AC1 — a card whose model already passed the athena pipeline starts the ordinary pipeline
# directly, and the start says which model run it relies on. Jeff 2026-11-30 19:15 on #5056:
# "why do we rerun the model for one flaking test" — chorus-werk refused it ("start it with
# chorus-athena so it rehearses on staging first") although athena run 03570aVHX4AfDfIXek5cCr had
# passed that very commit.
#
# athena's success hand-off (werk-v2 under DAG_NAME=athena) records `<run>\t<head>` for the card.
# pipeline-start lets cicd start without athena only when (Silas 2026-12-01 06:41): the recorded
# commit is an ancestor of HEAD, dagu says that run Succeeded, and `athena-deploy scope
# <passed>..HEAD` names no model source. Any doubt refuses, as today.
#
# NEGATIVE PROOFS: a model commit after the pass; a rebase (the passed commit is not an ancestor);
# a scope error; a run dagu does not call Succeeded; no record at all.

setup() {
  export MOB_OPEN_BIN=/usr/bin/true PAIR_RERUN_BIN=/nonexistent CICD_SUPERSEDE_BIN=/usr/bin/true CHORUS_LOG_BIN=/usr/bin/true
  ROOT="$(cd "$(dirname "$BATS_TEST_FILENAME")/../.." && pwd)"
  T="$BATS_TEST_TMPDIR"
  export CHORUS_HOME="$T/home" CHORUS_WERK_BASE="$T/werks" CHORUS_STATE_DIR="$T/state"
  # #5098 — werk-kind (the card's repo label) answers chorus for these chorus-card fixtures
  export WERK_KIND_BIN="$BATS_TEST_TMPDIR/werk-kind"; printf '#!/bin/sh\necho chorus\n' > "$WERK_KIND_BIN"; chmod +x "$WERK_KIND_BIN"
  W="$CHORUS_WERK_BASE/wren-5056"
  mkdir -p "$CHORUS_HOME" "$W/platform/pipelines" "$W/roles/wren/ontology" "$CHORUS_STATE_DIR"
  for p in cicd athena; do touch "$W/platform/pipelines/$p.yaml"; done
  # #5132 — a real werk carries canonical's .gitignore, which ignores the .werk-check-passed receipt (a
  # per-werk runtime marker). Without it the untracked receipt dirties the werk and trips the clean-werk
  # guard (pipeline-start:159) before the model/ancestor checks here can speak — mirror it in the fixture.
  echo '.werk-check-passed' > "$W/.gitignore"
  git -C "$W" init -q && git -C "$W" config user.email t@t && git -C "$W" config user.name t
  git -C "$W" add -A && git -C "$W" commit -qm base
  # a real origin: pipeline-start fetches main to see what the rebase would bring (Wren 07:15).
  # Branch pinned to main: with no init.defaultBranch (the pipeline account) a bare repo's HEAD
  # names master, the clone checks out nothing and its push to main is refused (cicd run 1, 07:42)
  git init -q --bare -b main "$T/origin.git" && git -C "$W" remote add origin "$T/origin.git"
  git -C "$W" push -q origin HEAD:refs/heads/main && git -C "$W" fetch -q origin
  echo 'x a y .' > "$W/roles/wren/ontology/rows.ttl"; git -C "$W" add -A && git -C "$W" commit -qm model
  PASSED="$(git -C "$W" rev-parse HEAD)"
  # athena-deploy scope: a model source in the range named → `model|<path>`; SCOPE_FAIL=1 errors
  export ATHENA_DEPLOY="$T/athena-deploy"
  cat > "$ATHENA_DEPLOY" <<'EOF'
#!/bin/bash
# SCOPE_FAIL breaks only the since-the-pass range, never the card's own origin/main...HEAD read
[ "${SCOPE_FAIL:-0}" = 1 ] && [[ "$3" != origin/main* ]] && { echo "scope: cannot read range $3" >&2; exit 2; }
git -C "$2" diff --name-only "$3" | grep '\.ttl$' | sed 's/^/model|/'
exit 0
EOF
  chmod +x "$ATHENA_DEPLOY"
  # the run's step-log folder as dagu lays it out: deploy-seed's stdout (the commit athena put on
  # staging, as athena-deploy stamps it) beside the success handler's own stdout
  mkdir -p "$T/run"
  printf 'athena-deploy: stamped deployedFromCommit=%s\n' "$PASSED" > "$T/run/skill-athena-deploy-seed.20261201.022454.680.03570aVH.out"
  # dagu: `status --run-id=<id> athena` answers DAGU_STATUS; enqueue records its args
  export DAGU="$T/dagu"
  cat > "$DAGU" <<EOF
#!/bin/bash
case " \$* " in
  *" status "*) echo "\${DAGU_STATUS:-Succeeded - 2026-12-01T02:18:01-05:00}" ;;
  *" enqueue "*) echo "\$@" > "$T/args" ;;
esac
EOF
  chmod +x "$DAGU"
}

# the athena run's success hand-off, as dagu runs it
athena_passes() {
  DAG_NAME=athena DAG_RUN_ID=03570aVHX4AfDfIXek5cCr DAG_RUN_STEP_STDOUT_FILE="${STEP_OUT:-$T/run/onSuccess.20261201.022848.174.03570aVH.out}" \
    run "$ROOT/platform/scripts/werk-v2" 5056 wren
}

test_commit() { echo "$1" > "$W/$2"; git -C "$W" add -A && git -C "$W" commit -qm "$1"; }
# #5132 — a new HEAD (the fix commit) is re-checked by its path, which re-emits the receipt. Mirror that
# here so the cicd build-entry gate (AC3) finds a receipt for the CURRENT HEAD. The companion negative
# proof at the end shows that WITHOUT this fresh receipt the gate refuses — the seed is load-bearing (#3734).
receipt_now() { git -C "$W" rev-parse HEAD > "$W/.werk-check-passed"; }

@test "AC1: athena's success records the run and the commit it passed" {
  athena_passes
  [ "$status" -eq 0 ] || { echo "$output"; return 1; }
  [ "$(cat "$CHORUS_STATE_DIR/athena-pass/5056")" = "$(printf '03570aVHX4AfDfIXek5cCr\t%s' "$PASSED")" ] || { cat "$CHORUS_STATE_DIR/athena-pass/5056"; return 1; }
}

@test "AC1 NEGATIVE: a model commit made while athena ran is not blessed (the record is the commit athena deployed, not HEAD at its end)" {
  echo 'x mid run .' >> "$W/roles/wren/ontology/rows.ttl"; git -C "$W" add -A && git -C "$W" commit -qm midrun
  athena_passes
  [ "$(cut -f2 "$CHORUS_STATE_DIR/athena-pass/5056")" = "$PASSED" ] || { cat "$CHORUS_STATE_DIR/athena-pass/5056"; return 1; }
  rm -f "$T/args"
  run "$ROOT/platform/scripts/pipeline-start" cicd 5056 wren
  [ "$status" -ne 0 ] || { echo "$output"; return 1; }
  echo "$output" | grep -q 'changed the model since' || { echo "$output"; return 1; }
  [ ! -f "$T/args" ]
}

@test "AC1 NEGATIVE: with no deployed commit in athena's seed log, nothing is recorded" {
  STEP_OUT=/nonexistent/onSuccess.out athena_passes
  [ ! -e "$CHORUS_STATE_DIR/athena-pass/5056" ] || { cat "$CHORUS_STATE_DIR/athena-pass/5056"; return 1; }
  echo "$output" | grep -q 'not recorded' || { echo "$output"; return 1; }
}

@test "AC1: a test-only commit after the pass starts cicd directly and names the model run it relies on" {
  athena_passes
  rm -f "$T/args"
  test_commit fix platform/tests-fix.txt
  receipt_now
  run "$ROOT/platform/scripts/pipeline-start" cicd 5056 wren
  [ "$status" -eq 0 ] || { echo "$output"; return 1; }
  [[ "$(cat "$T/args")" == *" enqueue $W/platform/pipelines/cicd.yaml -- CARD=5056 ROLE=wren" ]] || { cat "$T/args"; return 1; }
  echo "$output" | grep -q "athena run 03570aVHX4AfDfIXek5cCr passed the model at ${PASSED:0:9}" || { echo "$output"; return 1; }
}

@test "AC1 NEGATIVE: a model commit after the pass is refused as today" {
  athena_passes
  rm -f "$T/args"
  echo 'x b z .' >> "$W/roles/wren/ontology/rows.ttl"; git -C "$W" add -A && git -C "$W" commit -qm model2
  run "$ROOT/platform/scripts/pipeline-start" cicd 5056 wren
  [ "$status" -ne 0 ] || { echo "$output"; return 1; }
  echo "$output" | grep -q 'start it with chorus-athena' || { echo "$output"; return 1; }
  echo "$output" | grep -q 'changed the model since' || { echo "$output"; return 1; }
  [ ! -f "$T/args" ]
}

@test "AC1 NEGATIVE: a model change another card landed on main after the pass is refused (the rebase would land it unrehearsed)" {
  athena_passes
  rm -f "$T/args"
  git clone -q -b main "$T/origin.git" "$T/other" && git -C "$T/other" config user.email t@t && git -C "$T/other" config user.name t
  mkdir -p "$T/other/roles/silas/ontology" && echo 'y b z .' > "$T/other/roles/silas/ontology/theirs.ttl"
  git -C "$T/other" add -A && git -C "$T/other" commit -qm theirs && git -C "$T/other" push -q origin HEAD:main
  test_commit fix platform/tests-fix.txt
  run "$ROOT/platform/scripts/pipeline-start" cicd 5056 wren
  [ "$status" -ne 0 ] || { echo "$output"; return 1; }
  echo "$output" | grep -q 'main gained a model change since athena run 03570aVHX4AfDfIXek5cCr' || { echo "$output"; return 1; }
  echo "$output" | grep -q 'roles/silas/ontology/theirs.ttl' || { echo "$output"; return 1; }
  [ ! -f "$T/args" ]
}

@test "AC1: a code-only change landed on main after the pass does not stop the direct start" {
  athena_passes
  rm -f "$T/args"
  git clone -q -b main "$T/origin.git" "$T/other" && git -C "$T/other" config user.email t@t && git -C "$T/other" config user.name t
  echo code > "$T/other/theirs.txt"; git -C "$T/other" add -A && git -C "$T/other" commit -qm theirs && git -C "$T/other" push -q origin HEAD:main
  test_commit fix platform/tests-fix.txt
  receipt_now
  run "$ROOT/platform/scripts/pipeline-start" cicd 5056 wren
  [ "$status" -eq 0 ] || { echo "$output"; return 1; }
  [ -f "$T/args" ] || return 1
}

@test "AC1 NEGATIVE: main that cannot be read refuses (fail closed)" {
  athena_passes
  rm -f "$T/args"
  test_commit fix platform/tests-fix.txt
  git -C "$W" remote set-url origin "$T/no-such-origin.git"
  run "$ROOT/platform/scripts/pipeline-start" cicd 5056 wren
  [ "$status" -ne 0 ] || { echo "$output"; return 1; }
  echo "$output" | grep -q 'could not read main' || { echo "$output"; return 1; }
  [ ! -f "$T/args" ]
}

@test "AC1 NEGATIVE: a rebase (the passed commit is no ancestor of HEAD) is refused" {
  athena_passes
  rm -f "$T/args"
  git -C "$W" reset -q --hard HEAD~1
  mkdir -p "$W/roles/wren/ontology"; echo 'x a y .' > "$W/roles/wren/ontology/rows.ttl"; echo other > "$W/other.txt"; git -C "$W" add -A && git -C "$W" commit -qm rebased
  run "$ROOT/platform/scripts/pipeline-start" cicd 5056 wren
  [ "$status" -ne 0 ] || { echo "$output"; return 1; }
  echo "$output" | grep -q 'not an ancestor' || { echo "$output"; return 1; }
  [ ! -f "$T/args" ]
}

@test "AC1 NEGATIVE: a scope error refuses (fail closed)" {
  athena_passes
  rm -f "$T/args"
  test_commit fix platform/tests-fix.txt
  SCOPE_FAIL=1 run "$ROOT/platform/scripts/pipeline-start" cicd 5056 wren
  [ "$status" -ne 0 ] || { echo "$output"; return 1; }
  echo "$output" | grep -q "could not read the model change since athena run 03570aVHX4AfDfIXek5cCr" || { echo "$output"; return 1; }
  [ ! -f "$T/args" ]
}

@test "AC1 NEGATIVE: a recorded run dagu does not call Succeeded is refused" {
  athena_passes
  rm -f "$T/args"
  test_commit fix platform/tests-fix.txt
  DAGU_STATUS="Failed - 2026-12-01T02:18:01-05:00" run "$ROOT/platform/scripts/pipeline-start" cicd 5056 wren
  [ "$status" -ne 0 ] || { echo "$output"; return 1; }
  echo "$output" | grep -q 'not Succeeded' || { echo "$output"; return 1; }
  [ ! -f "$T/args" ]
}

@test "AC1 NEGATIVE: with no athena pass recorded, a model card is refused as today" {
  run "$ROOT/platform/scripts/pipeline-start" cicd 5056 wren
  [ "$status" -ne 0 ] || { echo "$output"; return 1; }
  echo "$output" | grep -q 'start it with chorus-athena so it rehearses on staging first' || { echo "$output"; return 1; }
  [ ! -f "$T/args" ]
}

# gate-code 2026-12-01 09:02 (pipeline-start:151): the guards read commit ranges only, and cicd's
# first step commits whatever is uncommitted, so an uncommitted model edit would land unrehearsed
@test "AC1 NEGATIVE: uncommitted changes in the werk refuse the direct start (cicd would commit them unrehearsed)" {
  athena_passes
  rm -f "$T/args"
  test_commit fix platform/tests-fix.txt
  echo 'x uncommitted .' >> "$W/roles/wren/ontology/rows.ttl"
  run "$ROOT/platform/scripts/pipeline-start" cicd 5056 wren
  [ "$status" -ne 0 ] || { echo "$output"; return 1; }
  echo "$output" | grep -q 'uncommitted' || { echo "$output"; return 1; }
  [ ! -f "$T/args" ]
}

# gate-code (pipeline-start:147): read dagu's word as every other reader does — stdout only, any case
@test "AC1: a run dagu reports in lower case as succeeded still counts; stderr noise does not decide" {
  athena_passes
  rm -f "$T/args"
  test_commit fix platform/tests-fix.txt
  receipt_now
  DAGU_STATUS="succeeded - 2026-12-01T02:18:01-05:00" run "$ROOT/platform/scripts/pipeline-start" cicd 5056 wren
  [ "$status" -eq 0 ] || { echo "$output"; return 1; }
}

# #5132 NEGATIVE PROOF (the companion to receipt_now): the model passed and nothing changed since, so the
# model-pass checks all clear — but the fix commit was never re-checked, so there is no card.check.passed
# receipt for THIS HEAD. The cicd build-entry gate (AC3) must refuse; otherwise an unchecked fix rides a
# stale model pass into cicd. This is the state that makes the receipt seed above load-bearing, not paint.
@test "#5132 NEGATIVE: a fix commit after the pass with no fresh check receipt is refused at the build-entry gate" {
  athena_passes
  rm -f "$T/args"
  test_commit fix platform/tests-fix.txt
  # deliberately NO receipt_now — HEAD moved past the receipt athena wrote, so it is stale for this HEAD
  run "$ROOT/platform/scripts/pipeline-start" cicd 5056 wren
  [ "$status" -ne 0 ] || { echo "$output"; return 1; }
  echo "$output" | grep -q 'must be re-checked before cicd' || { echo "$output"; return 1; }
  [ ! -f "$T/args" ]
}
