#!/usr/bin/env bash
# @test-type: unit — runs the script on fixture paths with no sudo; the real account is never touched
# @domain: builds
# @card: #5078
# #5078 AC2 — Jeff's one root step, platform/scripts/install-product-installer: it copies the
# landed installer into the account's bin/, and a second run is a no-op (idempotent).
# NEGATIVE PROOF: a product name with a path in it is refused, and a missing landed installer
# is refused, never a silent success.
set -uo pipefail
ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
S="$ROOT/platform/scripts/install-product-installer"
T="$(mktemp -d)"; trap 'rm -rf "$T"' EXIT
fail=0
check() { if [ "$2" = "$3" ]; then echo "ok   $1"; else echo "FAIL $1: got $2, want $3"; fail=1; fi; }
cp /usr/bin/true "$T/landed"; codesign -f -s - "$T/landed" 2>/dev/null
run() { PRODUCT_INSTALLER_SRC="$T/landed" PRODUCT_INSTALLER_DEST="$T/bin/product-installer" PRODUCT_INSTALLER_SUDO="" bash "$S" "$@" 2>&1; }
mkdir -p "$T/bin"
out=$(run wine-diary); check "the first run installs it" "$(echo "$out" | grep -c 'is now')" 1
check "  the installed copy is the landed one" "$(cmp -s "$T/landed" "$T/bin/product-installer" && echo same)" same
out=$(run wine-diary); check "a second run is a no-op" "$(echo "$out" | grep -c 'nothing to do')" 1
out=$(run ../etc); check "NEGATIVE PROOF: a path for a product is refused" "$(echo "$out" | grep -c 'not a product name')" 1
out=$(PRODUCT_INSTALLER_SRC="$T/none" PRODUCT_INSTALLER_DEST="$T/bin/x" PRODUCT_INSTALLER_SUDO="" bash "$S" wine-diary 2>&1; echo "rc=$?")
check "NEGATIVE PROOF: no landed installer is refused" "$(echo "$out" | grep -c 'no landed installer')/$(echo "$out" | tail -1)" "1/rc=1"
exit "$fail"
