#!/usr/bin/env bats
# @test-type: integration — real git, a real signed binary and a real dist tree in temp folders; no store, no network.
# @domain: builds
# @card: #5060
# @owner: silas
#
# #5060 AC1 — werk-build writes its one build of a commit as a bundle keyed by that
# commit: each Rust binary with its cdhash, each TS dist with its sha256
# (target/bundles/<commit>/manifest.tsv). The steps after it read this bundle.
# NEGATIVE PROOF: a bundle whose file no longer has the manifest's hash is refused,
# for a swapped binary, a changed byte, a changed dist file, and a bundle for another commit.

ROOT="$(cd "$BATS_TEST_DIRNAME/../.." && pwd)"

# #5175 AC18 — the duplicate e2e_build_in_werk compile is dropped (that case runs
# once, in werk-build/tests/e2e.rs; dropped on Jeff's yes 2026-12-28). werk-build is
# resolved through workspace_bin_built: it returns the EXISTING account build when
# warm (the nightly runs on canonical, which already holds target/<account>/debug/
# werk-build; a card's cicd build is global, #3431), and builds it ONCE into the
# target only on a cold bare account — so the suite is never all skips. The build is
# DEBUG (-p werk-build, no --release), never the signed release folder, so it cannot
# reintroduce the #5091 unsigned-clobber (that was a --release build).
setup() {
  command -v codesign >/dev/null || skip "no codesign — UNMEASURED here, not green"
  . "$ROOT/platform/scripts/lib/workspace-bin.sh"
  WB="$(workspace_bin_built "$ROOT" werk-build werk-build any)" \
    || skip "werk-build could not be resolved or built (no cargo?) — UNMEASURED, not green"
  [ -x "$WB" ] || skip "werk-build could not be resolved or built — UNMEASURED, not green"
  B="$(mktemp -d)/bundles/c0ffee"
  mkdir -p "$B/rust" "$B/ts/svc/dist"
  cp /usr/bin/true "$B/rust/widget"
  printf 'export const x = 1;\n' > "$B/ts/svc/dist/index.js"
  CD=$(codesign -dvvv "$B/rust/widget" 2>&1 | sed -n 's/^CDHash=//p')
  SHA=$(cd "$B/ts/svc/dist" && find . -type f | LC_ALL=C sort | xargs shasum -a 256 | shasum -a 256 | cut -d' ' -f1)
  printf '# commit\tc0ffee\nrust\twidget\t%s\trust/widget\nts\tsvc\t%s\tts/svc/dist\n' "$CD" "$SHA" > "$B/manifest.tsv"
}

# return 0 (|| true): when setup skipped before B was set, `[ -n "" ]` is false and
# a bare teardown would exit 1, which bats reports as the test failing rather than
# skipping (#5175 — reddened all 5 skips when workspace_bin found no werk-build).
teardown() { [ -n "${B:-}" ] && rm -rf "$(dirname "$(dirname "$B")")" || true; }

@test "AC1: a bundle whose files match its manifest is read back with every unit" {
  run "$WB" bundle-verify "$B" c0ffee
  [ "$status" -eq 0 ] || { echo "$output"; return 1; }
  [[ "$output" == *"rust	widget	$CD"* ]] && [[ "$output" == *"ts	svc	$SHA"* ]] || { echo "$output"; return 1; }
}

@test "AC1 negative: a different binary in the bundle is refused" {
  cp -f /bin/ls "$B/rust/widget"
  run "$WB" bundle-verify "$B" c0ffee
  [ "$status" -eq 1 ] && [[ "$output" == *"REFUSED"*"widget"*"does not match"* ]] || { echo "$output"; return 1; }
}

@test "AC1 negative: one changed byte in the bundled binary is refused" {
  chmod u+w "$B/rust/widget"; printf 'x' >> "$B/rust/widget"
  run "$WB" bundle-verify "$B" c0ffee
  [ "$status" -eq 1 ] && [[ "$output" == *"REFUSED"*"widget"* ]] || { echo "$output"; return 1; }
}

@test "AC1 negative: a changed dist file is refused" {
  printf 'export const x = 2;\n' > "$B/ts/svc/dist/index.js"
  run "$WB" bundle-verify "$B" c0ffee
  [ "$status" -eq 1 ] && [[ "$output" == *"REFUSED"*"svc"*"does not match"* ]] || { echo "$output"; return 1; }
}

@test "AC1 negative: a bundle asked for under another commit is refused" {
  run "$WB" bundle-verify "$B" deadbeef
  [ "$status" -eq 1 ] && [[ "$output" == *"REFUSED"*"for commit c0ffee, not deadbeef"* ]] || { echo "$output"; return 1; }
}
