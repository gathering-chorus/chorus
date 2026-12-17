#!/usr/bin/env bats
# @test-type: unit
# @domain: tests
# Covers: platform/scripts/aws-wine-diary-browser-signin.mjs
# #5123 R1 — the real-browser sign-in arm's predicate (signed-in + bottles + a loaded label image) must
# gate: GREEN on the signed-in view, RED on a blank page, a sign-in-error page, and a no-image page —
# each clause proven non-vacuous (#3734). This is R1's own, always-runnable proof of the predicate; the
# live browser sign-in itself is exercised by the AC1 live arm in aws-wine-diary-share.bats.
setup() {
  ROOT="$(cd "$(dirname "$BATS_TEST_FILENAME")/../.." && pwd)"
  BROWSER="$ROOT/platform/scripts/aws-wine-diary-browser-signin.mjs"
  FX="$ROOT/platform/tests/fixtures/5123-browser"
}

@test "the browser-signin arm exists" {
  [ -f "$BROWSER" ] || { echo "missing: $BROWSER"; return 1; }
}

@test "R1 predicate is GREEN on the signed-in view and RED on blank / sign-in-error / no-image" {
  # fail-open on a missing browser runtime (dev-setup gap), mirroring the security-scan SKIP convention
  node -e "require('playwright').chromium.launch({headless:true}).then(b=>b.close()).then(()=>process.exit(0),()=>process.exit(1))" 2>/dev/null \
    || skip "playwright chromium not launchable"
  run node "$BROWSER" --predicate "file://$FX/ok.html"
  [ "$status" -eq 0 ] || { echo "the predicate was RED on the signed-in view — it cannot go green: $output"; return 1; }
  for bad in blank signin-error no-image; do
    run node "$BROWSER" --predicate "file://$FX/$bad.html"
    [ "$status" -ne 0 ] || { echo "the predicate PASSED on $bad.html — that clause cannot fail: $output"; return 1; }
  done
}
