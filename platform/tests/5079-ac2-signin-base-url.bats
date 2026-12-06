#!/usr/bin/env bats
# @test-type: unit — runs werk-deploy's #5079 sign-in issuer tests (pure comparison)
# @domain: builds
# @card: #5079
# #5079 AC2: a product's sign-in server base URL must equal the model's identity.issuer; deploy
# reads the live discovery issuer and refuses a mismatch by name.
# NEGATIVE PROOF: a hand-set base URL on the old host, or no discovery answer, is refused
# (in product_signin_issuer_5079.rs).

setup() {
  ROOT="$(cd "$BATS_TEST_DIRNAME/../.." && pwd)"
  cd "$ROOT"
}

@test "#5079 AC2: the sign-in server's base URL must be the model's issuer, with its negative proof" {
  run env CARGO_BUILD_JOBS=2 nice -n 15 cargo test --offline -p werk-deploy --test product_signin_issuer_5079
  echo "$output"
  [ "$status" -eq 0 ]
  echo "$output" | grep -q "test result: ok. 2 passed"
}
