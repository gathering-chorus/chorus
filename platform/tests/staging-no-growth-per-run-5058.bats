#!/usr/bin/env bats
# @test-type: unit — athena-deploy's own compaction tests (cargo, no store, no network).
# @domain: athena
# @card: #5058
# @owner: silas
#
# #5058 AC2 — staging no longer grows per run. TDB2 never frees what a PUT replaced, so
# every `athena-deploy staging copy` left a whole model behind (384 GB on 2026-12-01).
# The copy now ends with Fuseki's compaction, `deleteOld=true`, and waits for its task.
# Against a Fuseki stand-in on a local port: the POST carries deleteOld=true and the step
# waits for the task, and a whole `staging copy` ends with that compaction (with the call
# taken out of copy(), that test FAILED, 2026-12-02 21:06). NEGATIVE PROOFS: a task that finishes without success fails the step,
# and compaction refuses the prod dataset.

ROOT="$(cd "$BATS_TEST_DIRNAME/../.." && pwd)"
CRATE="$ROOT/platform/services/athena-deploy"

@test "AC2: copy compacts staging after the manifest, refuses prod, waits for success" {
  CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-${CHORUS_CARGO_TARGET:-$HOME/.chorus/cargo-target}}" run cargo test --manifest-path "$CRATE/Cargo.toml" --lib -- \
    staging::tests::compact_drops_the_old_generation staging::tests::negative_proof_compact_refuses_prod \
    staging::tests::reads_the_task_id_fuseki_answers staging::tests::a_task_is_running_until_finished_and_failed_unless_success \
    staging::tests::compaction_posts_delete_old_and_waits_for_the_task staging::tests::a_staging_copy_ends_by_compacting_staging staging::tests::negative_proof_a_failed_compaction_fails_the_copy_step
  [ "$status" -eq 0 ] || { echo "$output" | tail -20; return 1; }
  [[ "$output" == *"test result: ok. 7 passed"* ]] || { echo "$output" | tail -5; return 1; }
}
