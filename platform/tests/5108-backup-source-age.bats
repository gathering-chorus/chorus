#!/usr/bin/env bats
# @test-type: unit
# @domain: security — the systems of record the nightly backs up
# #5108 AC2 — a folder another process fills (the Wine Diary api's nightly dumps) is shipped
# only while its newest file is younger than the store map's backupMaxAgeHours; older, the
# night fails by name (stale-source). Drives the REAL files-backup.sh; stub ssh/scp, as
# files-backup.bats does.

SCRIPT="${BATS_TEST_DIRNAME}/../scripts/files-backup.sh"

setup() {
  TMP="$BATS_TEST_TMPDIR"; REMOTE="$TMP/remote"; mkdir -p "$REMOTE" "$TMP/bin" "$TMP/scripts" "$TMP/local" "$TMP/backups"
  head -c 4000 /dev/urandom > "$TMP/backups/wine-diary_2026-12-09_04-00-00.trig"
  cp "$SCRIPT" "$TMP/scripts/files-backup.sh"; : > "$TMP/scripts/chorus-env-setup.sh"
  printf '%s\n' '#!/bin/bash' 'while [ $# -gt 0 ]; do case "$1" in -o) shift 2 ;; -*) shift ;; *) break ;; esac; done' \
    'shift' 'bash -c "$*" < /dev/null' > "$TMP/bin/ssh"
  printf '%s\n' '#!/bin/bash' 'args=(); while [ $# -gt 0 ]; do case "$1" in -o) shift 2 ;; -*) shift ;; *) args+=("$1"); shift ;; esac; done' \
    'cp "${args[0]}" "${args[1]#*:}"' > "$TMP/bin/scp"
  printf '#!/bin/bash\necho "$@" >> "%s/spine"\n' "$TMP" > "$TMP/bin/chorus-log"
  chmod +x "$TMP/bin/"*
  printf '{"stores":[{"name":"wine-diary-backups","storeType":"files","role":"systemOfRecord","backup":"tar","backupMinBytes":100,"backupMaxAgeHours":36,"match":{"kind":"path","value":"%s"}}]}' \
    "$TMP/backups" > "$TMP/map.json"
}

run_backup() {
  run env -i PATH="$TMP/bin:/usr/bin:/bin" HOME="$TMP" FILES_BACKUP_REMOTE=stub FILES_BACKUP_DEST="$REMOTE" \
    FILES_BACKUP_LOCAL="$TMP/local" CHORUS_LOG="$TMP/bin/chorus-log" STORE_MAP="$TMP/map.json" bash "$TMP/scripts/files-backup.sh"
}

@test "a folder written last night is shipped" {
  run_backup
  [ "$status" -eq 0 ]
  [ "$(ls "$REMOTE/wine-diary-backups" | wc -l | tr -d ' ')" = 1 ]
}

@test "NEGATIVE PROOF — a folder whose newest file is two nights old fails the night by name" {
  touch -t "$(date -v-50H +%Y%m%d%H%M)" "$TMP/backups/"*
  run_backup
  [ "$status" -ne 0 ]
  echo "$output" | grep -q "older than 36h"
  grep -q "ops.backup.files.failed.*reason=stale-source" "$TMP/spine"
  [ ! -d "$REMOTE/wine-diary-backups" ]
}
