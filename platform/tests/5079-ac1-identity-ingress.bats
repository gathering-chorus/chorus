#!/usr/bin/env bats
# @test-type: unit — runs werk-deploy's #5079 identity-route tests (fixture models and configs)
# @domain: builds
# @card: #5079
# #5079 AC1: werk-deploy writes a whole-host tunnel ingress row for a product's sign-in host,
# read from identity.issuer and identity.bind: added, replaced when stale, left alone when equal,
# rolled back on a failed validate.
# NEGATIVE PROOF: a sign-in host on lightlifeurbangardens.com, the API's own port, or a port
# another chorus product binds is refused before anything ships (in product_identity_5079.rs).

setup() {
  ROOT="$(cd "$BATS_TEST_DIRNAME/../.." && pwd)"
  cd "$ROOT"
}

@test "#5079 AC1: the sign-in host's ingress row comes from the model, with its negative proofs" {
  run env CARGO_BUILD_JOBS=2 nice -n 15 cargo test --offline -p werk-deploy --test product_identity_5079
  echo "$output"
  [ "$status" -eq 0 ]
  # all nine ran (seven of them negative proofs), none filtered away
  echo "$output" | grep -q "test result: ok. 9 passed"
}
