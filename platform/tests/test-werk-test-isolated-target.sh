#!/usr/bin/env bash
# @test-type: unit
# @domain: builds
# #5091 AC1 — a test suite's own cargo builds in the werk's -suite target, never the
# account's release folder that werk-build signs. On 2026-12-06 a bats ran
# `cargo test -p chorus-runner` with no CARGO_TARGET_DIR pin; cargo relinked
# chorus-runner into the one account target over werk-build's signed binary, and #5081's
# land refused it at deploy-prod (Identifier chorus_runner-<hash>, no Authority).
# apply_suite_world now pins a suite's cargo to <werk>/target/<account>-suite.
#
# Discriminator (Kade's slice-1 review, 21:05): on arm64 `ld` linker-signs every link, so
# `codesign -v` passes a relinked binary either way — it cannot tell signed from clobbered.
# What changes is the IDENTIFIER: werk-build sets com.chorus.*; a cargo relink resets it to
# the linker's default. So this reads `codesign -dv` Identifier, the same fact slice 2's
# gate keys on. Tiny fixture crate (Wren 20:51: never chorus-runner — a full build is minutes).
set -uo pipefail
fail=0; pass=0
check() { if [ "$2" = "$3" ]; then echo "ok   $1 ($3)"; pass=$((pass+1)); else echo "FAIL $1: got '$2', want '$3'"; fail=$((fail+1)); fi; }

# codesign is macOS-only (build-signed.sh skips it off mac, #3684). Without it there is no
# identifier to reset, so the proof cannot run — UNMEASURED, never a silent pass.
if [ "$(uname -s)" != "Darwin" ] || ! command -v codesign >/dev/null 2>&1 || ! command -v cargo >/dev/null 2>&1; then
  echo "UNMEASURED: needs macOS + codesign + cargo (the signature this proves cannot exist here)"
  exit 2
fi

id_of() { codesign -dvv "$1" 2>&1 | sed -n 's/^Identifier=//p' | head -1; }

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
SIGNED="$ACCOUNT/release/sentinel"
build() { CARGO_TARGET_DIR="$1" cargo build --release --quiet --manifest-path "$CRATE/Cargo.toml" >/dev/null 2>&1; }

# 1) werk-build's world: build into the account folder and sign it with the Chorus-style
#    identifier (a cert needs a keychain; the explicit --identifier is the fact we assert).
build "$ACCOUNT"
codesign --force --sign - --identifier com.chorus.test.sentinel "$SIGNED" >/dev/null 2>&1
check "the account binary starts signed as com.chorus.test.sentinel" "$(id_of "$SIGNED")" "com.chorus.test.sentinel"

# 2) THE FIX — a suite's cargo aimed at the -suite folder. The account binary's identifier
#    is untouched, and the suite's own build lands in its own folder.
touch "$CRATE/src/main.rs"   # force a relink, as a real suite's cargo would
build "$SUITE"
check "a suite build in the -suite folder leaves the account identifier intact" "$(id_of "$SIGNED")" "com.chorus.test.sentinel"
SUITEBIN=no; [ -x "$SUITE/release/sentinel" ] && SUITEBIN=yes
check "the suite's own build landed in the -suite folder" "$SUITEBIN" yes

# 3) NEGATIVE PROOF (the #5081 clobber the fix prevents) — a cargo build aimed at the
#    account folder relinks the binary, and ld resets the identifier off com.chorus.*. This
#    is the reachable red: if a suite's cargo were ever pointed back at the account target,
#    the signed identity is lost, exactly as deploy-prod found on 2026-12-06.
touch "$CRATE/src/main.rs"
build "$ACCOUNT"
CHANGED=same; [ "$(id_of "$SIGNED")" != "com.chorus.test.sentinel" ] && CHANGED=changed
check "NEGATIVE PROOF: a cargo build into the account folder resets the identifier (clobber)" "$CHANGED" "changed"

echo "=== $pass passed, $fail failed ==="
exit "$fail"
