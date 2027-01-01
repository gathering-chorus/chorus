#!/usr/bin/env bash
# rsync-backup.sh — nightly Library→Bedroom backup (#1761)
# Backs up irreplaceable data: session history, config, code, keys.
# Runs via LaunchAgent at 2am. Logs to ~/Library/Logs/Chorus/rsync-backup.log
set -euo pipefail

REMOTE="${BACKUP_REMOTE:-Jeffs-Mac-mini.local}"
DEST="${BACKUP_DEST:-/Users/jeffbridwell/Backups/library}"
RSYNC="${BACKUP_RSYNC:-rsync}"
SSH="${BACKUP_SSH:-ssh}"
LOG_TAG="rsync-backup"
CHORUS_ROOT="${CHORUS_ROOT:-/Users/jeffbridwell/CascadeProjects/chorus}"
CHORUS_LOG="${CHORUS_ROOT}/platform/scripts/chorus-log"

log() { echo "$(date '+%Y-%m-%d %H:%M:%S') [$LOG_TAG] $1"; }

# Verify Bedroom is reachable
if ! "$SSH" -o ConnectTimeout=10 "$REMOTE" "true" 2>/dev/null; then
  log "ERROR: Bedroom unreachable — backup skipped"
  "$CHORUS_LOG" ops.backup.failed silas reason="bedroom-unreachable" 2>/dev/null || true
  exit 1
fi

FAILED=0
SYNCED=0

backup() {
  local src="$1"
  local name="$2"
  if [ ! -e "$src" ]; then
    log "SKIP: $name ($src not found)"
    return
  fi
  log "START: $name ($src)"
  # #4043 — one retry: live dirs (.chorus especially) mutate under the copy and
  # rsync exits 1/23/24 on "unexpected end of file" / vanished files. A second
  # pass over the mostly-synced tree is fast and usually lands clean; a target
  # that fails TWICE is a real failure and still reports FAIL.
  local attempt rc=1
  for attempt in 1 2; do
    # #4630 — the live spine (5 GB, written every second) is not mirrored: a
    # copy of it never finished ("unexpected end of file", measured 10-19). Its
    # record is memory-backup.py's dated daily slices.
    # Capture rsync's own exit code. `rc=$?` read after an if with no
    # else is the if's status, always 0, so two failed copies logged
    # "RETRY (exit 0)" then "OK" every night from 10-13 while the spine copy
    # on Bedroom stayed frozen at 4.40 GB.
    rc=0
    local out
    # #4705 — --no-specials: werks hold live unix sockets (.chorus-demo/*/
    # chorus-hooks.sock); Bedroom cannot create them ("mkstempsock: Invalid
    # argument") and CascadeProjects failed exit 23 every night on them alone.
    # #4873 — this account cannot read other accounts' cargo build dirs
    # (target/chorus-<account>/, rebuildable) or the role-private outboxes
    # (.chorus/outbox/<role>/, 0700 by design); both failed exit 23 nightly.
    # Skipped, never loosened. Any other unreadable file still fails.
    # #5197 — chorus-werk/ holds the card werks, each with 50-200 GB of nested cargo caches
    # (target/<account>/gen-check*/build/...) the target/* excludes cannot reach; copying them
    # filled Bedroom's disk (1.21 TB, 12-31). Werks are ephemeral and live on GitHub branches.
    out=$(nice -n 10 "$RSYNC" -az --delete --no-specials --timeout=300 \
      --exclude='data/loki/' \
      --exclude='node_modules/' \
      --exclude='.git/objects/' \
      --exclude='chorus-werk/' \
      --exclude='target/release/' \
      --exclude='target/debug/' \
      --exclude='target/chorus-*/' \
      --exclude='target/*/release/' \
      --exclude='target/*/debug/' \
      --exclude='/.chorus/chorus.log' \
      --exclude='/.chorus/outbox/*/' \
      -e "ssh -o ConnectTimeout=10" "$src" "${REMOTE}:${DEST}/${name}/" 2>&1) || rc=$?
    [ -n "$out" ] && printf '%s\n' "$out"
    # #4705 — macOS openrsync exits 23, not 24, when a file vanishes between the
    # listing and the open ("open (2) … No such file or directory"); live session
    # files do that all day. 23 whose every error is that one counts as 24.
    # Any other error (permission, I/O) keeps 23 and reads FAIL.
    if [ "$rc" = 23 ]; then
      local errs
      errs=$(printf '%s\n' "$out" | grep -E '^rsync(\([0-9]+\))?: error:' || true)
      if [ -n "$errs" ] && ! printf '%s\n' "$errs" | grep -qvE ': open \(2\) in .*: No such file or directory$'; then
        out="$(printf '%s\n' "$errs" | sed 's/^/vanished: /')"
        rc=24
      fi
    fi
    # 24 = files vanished during the copy (live session and identity files
    # come and go); everything that still exists was copied
    [ "$rc" = 24 ] && break
    [ "$rc" = 0 ] && break
    [ "$attempt" = 1 ] && { log "RETRY: $name (rsync exit $rc — files changed under the copy?)"; sleep 15; }
  done
  if [ "$rc" = 24 ]; then
    # vanished live files (sessions, identity headers) are named, never a plain OK
    log "OK, $(printf '%s\n' "$out" | grep -c 'vanished') vanished: $name (rsync exit 24)"
    SYNCED=$((SYNCED + 1))
  elif [ "$rc" = 0 ]; then
    log "OK: $name"
    SYNCED=$((SYNCED + 1))
  else
    log "FAIL: $name (rsync exit $rc after 2 attempts)"
    FAILED=$((FAILED + 1))
  fi
}

log "=== Backup starting ==="

backup "$HOME/.claude"                          "dot-claude"
backup "$HOME/.chorus"                          "dot-chorus"
backup "$HOME/.ssh"                             "dot-ssh"
backup "$HOME/CascadeProjects"                  "CascadeProjects"
backup "$HOME/Library/LaunchAgents"             "LaunchAgents"

log "=== Backup complete: ${SYNCED} synced, ${FAILED} failed ==="

if [ "$FAILED" -gt 0 ]; then
  "$CHORUS_LOG" ops.backup.partial silas synced="$SYNCED" failed="$FAILED" 2>/dev/null || true
  exit 1
else
  "$CHORUS_LOG" ops.backup.completed silas synced="$SYNCED" 2>/dev/null || true
fi

# --- RESTORE PROCEDURE (#2043) ---
# To restore from Bedroom backup to Library:
#
# 1. ALWAYS dry-run first:
#    rsync -azn --stats -e ssh Jeffs-Mac-mini.local:/Users/jeffbridwell/Backups/library/<target>/ ~/<dest>/
#
# 2. Review dry-run output — check "Number of files transferred"
#
# 3. Remove -n flag to execute the actual restore
#
# 4. Restore order:
#    a. dot-ssh (28K, instant — need SSH keys for everything else)
#    b. LaunchAgents (268K, instant — service configs)
#    c. dot-chorus (1.6GB, ~2 min — Chorus runtime state)
#    d. dot-claude (3.2GB, ~4 min — Claude session state)
#    e. CascadeProjects (26GB, ~30 min — all code repos)
#
# Estimated total restore: ~35-45 minutes over WiFi
# Tested: 2026-04-14, dry-run 2s for dot-claude (3.2GB, 16K files)
