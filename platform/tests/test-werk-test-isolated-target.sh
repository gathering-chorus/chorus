#!/usr/bin/env bash
# @test-type: unit
# @domain: builds
# #5091 AC1 — a test suite's own cargo builds in the werk's -suite target, never the
# account's release folder that werk-build signs. On 2026-12-06 a bats ran
# `cargo test -p chorus-runner` with no CARGO_TARGET_DIR pin; cargo relinked
# chorus-runner UNSIGNED into the one account target over werk-build's signed binary,
# and #5081's land refused the unsigned copy at deploy-prod. apply_suite_world now pins
# a suite's cargo to <werk>/target/<account>-suite.
#
# This proves the on-disk consequence with a TINY fixture crate (Wren 20:51: never
# chorus-runner — a full release build is minutes): a signed binary in the account
# folder survives a cargo build aimed at the -suite folder, and is CLOBBERED by one
# aimed at the account folder (the #5081 vector — the reachable red).
set -uo pipefail
fail=0
check() { if [ "$2" = "$3" ]; then echo "ok   $1 ($3)"; else echo "FAIL $1: got '$2', want '$3'"; fail=1; fi; }

# codesign is macOS-only (build-signed.sh skips it off mac, #3684). Without it there is
# no signature to clobber, so the proof cannot run — UNMEASURED, never a silent pass.
if [ "$(uname -s)" != "Darwin" ] || ! command -v codesign >/dev/null 2>&1 || ! command -v cargo >/dev/null 2>&1; then
  echo "UNMEASURED: needs macOS + codesign + cargo (the signature this proves cannot exist here)"
  exit 2
fi

T=$(mktemp -d); trap 'rm -rf "$T"' EXIT
CRATE="$T/fixture"; mkdir -p "$CRATE/src"
cat > "$CRATE/Cargo.toml" <<'TOML'
[package]
name = "wt5091fixture"
version = "0.0.0"
edition = "2021"

[[bin]]
name = "sentinel"
path = "src/main.rs"
TOML
echo 'fn main() { println!("sentinel"); }' > "$CRATE/src/main.rs"

ACCOUNT="$T/target/account"      # stands in for <werk>/target/<account> (werk-build signs here)
SUITE="$T/target/account-suite"  # stands in for suite_target_dir (a suite's own cargo)

# 1) werk-build's world: build into the account folder and SIGN it (Chorus Local Signing
#    is a cert; a self-signed ad-hoc identity is enough to prove "is it still signed").
CARGO_TARGET_DIR="$ACCOUNT" cargo build --release --quiet --manifest-path "$CRATE/Cargo.toml" >/dev/null 2>&1
SIGNED="$ACCOUNT/release/sentinel"
codesign --force --sign - --identifier com.chorus.test.sentinel "$SIGNED" >/dev/null 2>&1
codesign -v "$SIGNED" >/dev/null 2>&1; check "the account binary starts signed" "$?" 0

# 2) THE FIX — a suite's cargo aimed at the -suite folder. The signed account binary is
#    untouched (still verifies), and the suite's build lands in its own folder.
touch "$CRATE/src/main.rs"   # force a relink, as a real suite's cargo would
CARGO_TARGET_DIR="$SUITE" cargo build --release --quiet --manifest-path "$CRATE/Cargo.toml" >/dev/null 2>&1
codesign -v "$SIGNED" >/dev/null 2>&1; check "a suite build in the -suite folder leaves the signed binary untouched" "$?" 0
[ -x "$SUITE/release/sentinel" ] && echo yes || echo no; check "the suite's own build landed in the -suite folder" "$([ -x "$SUITE/release/sentinel" ] && echo yes || echo no)" yes

# 3) NEGATIVE PROOF (the #5081 clobber the fix prevents) — a cargo build aimed at the
#    account folder relinks the binary UNSIGNED over werk-build's signed one. This is the
#    reachable red: if a suite's cargo were ever pointed back at the account target, the
#    signed binary stops verifying, exactly as deploy-prod found on 2026-12-06.
touch "$CRATE/src/main.rs"
CARGO_TARGET_DIR="$ACCOUNT" cargo build --release --quiet --manifest-path "$CRATE/Cargo.toml" >/dev/null 2>&1
codesign -v "$SIGNED" >/dev/null 2>&1; check "NEGATIVE PROOF: a cargo build into the account folder clobbers the signature" "$?" 1

if [ "$fail" -eq 0 ]; then echo "=== 4 passed, 0 failed ==="; else echo "=== some failed ==="; fi
exit "$fail"
