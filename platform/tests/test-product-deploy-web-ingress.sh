#!/usr/bin/env bash
# @test-type: integration — werk-deploy's page and ingress tests: a fixture account with the real
# product-installer binary, and pure ingress edits on a fixture config; the real account and tunnel
# are never touched
# @domain: builds
# @card: #5078
# #5078 AC2 — the prod deploy installs a product's web/dist (the page rides the release, the
# account's installer unpacks it into <root>/web and names its digest) and writes the tunnel's
# ingress row from the model (public.host, public.path, server.bind), not by hand. Exercises
# platform/services/werk-deploy/src/product_release.rs and platform/scripts/install-product-installer.
# NEGATIVE PROOFS (in the tests, each counted here): a model whose port is another chorus product's
# is refused; a missing chorus model checkout is refused, never passed; a stale row is replaced;
# a failed validate or a page that stops answering rolls back; a wrong or linked page is refused;
# an installer older than pages is refused by name with Jeff's command.
set -uo pipefail
ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
fail=0
run() { (cd "$ROOT/platform/services/werk-deploy" && CARGO_BUILD_JOBS="${CARGO_BUILD_JOBS:-2}" nice -n 15 cargo test --offline --test "$1" 2>&1); }
for suite in product_page_5078:4 product_ingress_5078:4; do
  name=${suite%%:*}; want=${suite##*:}
  out=$(run "$name")
  got=$(echo "$out" | sed -nE 's/^test result: ok\. ([0-9]+) passed; 0 failed.*/\1/p' | head -1)
  if [ "${got:-0}" = "$want" ]; then echo "ok   $name: $got/$want"
  else echo "FAIL $name: ${got:-none} of $want"; echo "$out" | grep -E "FAILED|panicked" | head -5; fail=1; fi
  # a NP that vanished is never read as green
  nps=$(echo "$out" | grep -c "negative_proof.* \.\.\. ok")
  [ "$nps" -ge 2 ] || { echo "FAIL $name: only $nps negative proofs ran"; fail=1; }
done
bash "$ROOT/platform/tests/test-install-product-installer.sh" || fail=1
exit "$fail"
