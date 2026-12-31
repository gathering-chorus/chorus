#!/usr/bin/env bash
# @test-type: unit — runs the script on fixture paths with no sudo; the real account is never touched
# @domain: builds
# @card: #5078
# #5078 AC2 — Jeff's one root step, platform/scripts/install-product-installer: it copies the
# landed installer into the account's bin/, and a second run is a no-op (idempotent).
# NEGATIVE PROOF: a product name with a path in it is refused, and a missing landed installer
# is refused, never a silent success.
#
# #5193 — it also wires the daemon RELOAD: the installer's restart must bootout+bootstrap the
# daemon (so macOS re-records the launch constraint for a new release), not kickstart (which
# reuses the old constraint and refuses the new binary — #5068, #5190). NEGATIVE PROOF: a
# kickstart-only restart fails the reload check, and a missing installer plist is refused (no stub).
set -uo pipefail
ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
S="$ROOT/platform/scripts/install-product-installer"
SUITE="platform/tests/test-install-product-installer.sh"
T="$(mktemp -d)"; trap 'rm -rf "$T"' EXIT
fail=0
# records each case for werk-test (nightly-case|<file>|<name>|<verdict>) AND prints it for humans
check() {
  if [ "$2" = "$3" ]; then echo "ok   $1"; echo "nightly-case|$SUITE|$1|pass"
  else echo "FAIL $1: got $2, want $3"; echo "nightly-case|$SUITE|$1|fail"; fail=1; fi
}
cp /usr/bin/true "$T/landed"; codesign -f -s - "$T/landed" 2>/dev/null
mkdir -p "$T/bin" "$T/sudoers"
# a fixture installer plist whose PRODUCT_RESTART is the OLD kickstart — the reload must replace it
inst_plist="$T/inst.plist"
cat > "$inst_plist" <<'P'
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict><key>EnvironmentVariables</key><dict>
<key>PRODUCT_RESTART</key><string>/usr/bin/sudo -n /bin/launchctl kickstart -k system/com.wine-diary.api</string>
</dict></dict></plist>
P
# every run is fully seamed: no sudo, fixture paths, visudo stubbed (it needs root otherwise)
run() {
  PRODUCT_INSTALLER_SRC="$T/landed" PRODUCT_INSTALLER_DEST="$T/bin/product-installer" PRODUCT_INSTALLER_SUDO="" \
  PRODUCT_RELOAD_DEST="$T/reload" PRODUCT_API_PLIST="$T/api.plist" PRODUCT_INSTALLER_PLIST="${PLIST_OVERRIDE:-$inst_plist}" \
  PRODUCT_SUDOERS_DIR="$T/sudoers" PRODUCT_VISUDO="/usr/bin/true" PRODUCT_PLISTBUDDY="/usr/libexec/PlistBuddy" \
  bash "$S" "$@" 2>&1
}

# #5078 — the binary copy and its idempotence (unchanged behaviour)
out=$(run wine-diary); check "the first run installs the binary" "$(echo "$out" | grep -c 'is now')" 1
check "  the installed copy is the landed one" "$(cmp -s "$T/landed" "$T/bin/product-installer" && echo same)" same
out=$(run wine-diary); check "a second run is a no-op on the binary" "$(echo "$out" | grep -c 'nothing to do on the binary')" 1

# #5078 NEGATIVE PROOFS (these refuse before any reload wiring)
out=$(run ../etc); check "NEGATIVE PROOF: a path for a product is refused" "$(echo "$out" | grep -c 'not a product name')" 1
out=$(PRODUCT_INSTALLER_SRC="$T/none" PRODUCT_INSTALLER_DEST="$T/bin/x" PRODUCT_INSTALLER_SUDO="" bash "$S" wine-diary 2>&1; echo "rc=$?")
check "NEGATIVE PROOF: no landed installer is refused" "$(echo "$out" | grep -c 'no landed installer')/$(echo "$out" | tail -1)" "1/rc=1"

# #5193 — the reload is wired: the installed restart script reloads the daemon, not kickstarts it
reloads() { grep -q "bootout system/$2" "$1" && grep -q "bootstrap system " "$1" && ! grep -q kickstart "$1"; }
check "the reload script is installed" "$( [ -f "$T/reload" ] && echo yes )" yes
check "AC: the installed restart RELOADS com.wine-diary.api (bootout+bootstrap, not kickstart)" \
  "$(reloads "$T/reload" com.wine-diary.api && echo reloads)" reloads
check "  PRODUCT_RESTART now points at the reload, not the kickstart" \
  "$(/usr/libexec/PlistBuddy -c 'Print :EnvironmentVariables:PRODUCT_RESTART' "$inst_plist" 2>/dev/null | grep -c "$T/reload")" 1
check "  the kickstart is gone from PRODUCT_RESTART" \
  "$(/usr/libexec/PlistBuddy -c 'Print :EnvironmentVariables:PRODUCT_RESTART' "$inst_plist" 2>/dev/null | grep -c kickstart)" 0
check "  a sudoers rule scoped to the reload is written" "$(grep -c "NOPASSWD: $T/reload" "$T/sudoers/wine-diary-reload")" 1
check "  no unvalidated temp sudoers rule is left behind" "$( ls "$T/sudoers"/.*.tmp 2>/dev/null | wc -l | tr -d ' ' )" 0
# NEGATIVE PROOF: the old kickstart restart FAILS the reload check (it is exactly what #5068/#5190 hit)
echo '/usr/bin/sudo -n /bin/launchctl kickstart -k system/com.wine-diary.api' > "$T/kick"
check "NEGATIVE PROOF: a kickstart-only restart fails the reload check" \
  "$(reloads "$T/kick" com.wine-diary.api && echo reloads || echo refused)" refused
# NEGATIVE PROOF: a missing installer plist is refused, never stubbed into existence
out=$(PLIST_OVERRIDE="$T/no-such.plist" run wine-diary 2>&1; echo "rc=$?")
check "NEGATIVE PROOF: a missing installer plist is refused (no stub)" \
  "$(echo "$out" | grep -c 'no installer plist')/$( [ -f "$T/no-such.plist" ] && echo stubbed || echo absent )" "1/absent"

exit "$fail"
