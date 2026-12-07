#!/usr/bin/env bats
# @test-type: integration — runs every product repo's own suites (from the test registry, #5098)
# @domain: tests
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
SUITES_BIN="${REGISTRY_SUITES_BIN:-${CHORUS_BIN:-$HOME/.chorus/bin}/werk-test}"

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
    src=0; suites="$("$SUITES_BIN" registry-suites "$name" "$root" 2>&1)" || src=$?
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
