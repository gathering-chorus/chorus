#!/usr/bin/env bats
# @test-type: unit — hermetic: snapshot tests bring their own ps world; the live
# @domain: cards — the product domain this suite guards (#4334)
# test spawns and reaps only its own procs under $BATS_TEST_TMPDIR
# #3989 — cards-orphan-reaper: negative proof + selectivity.
#
# The #3734 contract: a reaper that gates box health must be SHOWN catching
# the violation it exists to catch (a real orphaned cards-CLI proc), and
# SHOWN sparing everything it must not touch. Hermetic (#3528): snapshot
# tests bring their own ps world via --ps-file; the live test creates its
# own orphan under $BATS_TEST_TMPDIR.

REAPER="$BATS_TEST_DIRNAME/../scripts/cards-orphan-reaper.sh"

setup() {
  SNAP="$BATS_TEST_TMPDIR/ps.snap"
}

# --- negative proof (snapshot): a matching orphan MUST be flagged ---

@test "flags an orphaned src/cli.ts proc past min-age (violation caught)" {
  cat > "$SNAP" <<'EOF'
99901     1 05:33 node /Users/x/CascadeProjects/chorus/directing/products/cards/src/cli.ts add foo
EOF
  run "$REAPER" --dry-run --ps-file "$SNAP"
  [ "$status" -eq 0 ]
  [[ "$output" == *"would reap pid=99901"* ]] || return 1
  [[ "$output" == *"REAPED=1"* ]] || return 1
}

@test "flags an orphaned dist/cli.js proc and an npx ts-node proc" {
  cat > "$SNAP" <<'EOF'
99902     1 1-02:00:00 node /Users/x/CascadeProjects/chorus/directing/products/cards/dist/cli.js list
99903     1 45:10 node /Users/x/.npm/_npx/ts-node /Users/x/CascadeProjects/chorus/directing/products/cards/src/cli.ts view 1
EOF
  run "$REAPER" --dry-run --ps-file "$SNAP"
  [[ "$output" == *"would reap pid=99902"* ]] || return 1
  [[ "$output" == *"would reap pid=99903"* ]] || return 1
  [[ "$output" == *"REAPED=2"* ]] || return 1
}

# --- selectivity: everything else MUST be spared ---

@test "spares non-cards orphans, parented cards procs, and young orphans" {
  cat > "$SNAP" <<'EOF'
99904     1 10:00:00 node /Users/x/CascadeProjects/chorus/platform/api/dist/server.js
99905   501 05:33 node /Users/x/CascadeProjects/chorus/directing/products/cards/src/cli.ts add foo
99906     1 00:45 node /Users/x/CascadeProjects/chorus/directing/products/cards/src/cli.ts list
EOF
  run "$REAPER" --dry-run --ps-file "$SNAP"
  [ "$status" -eq 0 ]
  [[ "$output" != *"would reap"* ]] || return 1
  [[ "$output" == *"REAPED=0"* ]] || return 1
  # the young orphan is skipped as young, not silently invisible
  [[ "$output" == *"skip pid=99906"* ]] || return 1
}

# --- the RED-side proof of the proof: a snapshot with no match reaps zero ---

@test "empty snapshot reaps nothing (check can distinguish its two states)" {
  : > "$SNAP"
  run "$REAPER" --dry-run --ps-file "$SNAP"
  [ "$status" -eq 0 ]
  [[ "$output" == *"REAPED=0"* ]] || return 1
}

# --- live: the reaper REALLY reaps a real ppid=1 orphan — but from a BOUNDED
# snapshot it is handed (--ps-file), so it never runs a machine-wide
# `ps ...command=`. #5175 AC16: that machine-wide ps blocks for minutes when any
# process is wedged in uninterruptible I/O on a stale NFS mount (the 2026-12-28
# nightly hang — an rsync stuck 1d11h on Bedroom NFS made `ps ...command=` block,
# and 3989 ran ~1200s until werk-test's unit cap). A snapshot the test hands in
# cannot hang; the reap is still real (real pids, real SIGTERM).

# a `ps` shim that records whether it was called — the machine-wide snapshot path
# IS `ps`, so a marker means that (hang-prone) path was taken. Scoped to the
# reaper via PATH, so the test's own `ps` calls are untouched.
_ps_shim_dir() {
  local d="$BATS_TEST_TMPDIR/psshim"
  mkdir -p "$d"
  cat > "$d/ps" <<EOF
#!/bin/bash
echo called >> "$BATS_TEST_TMPDIR/ps-was-called"
exit 1
EOF
  chmod +x "$d/ps"
  printf '%s' "$d"
}

@test "the live reaper reaps a real orphan from a bounded snapshot, never scanning the machine ps (no hang)" {
  mkdir -p "$BATS_TEST_TMPDIR/directing/products/cards/src"
  cat > "$BATS_TEST_TMPDIR/directing/products/cards/src/cli.ts" <<'EOF'
setInterval(function () {}, 1000);
EOF
  # real orphans: a subshell backgrounds node then exits, so node reparents to pid 1.
  # 3>&- closes FD 3 so a background child cannot hold bats' FD 3 open.
  ( node "$BATS_TEST_TMPDIR/directing/products/cards/src/cli.ts" >/dev/null 2>&1 3>&- & echo $! > "$BATS_TEST_TMPDIR/orphan.pid" )
  ( node -e 'setInterval(function(){},1000)' >/dev/null 2>&1 3>&- & echo $! > "$BATS_TEST_TMPDIR/control.pid" )
  orphan=$(cat "$BATS_TEST_TMPDIR/orphan.pid"); control=$(cat "$BATS_TEST_TMPDIR/control.pid")
  for _ in 1 2 3 4 5 6 7 8 9 10; do
    o=$(ps -o ppid= -p "$orphan" 2>/dev/null | tr -d ' ')
    [ "$o" = "1" ] && break
    sleep 0.3
  done
  # hand the reaper a snapshot naming ONLY our two real pids. etime 00:05 > 0 so
  # with --min-age-secs 0 the orphan is reaped; the control carries no cards-CLI
  # marker, so it is spared. The reaper reads this file, never the machine's ps.
  printf '%s     1 00:05 node %s/directing/products/cards/src/cli.ts\n' "$orphan" "$BATS_TEST_TMPDIR" > "$SNAP"
  printf '%s     1 00:05 node -e setInterval(function(){},1000)\n' "$control" >> "$SNAP"
  shim="$(_ps_shim_dir)"
  local saved="$PATH"; export PATH="$shim:$PATH"
  run "$REAPER" --min-age-secs 0 --ps-file "$SNAP"
  export PATH="$saved"
  [ "$status" -eq 0 ] || { echo "$output"; return 1; }
  [[ "$output" == *"reaped pid=$orphan"* ]] || { echo "$output"; return 1; }
  # it reaped the REAL orphan and spared the control
  sleep 0.3
  ! ps -p "$orphan" > /dev/null || return 1
  ps -p "$control" > /dev/null
  # the no-hang guarantee: it never shelled out to the machine-wide `ps`
  [ ! -f "$BATS_TEST_TMPDIR/ps-was-called" ] || { echo "reaper ran a machine-wide ps despite --ps-file"; return 1; }
  kill "$control" 2>/dev/null || true
}

# NEGATIVE PROOF: the guard above can go RED. Without --ps-file the reaper runs
# the machine-wide `ps ...command=` — the path that hung the 2026-12-28 nightly.
# The ps-shim marker proves that path was taken, so "never scanning the machine"
# fails. No blocking, no timeout: the shim records and exits at once.
@test "NEGATIVE PROOF: without a bounded snapshot the reaper scans the machine ps (the hang-prone path)" {
  shim="$(_ps_shim_dir)"
  local saved="$PATH"; export PATH="$shim:$PATH"
  run "$REAPER" --dry-run
  export PATH="$saved"
  [ -f "$BATS_TEST_TMPDIR/ps-was-called" ] || { echo "expected a machine-wide ps call; the hermetic guard would be vacuous"; return 1; }
}

teardown() {
  # belt-and-suspenders: never leave our own orphans behind on a red run
  [ -f "$BATS_TEST_TMPDIR/orphan.pid" ] && kill "$(cat "$BATS_TEST_TMPDIR/orphan.pid")" 2>/dev/null
  [ -f "$BATS_TEST_TMPDIR/control.pid" ] && kill "$(cat "$BATS_TEST_TMPDIR/control.pid")" 2>/dev/null
  return 0
}
