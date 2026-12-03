#!/usr/bin/env bats
# @test-type: unit — athena-deploy's own compaction tests (cargo, no store, no network).
# @domain: persistence
# @card: #5058
# @owner: silas
#
# #5058 AC2 — staging no longer grows per run. TDB2 never frees what a PUT replaced, so
# every `athena-deploy staging copy` left a whole model behind (384 GB on 2026-12-01).
# The copy now compacts staging (`deleteOld=true`) before it writes its manifest and stamp,
# waits for the task, and first waits out a compaction an earlier run left running.
# Against a Fuseki stand-in on a local port: the POST carries deleteOld=true and the step
# waits for the task, and a whole `staging copy` ends with that compaction (with the call
# taken out of copy(), that test FAILED, 2026-12-02 21:06). NEGATIVE PROOFS: a task that finishes without success fails the step
# and leaves no manifest and no stamp; one still running at the limit fails it; compaction
# refuses the prod dataset.

ROOT="$(cd "$BATS_TEST_DIRNAME/../.." && pwd)"
CRATE="$ROOT/platform/services/athena-deploy"

NAMED=(
  compact_drops_the_old_generation
  negative_proof_compact_refuses_prod
  reads_the_task_id_fuseki_answers
  a_task_is_running_until_finished_and_failed_unless_success
  compaction_posts_delete_old_and_waits_for_the_task
  a_staging_copy_ends_by_compacting_staging
  negative_proof_a_failed_compaction_fails_the_copy_step
  negative_proof_a_failed_compaction_leaves_no_manifest_and_no_stamp
  a_compaction_still_running_at_the_limit_fails_the_step
  a_compaction_left_running_is_waited_for_never_stacked
  running_compactions_reads_only_unfinished_compact_tasks
)

@test "AC2: copy compacts staging before its manifest and stamp, refuses prod, waits for success, never stacks" {
  CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-$ROOT/target/$(id -un)}" run cargo test --manifest-path "$CRATE/Cargo.toml" --lib -- staging::tests::
  [ "$status" -eq 0 ] || { echo "$output" | tail -20; return 1; }
  # each named test ran and passed (a renamed or deleted one fails here, never passes vacuously)
  for n in "${NAMED[@]}"; do
    [[ "$output" == *"staging::tests::$n ... ok"* ]] || { echo "not run or not ok: $n"; return 1; }
  done
}
