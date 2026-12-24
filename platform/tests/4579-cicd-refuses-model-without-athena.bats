#!/usr/bin/env bats
# @test-type: unit — stand-in git and dagu record their calls; no live scheduler
# @domain: pipelines
# @card: 4579 · owner: kade
# What happened (10-18 20:06): #4579 changed the model (a .ttl and a
# model-retirements.jsonl line) and was started with werk-v2, the cicd
# pipeline. The athena pipeline's staging rehearsal (copy, deploy-seed,
# validate) never ran, so the retirement's damage went straight to prod.
# Now cicd refuses a card whose diff changes the model unless the athena
# pipeline is the one starting it (athena.yaml hands off to werk-v2 itself).

setup() {
  export MOB_OPEN_BIN=/usr/bin/true  # #4789 — no open mob; never read the live dagu from a unit test
  ROOT="$(cd "$(dirname "$BATS_TEST_FILENAME")/../.." && pwd)"
  export CHORUS_HOME="$BATS_TEST_TMPDIR/home" CHORUS_WERK_BASE="$BATS_TEST_TMPDIR/werks"
  # #5098 — werk-kind (the card's repo label) answers chorus for these chorus-card fixtures
  export WERK_KIND_BIN="$BATS_TEST_TMPDIR/werk-kind"; printf '#!/bin/sh\necho chorus\n' > "$WERK_KIND_BIN"; chmod +x "$WERK_KIND_BIN"
  W="$CHORUS_WERK_BASE/kade-4579"
  mkdir -p "$CHORUS_HOME" "$W/platform/pipelines" "$CHORUS_WERK_BASE/kade-bin" "$BATS_TEST_TMPDIR/bin"
  touch "$W/platform/pipelines/cicd.yaml"
  export DAGU="$BATS_TEST_TMPDIR/dagu"
  printf '#!/bin/sh\necho "$@" > "%s/args"\n' "$BATS_TEST_TMPDIR" > "$DAGU"; chmod +x "$DAGU"
  export PATH="$BATS_TEST_TMPDIR/bin:$PATH"
  unset DAG_NAME
}

diff_is() { # the stand-in git answers the card's diff with these paths, and a fixed HEAD for rev-parse
  # #5132 — pipeline-start now also reads HEAD (rev-parse) for the AC3 build-entry receipt gate. The old
  # stub answered every git call with the diff paths; give rev-parse its own fixed sha so the gate has a
  # HEAD to compare, and seed_receipt below writes a matching receipt.
  cat > "$BATS_TEST_TMPDIR/bin/git" <<EOF
#!/bin/sh
case " \$* " in
  *" rev-parse "*) echo deadbeefcafe ;;
  *) printf '%s\n' $* ;;
esac
EOF
  chmod +x "$BATS_TEST_TMPDIR/bin/git"
}
# #5132 — werk-v2's direct path now routes to the CARD pipeline (pull→code→check→handoff), where the
# model-routing lives (werk-card handoff) and the card-routing itself is proven by the AC1 e2e
# (pull_routes_through_card_pipeline). This suite's charter is the cicd BUILD-entry refusal, so it drives
# `pipeline-start cicd` directly — exactly where the model block AND the AC3 receipt gate fire.
start_cicd() { run "$ROOT/platform/scripts/pipeline-start" cicd 4579 kade; }
seed_receipt() { echo deadbeefcafe > "$W/.werk-check-passed"; }  # a receipt for the stub's rev-parse HEAD

@test "negative proof: a .ttl change started as cicd is refused, nothing enqueued" {
  diff_is roles/kade/ontology/werk-domains.ttl platform/api/src/server.ts
  start_cicd
  [ "$status" -ne 0 ]
  [[ "$output" == *"changes the model (roles/kade/ontology/werk-domains.ttl)"*"chorus-athena"* ]] || { echo "$output"; return 1; }
  [ ! -f "$BATS_TEST_TMPDIR/args" ]
}

@test "negative proof: a retirement line alone is a model change too" {
  diff_is designing/schemas/model-retirements.jsonl
  start_cicd
  [ "$status" -ne 0 ]
  [[ "$output" == *"designing/schemas/model-retirements.jsonl"* ]] || { echo "$output"; return 1; }
  [ ! -f "$BATS_TEST_TMPDIR/args" ]
}

@test "the athena pipeline's own hand-off starts cicd for a model change" {
  diff_is roles/kade/ontology/werk-domains.ttl
  DAG_NAME=athena run "$ROOT/platform/scripts/werk-v2" 4579 kade
  [ "$status" -eq 0 ] || { echo "$output"; return 1; }
  [[ "$(cat "$BATS_TEST_TMPDIR/args")" == *" enqueue $W/platform/pipelines/cicd.yaml -- CARD=4579 ROLE=kade" ]] || return 1
}

@test "a card with no model change starts as cicd" {
  diff_is platform/services/athena-deploy/src/lib.rs
  seed_receipt
  start_cicd
  [ "$status" -eq 0 ] || { echo "$output"; return 1; }
  [ -f "$BATS_TEST_TMPDIR/args" ]
}

# #5132 NEGATIVE PROOF (companion to seed_receipt): the same no-model card, but with no card.check.passed
# receipt, is refused at the cicd build-entry gate — nothing enqueued. Remove seed_receipt above and that
# case goes red here, so the receipt is load-bearing, not green-paint (#3734).
@test "#5132 NEGATIVE: a no-model card with no check receipt is refused at the build-entry gate" {
  diff_is platform/services/athena-deploy/src/lib.rs
  # deliberately NO seed_receipt
  start_cicd
  [ "$status" -ne 0 ] || { echo "$output"; return 1; }
  [[ "$output" == *"no card.check.passed receipt"* ]] || { echo "$output"; return 1; }
  [ ! -f "$BATS_TEST_TMPDIR/args" ]
}

# #5132 — these two #4718 cases prove the model-change CLASSIFIER (shared model_scope: a Fuseki
# config / test fixture is not a model change; an ontology .ttl is). #5132 moved werk-v2's direct
# path onto the CARD pipeline (pipeline-start card), where the classifier now fires inside the dagu
# werk-card handoff step — not synchronously, so a unit test driving bare werk-v2 dies first at the
# card.yaml canonical-workflow check and never reaches the classifier (case 7's refusal couldn't
# fire). The classifier also runs synchronously at the cicd BUILD-entry (pipeline-start cicd), where
# cases 1-2 already prove it refuses a .ttl by name. So drive these through start_cicd, this suite's
# charter entry, exactly like cases 1-2 (negative) and case 4 (positive, with the receipt).
@test "#4718: a Fuseki server config or a test fixture is not a model change, so it starts as cicd" {
  diff_is platform/scripts/launchagents-canonical/fuseki-config-server.ttl platform/tests/fixtures/x-good.ttl platform/scripts/fuseki-ctl
  seed_receipt
  start_cicd
  [ "$status" -eq 0 ] || { echo "$output"; return 1; }
  [ -e "$BATS_TEST_TMPDIR/args" ] || return 1
}

@test "#4718 negative proof: an ontology .ttl beside a Fuseki config is still refused" {
  diff_is platform/scripts/launchagents-canonical/fuseki-config-server.ttl roles/kade/ontology/werk-domains.ttl
  start_cicd
  [ "$status" -ne 0 ] || return 1
  [[ "$output" == *"roles/kade/ontology/werk-domains.ttl"* ]] || return 1
  [[ "$output" != *"fuseki-config-server.ttl"* ]] || return 1
  [ ! -e "$BATS_TEST_TMPDIR/args" ] || return 1
}
