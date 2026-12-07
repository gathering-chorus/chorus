#!/usr/bin/env bats
# @test-type: integration — runs every product repo's own suites (from the test registry, #5098)
# @domain: tests
# @needs: machine — reads the live test registry and this box's product checkouts (#5098: card runs leave it to the nightly; its refusal is proven on fixtures in 5090-product-tests-registered.bats and werk-test product_on_registry_5098.rs)
# @card: #5090
# #5090 AC2: the nightly runs every product's own tests. One case per product suite,
# named "<product>: <suite>", so a red is on the nightly red list by product and suite.
# Products come from their Product rows (platform/scripts/crawl-products --list), the same
# rule the crawler uses. Its suites are the ones the test registry holds for its repo (#5098:
# werk-test registry-suites, the same pick its own card's run makes). A product whose suites the
# registry cannot give (none, one it does not know, or no answer) is a failing case, never green;
# a Product list that cannot be read, or that finds no product repo, is a failing case,
# never zero cases.
# Each suite runs from the product's checkout, exactly as its own card runs it.

LISTER="$(cd "$BATS_TEST_DIRNAME/../.." && pwd)/platform/scripts/crawl-products"
# the werk-test on PATH: in a card's run that is the card's own build (its role slot); the
# installed one predates registry-suites until #5098 lands
SUITES_BIN="${REGISTRY_SUITES_BIN:-$(command -v werk-test || echo "${CHORUS_BIN:-$HOME/.chorus/bin}/werk-test")}"

product_suite() { # <root> <suite>
  cd "$1" || return 1
  bash "$2"
}
no_suites() { echo "$1 — its tests are unmeasured"; return 1; }
list_failed() { echo "$1"; return 1; }

rc=0; out=$("$LISTER" --list 2>&1) || rc=$?  # bats gathers under set -e
if [ "$rc" = 0 ] && [ -z "$out" ]; then
  # zero product repos is never a quiet green: the walk found nothing to measure
  bats_test_function --description "no product repo found" -- list_failed "no Product row has a repo beside ${CHORUS_HOME:-chorus}"
elif [ "$rc" = 0 ]; then
  while IFS=$'\t' read -r name root; do
    [ -n "$name" ] || continue
    # #5098 AC7 — stdout only: the suites, or `refused <why>`. stderr's `not a suite: <name>` notes
    # (Rust and .mjs tests that run inside the suites) are never cases; the card run's plan names them
    src=0; suites="$("$SUITES_BIN" registry-suites "$name" "$root" 2>/dev/null)" || src=$?
    if [ "$src" != 0 ]; then
      bats_test_function --description "$name: no registry suites" -- no_suites "$name: ${suites:-no answer}"
      continue
    fi
    while IFS= read -r suite; do
      [ -n "$suite" ] || continue
      bats_test_function --description "$name: $suite" -- product_suite "$root" "$suite"
    done <<<"$suites"
  done <<<"$out"
else
  bats_test_function --description "product list unreadable" -- list_failed "$out"
fi
