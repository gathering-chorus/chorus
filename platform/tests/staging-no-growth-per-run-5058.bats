#!/usr/bin/env bats
# @test-type: unit — athena-deploy's own compaction tests (cargo, no store, no network).
# @domain: athena
# @card: #5058
# @owner: silas
#
# #5058 AC2 — staging no longer grows per run. TDB2 never frees what a PUT replaced, so
# every `athena-deploy staging copy` left a whole model behind (384 GB on 2026-12-01).
# The copy now ends with Fuseki's compaction, `deleteOld=true`, and waits for its task.
# NEGATIVE PROOF: with the compact call taken out of copy(), the ordering test fails
# (run 2026-12-02 20:33: the_copy_compacts_after_writing_its_manifest FAILED); a task that
# finishes without success is a failure, and compaction refuses the prod dataset.

ROOT="$(cd "$BATS_TEST_DIRNAME/../.." && pwd)"
CRATE="$ROOT/platform/services/athena-deploy"

@test "AC2: copy compacts staging after the manifest, refuses prod, waits for success" {
  CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-$ROOT/target/$(id -un)}" run cargo test --manifest-path "$CRATE/Cargo.toml" --lib -- \
    staging::tests::compact_drops_the_old_generation staging::tests::negative_proof_compact_refuses_prod \
    staging::tests::reads_the_task_id_fuseki_answers staging::tests::a_task_is_running_until_finished_and_failed_unless_success \
    staging::tests::the_copy_compacts_after_writing_its_manifest
  [ "$status" -eq 0 ] || { echo "$output" | tail -20; return 1; }
  [[ "$output" == *"test result: ok. 5 passed"* ]] || { echo "$output" | tail -5; return 1; }
}
