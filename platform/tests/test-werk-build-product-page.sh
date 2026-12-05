#!/usr/bin/env bash
# @test-type: integration — werk-build's page build on fixture web/ folders (real npm, no deps)
# @domain: builds
# @card: #5078
# #5078 AC3 (Jeff 17:54) — werk-build builds a target repo's page: when web/package.json exists,
# build_product runs npm ci + npm run build in web/ and web/dist/index.html exists after.
# Exercises platform/services/werk-build/src/lib.rs (build_product_page).
# NEGATIVE PROOF (in the test, counted here): a build that leaves no web/dist fails by name.
set -uo pipefail
ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
out=$(cd "$ROOT/platform/services/werk-build" && CARGO_BUILD_JOBS="${CARGO_BUILD_JOBS:-2}" nice -n 15 cargo test --offline --test product_page_build_5078 2>&1)
got=$(echo "$out" | sed -nE 's/^test result: ok\. ([0-9]+) passed; 0 failed.*/\1/p' | head -1)
nps=$(echo "$out" | grep -c "negative_proof.* \.\.\. ok")
if [ "${got:-0}" = 2 ] && [ "$nps" = 1 ]; then echo "ok   product_page_build_5078: 2/2 (1 negative proof)"; exit 0; fi
echo "FAIL product_page_build_5078: ${got:-none} of 2, $nps negative proofs"; echo "$out" | grep -E "FAILED|panicked|error" | head -5
exit 1
