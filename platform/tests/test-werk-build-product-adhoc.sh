#!/usr/bin/env bash
# @test-type: integration — werk-build's product signer on a freshly compiled binary
# @domain: builds
# @card: #5078
# #5078 AC4 (Jeff 19:51) — product binaries are signed ad hoc with the stable identifier
# com.chorus.product.<bin>, never with a certificate (launchd refused the cert-signed
# wine-diary-api at launch: OS_REASON_CODESIGNING). Exercises platform/services/werk-build/src/lib.rs.
# NEGATIVE PROOF (in the test, counted here): a cert-signed product binary is refused by name.
set -uo pipefail
ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
out=$(cd "$ROOT/platform/services/werk-build" && CARGO_BUILD_JOBS="${CARGO_BUILD_JOBS:-2}" nice -n 15 cargo test --offline --test product_adhoc_5078 2>&1)
got=$(echo "$out" | sed -nE 's/^test result: ok\. ([0-9]+) passed; 0 failed.*/\1/p' | head -1)
nps=$(echo "$out" | grep -c "negative_proof.* \.\.\. ok")
if [ "${got:-0}" = 3 ] && [ "$nps" = 2 ]; then echo "ok   product_adhoc_5078: 3/3 (2 negative proofs)"; exit 0; fi
echo "FAIL product_adhoc_5078: ${got:-none} of 3, $nps negative proofs"; echo "$out" | grep -E "FAILED|panicked|error" | head -5
exit 1
