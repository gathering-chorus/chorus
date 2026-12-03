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
WB_MANIFEST="$ROOT/platform/services/werk-build/Cargo.toml"

setup_file() {
  command -v cargo >/dev/null || return 0
  CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-$ROOT/target/$(id -un)}" cargo build -q --manifest-path "$WB_MANIFEST" >&2
}

setup() {
  command -v cargo >/dev/null || skip "no cargo — UNMEASURED here, not green"
  command -v codesign >/dev/null || skip "no codesign — UNMEASURED here, not green"
  WB="${CARGO_TARGET_DIR:-$ROOT/target/$(id -un)}/debug/werk-build"
  [ -x "$WB" ] || skip "werk-build not built"
  B="$(mktemp -d)/bundles/c0ffee"
  mkdir -p "$B/rust" "$B/ts/svc/dist"
  cp /usr/bin/true "$B/rust/widget"
  printf 'export const x = 1;\n' > "$B/ts/svc/dist/index.js"
  CD=$(codesign -dvvv "$B/rust/widget" 2>&1 | sed -n 's/^CDHash=//p')
  SHA=$(cd "$B/ts/svc/dist" && find . -type f | LC_ALL=C sort | xargs shasum -a 256 | shasum -a 256 | cut -d' ' -f1)
  printf '# commit\tc0ffee\nrust\twidget\t%s\trust/widget\nts\tsvc\t%s\tts/svc/dist\n' "$CD" "$SHA" > "$B/manifest.tsv"
}

teardown() { [ -n "${B:-}" ] && rm -rf "$(dirname "$(dirname "$B")")"; }

@test "AC1: a werk build writes one bundle keyed by its commit, and the bundle checks" {
  CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-$ROOT/target/$(id -un)}" run cargo test -q --manifest-path "$WB_MANIFEST" --test e2e e2e_build_in_werk
  [ "$status" -eq 0 ] || { echo "$output" | tail -20; return 1; }
  [[ "$output" == *"1 passed"* ]] || { echo "$output" | tail -5; return 1; }
}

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
