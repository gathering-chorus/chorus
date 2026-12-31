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
#
# #5193 run 4 — launchctl is now a test SEAM (PRODUCT_LAUNCHCTL), so the installer reload+verify
# block runs under test instead of being skipped by testmode. NEGATIVE PROOFS: a stub whose
# bootstrap fails drives boot_ok=0 and the script restores PRODUCT_RESTART and refuses (exit 1);
# and a failed RERUN never deletes a reload sudoers rule that was already live (code :98 red).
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

# launchctl stubs (the #5193-run4 seam): record calls, succeed by default; a failing-bootstrap variant
cat > "$T/lc" <<'LC'
#!/bin/sh
echo "$@" >> "$LC_LOG"
exit 0
LC
cat > "$T/lc-failboot" <<'LC'
#!/bin/sh
echo "$@" >> "$LC_LOG"
[ "$1" = bootstrap ] && exit 1
exit 0
LC
# :89 — bootstrap SUCCEEDS but the service never starts: print fails. Drives the `! launchctl print` branch alone.
cat > "$T/lc-failprint" <<'LC'
#!/bin/sh
echo "$@" >> "$LC_LOG"
[ "$1" = print ] && exit 1
exit 0
LC
chmod 755 "$T/lc" "$T/lc-failboot" "$T/lc-failprint"

# a fixture installer plist whose PRODUCT_RESTART is the OLD kickstart — the reload must replace it
inst_plist="$T/inst.plist"
mk_plist() {  # $1 = path — fresh plist with the kickstart restart, used so each neg-proof starts clean
  cat > "$1" <<'P'
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict><key>EnvironmentVariables</key><dict>
<key>PRODUCT_RESTART</key><string>/usr/bin/sudo -n /bin/launchctl kickstart -k system/com.wine-diary.api</string>
</dict></dict></plist>
P
}
mk_plist "$inst_plist"
# every run is fully seamed: no sudo, fixture paths, launchctl + visudo stubbed (they need root otherwise)
run() {
  PRODUCT_INSTALLER_SRC="$T/landed" PRODUCT_INSTALLER_DEST="$T/bin/product-installer" PRODUCT_INSTALLER_SUDO="" \
  PRODUCT_RELOAD_DEST="$T/reload" PRODUCT_API_PLIST="$T/api.plist" PRODUCT_INSTALLER_PLIST="${PLIST_OVERRIDE:-$inst_plist}" \
  PRODUCT_SUDOERS_DIR="$T/sudoers" PRODUCT_VISUDO="/usr/bin/true" PRODUCT_PLISTBUDDY="/usr/libexec/PlistBuddy" \
  PRODUCT_LAUNCHCTL="${LC_OVERRIDE:-$T/lc}" LC_LOG="${LC_LOG:-$T/lc.log}" \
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
# #5193 run 7 — the reload runs as root via passwordless sudo, so it must not let the product account hijack PATH
check "  the reload script pins PATH (no root PATH hijack)" "$(grep -c '^PATH=/usr/bin:/bin:/usr/sbin:/sbin' "$T/reload")" 1
check "  the reload script calls sleep by absolute path" "$(grep -c '/bin/sleep ' "$T/reload")" 1

# #5193 run 4 — the reload+verify block runs under test now (seam-driven), no longer testmode-skipped
LC_LOG="$T/lcrun.log"; : > "$LC_LOG"; PLIST_OVERRIDE="$T/run.plist"; mk_plist "$T/run.plist"
LC_LOG="$T/lcrun.log" run wine-diary >/dev/null 2>&1
check "AC (run4 arch/quality): the installer reload+verify runs under test via the launchctl seam" \
  "$(grep -c "bootstrap system $T/run.plist" "$T/lcrun.log")" 1
unset PLIST_OVERRIDE

# NEGATIVE PROOF: the old kickstart restart FAILS the reload check (it is exactly what #5068/#5190 hit)
echo '/usr/bin/sudo -n /bin/launchctl kickstart -k system/com.wine-diary.api' > "$T/kick"
check "NEGATIVE PROOF: a kickstart-only restart fails the reload check" \
  "$(reloads "$T/kick" com.wine-diary.api && echo reloads || echo refused)" refused
# NEGATIVE PROOF: a missing installer plist is refused, never stubbed into existence
out=$(PLIST_OVERRIDE="$T/no-such.plist" run wine-diary 2>&1; echo "rc=$?")
check "NEGATIVE PROOF: a missing installer plist is refused (no stub)" \
  "$(echo "$out" | grep -c 'no installer plist')/$( [ -f "$T/no-such.plist" ] && echo stubbed || echo absent )" "1/absent"

# #5193 run 4 NEGATIVE PROOF (arch/quality): a failed installer reload restores PRODUCT_RESTART and refuses
mk_plist "$T/np.plist"; rm -f "$T/sudoers/wine-diary-reload"
out=$(LC_OVERRIDE="$T/lc-failboot" PLIST_OVERRIDE="$T/np.plist" LC_LOG="$T/np.log" run wine-diary 2>&1; echo "rc=$?")
check "NEGATIVE PROOF (run4): a failed installer reload is caught and refuses" \
  "$(echo "$out" | grep -c 'did not load after the PRODUCT_RESTART edit')/$(echo "$out" | tail -1)" "1/rc=1"
check "  PRODUCT_RESTART is restored to the original on failure" \
  "$(/usr/libexec/PlistBuddy -c 'Print :EnvironmentVariables:PRODUCT_RESTART' "$T/np.plist" 2>/dev/null | grep -c kickstart)" 1
check "  a failed FIRST run (rule did not pre-exist) removes the rule it created" \
  "$( [ -f "$T/sudoers/wine-diary-reload" ] && echo present || echo absent )" absent

# #5193 run 4 NEGATIVE PROOF (code :98): a failed RERUN keeps a reload rule that was ALREADY live
mk_plist "$T/np2.plist"
printf 'wine-diary ALL=(root) NOPASSWD: %s\n' "$T/reload" > "$T/sudoers/wine-diary-reload"  # a live grant from a prior success
out=$(LC_OVERRIDE="$T/lc-failboot" PLIST_OVERRIDE="$T/np2.plist" LC_LOG="$T/np2.log" run wine-diary 2>&1; echo "rc=$?")
check "NEGATIVE PROOF (code :98): a failed RERUN does not delete the pre-existing live reload rule" \
  "$( [ -f "$T/sudoers/wine-diary-reload" ] && echo present || echo absent )" present

# #5193 run 5 NEGATIVE PROOF (:89): bootstrap OK but print fails still refuses — proves the print branch on its own
mk_plist "$T/np3.plist"; rm -f "$T/sudoers/wine-diary-reload"
out=$(LC_OVERRIDE="$T/lc-failprint" PLIST_OVERRIDE="$T/np3.plist" LC_LOG="$T/np3.log" run wine-diary 2>&1; echo "rc=$?")
check "NEGATIVE PROOF (:89): bootstrap OK but print-fails still refuses (print branch alone)" \
  "$(echo "$out" | grep -c 'did not load after the PRODUCT_RESTART edit')/$(echo "$out" | tail -1)" "1/rc=1"

# #5193 run 5 NEGATIVE PROOF (:98): a failed run that ADDED PRODUCT_RESTART (none before) removes it on rollback
cat > "$T/np4.plist" <<'P'
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict><key>EnvironmentVariables</key><dict></dict></dict></plist>
P
rm -f "$T/sudoers/wine-diary-reload"
LC_OVERRIDE="$T/lc-failboot" PLIST_OVERRIDE="$T/np4.plist" LC_LOG="$T/np4.log" run wine-diary >/dev/null 2>&1
check "NEGATIVE PROOF (:98): a failed run that ADDED PRODUCT_RESTART removes it on rollback" \
  "$(/usr/libexec/PlistBuddy -c 'Print :EnvironmentVariables:PRODUCT_RESTART' "$T/np4.plist" 2>&1 | grep -c 'Does Not Exist')" 1

# #5193 run 5 NEGATIVE PROOF (:93): testmode with NO launchctl seam must use a noop, never real /bin/launchctl
mk_plist "$T/np5.plist"
out=$(PRODUCT_INSTALLER_SRC="$T/landed" PRODUCT_INSTALLER_DEST="$T/bin/product-installer" PRODUCT_INSTALLER_SUDO="" \
  PRODUCT_RELOAD_DEST="$T/reload" PRODUCT_API_PLIST="$T/api.plist" PRODUCT_INSTALLER_PLIST="$T/np5.plist" \
  PRODUCT_SUDOERS_DIR="$T/sudoers" PRODUCT_VISUDO="/usr/bin/true" PRODUCT_PLISTBUDDY="/usr/libexec/PlistBuddy" \
  bash "$S" wine-diary 2>&1; echo "rc=$?")
check "NEGATIVE PROOF (:93): testmode without a launchctl seam uses a noop (completes clean), not real launchctl" \
  "$(echo "$out" | grep -c 'reload wired')/$(echo "$out" | tail -1)" "1/rc=0"

exit "$fail"
