#!/usr/bin/env bats
# @test-type: unit
# @domain: tests
# Covers: platform/scripts/aws-wine-diary-share.sh
# #5123 AC3 — the box comes up on demand and tears down; it boots from the PREBUILT image with NO
# on-box compile (the #5115 AC3 contract). Hermetic (no AWS): the script's shape is asserted here;
# the behavioral box up/stop is proven in AC1's live arm (aws-wine-diary-share.bats).
setup() {
  ROOT="$(cd "$(dirname "$BATS_TEST_FILENAME")/../.." && pwd)"
  SHARE="$ROOT/platform/scripts/aws-wine-diary-share.sh"
}

@test "AC3 hermetic: share.sh has a start (up) and a teardown, and boots from the image (no on-box compile)" {
  [ -f "$SHARE" ] || { echo "share script missing at $SHARE"; return 1; }
  grep -Eq 'up\)' "$SHARE" || { echo "no start (up) path in share.sh"; return 1; }
  grep -Eq 'teardown|trap |stop-instances' "$SHARE" || { echo "no teardown in share.sh"; return 1; }
  # strip full-line comments first, else the grep matches this script's own prose about cargo (#3725)
  compile=$(grep -vE '^[[:space:]]*#' "$SHARE" | grep -nE 'cargo build|cargo install|rustup|npm (ci|install|run build)' || true)
  [ -z "$compile" ] || { echo "on-box compile in the share path:"; echo "$compile"; return 1; }
}

@test "AC3 NEGATIVE PROOF: an on-box compile added to the share path is caught" {
  tmp="$BATS_TEST_TMPDIR/share.sh"; { cat "$SHARE"; echo 'cargo build --release'; } > "$tmp"
  compile=$(grep -vE '^[[:space:]]*#' "$tmp" | grep -nE 'cargo build|cargo install|rustup' || true)
  [ -n "$compile" ] || { echo "the no-compile check cannot catch an added cargo build"; return 1; }
}
