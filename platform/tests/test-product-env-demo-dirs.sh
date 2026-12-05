#!/usr/bin/env bash
# @test-type: unit — runs werk-deploy's product_env unit tests; no launchd, no live product
# @domain: builds
# @card: #5078
# #5078 AC1 — a product demo never points at a prod folder: the demo env gives a web product
# SERVER_STATIC_DIR=<werk>/web/dist and SERVER_BYTES_DIR=<demo_dir>/bytes, every path setting the
# model declares (read from the generated api/src/model.rs SETTINGS) must be overridden, and a
# page whose web/dist was never built is refused by name. Exercises
# platform/services/werk-deploy/src/product_env.rs.
# NEGATIVE PROOF (in the unit tests, counted here): with a path key removed, the demo is refused
# by that key's name; a prod bytes path is refused as a live surface; a model that declares a
# page with no web/ is refused; an unbuilt web/dist is refused.
set -uo pipefail
ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
out=$(cd "$ROOT/platform/services/werk-deploy" && CARGO_BUILD_JOBS="${CARGO_BUILD_JOBS:-2}" nice -n 15 \
  cargo test --offline --lib product_env::tests:: 2>&1)
want=(the_demo_serves_the_werk_page_and_keeps_bytes_in_the_demo_dir_5078
      negative_proof_missing_prod_or_unbuilt_demo_dirs_are_refused_5078
      the_model_s_declared_path_settings_are_read_from_the_generated_settings_5078)
fail=0
for t in "${want[@]}"; do
  if echo "$out" | grep -q "product_env::tests::$t \.\.\. ok"; then echo "ok   $t"
  else echo "FAIL $t did not run and pass"; fail=1; fi
done
# a test that vanished or a filter that matched nothing is never read as green
n=$(echo "$out" | sed -nE 's/^test result: ok\. ([0-9]+) passed; 0 failed.*/\1/p' | head -1)
[ "${n:-0}" -ge 10 ] && echo "ok   all product_env tests pass ($n)" || { echo "FAIL product_env tests: ${n:-none} passed"; echo "$out" | grep -E "FAILED|panicked" | head; fail=1; }
exit "$fail"
