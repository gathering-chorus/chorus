#!/usr/bin/env bats
# @test-type: e2e
# @domain: tests
# Covers: platform/scripts/aws-wine-diary-prove-live.sh
# Covers: platform/scripts/aws-wine-diary-box-deploy.sh
# Covers: platform/scripts/wine-diary-box-mint-by-name.sh
# (AC2's oncall path EXECUTES box-deploy + mint-by-name live, so a change to either re-runs this live
#  proof — which also deploys the box at the fixed base :13611 BEFORE AC5's start-only check, #5115.)
# #5115 AC2 — the LIVE AWS proof: a copy of the diary starts on EC2, a test sign-in lists bottles, then
# it stops. It runs the real proof ONLY on a card run (the werk tree under chorus-werk/, where cicd runs
# as jeffbridwell with his creds) and SKIPS on the nightly (canonical tree) so a scope=all run never
# spins a box — the same card-werk-vs-canonical distinguisher prod-gate.sh uses (#4022; WERK_TEST_NIGHTLY
# is NOT it — werk-test sets that on every run, card runs included). A skip is not a pass: the pass is
# the card run's "PROVE-LIVE OK". The orchestration SHAPE (with stubs) is covered by oncall.bats.
setup(){
  ROOT="$(cd "$(dirname "$BATS_TEST_FILENAME")/../.." && pwd)"
  case "$ROOT" in
    */chorus-werk/*) GATE="" ;;
    *) GATE="canonical tree ($ROOT) — the live AWS proof runs only on the card's cicd, not the nightly" ;;
  esac
}

@test "AC2 live: an AWS copy of the diary starts, signs in, lists bottles, then stops" {
  [ -z "${GATE:-}" ] || skip "$GATE"
  run bash "$ROOT/platform/scripts/aws-wine-diary-prove-live.sh" --live
  [ "$status" -eq 0 ] || { echo "$output"; return 1; }
  [[ "$output" == *"PROVE-LIVE OK"* ]] || { echo "$output"; return 1; }
}
