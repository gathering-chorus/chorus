#!/usr/bin/env bats
# @test-type: unit
# @domain: tests
# Covers: platform/scripts/aws-wine-diary-backup.sh
# #5115 AC3 — a nightly backup lands in S3 and one restore is shown working. These exercise the
# script's real decisions with aws + the api binary STUBBED (hermetic): backup picks the newest
# nightly pair and uploads it under a dated key; restore-check loads the latest dump and counts
# Bottle-typed subjects. NEGATIVE PROOFS: an empty backup dir makes `backup` RED, a dump with no
# bottles makes `restore-check` RED, and a missing night makes `restore-check` RED. The live
# backup+restore against real S3 runs in the pipeline (as the diary-store account).

setup(){
  ROOT="${BATS_TEST_DIRNAME}/../.."; BK="$ROOT/platform/scripts/aws-wine-diary-backup.sh"
  BIN_T="$BATS_TEST_TMPDIR/bin"; mkdir -p "$BIN_T"
  # fake wine-diary-api: `load <file>` just succeeds (the real load is proven in the live box path)
  cat > "$BIN_T/wine-diary-api" <<'STUB'
#!/usr/bin/env bash
[ "$1" = "load" ] && [ -f "$2" ] && exit 0
echo "stub: unexpected args: $*" >&2; exit 2
STUB
  chmod +x "$BIN_T/wine-diary-api"
  export WINE_DIARY_API_BIN="$BIN_T/wine-diary-api"
}

# an aws stub: s3api list -> $WD_STUB_KEY (or None); s3 cp -> copy $WD_STUB_SRC onto the local dst
# (the last non-flag arg) and append that dst to $WD_STUB_LOG so a test can assert what was uploaded.
mk_aws(){
  cat > "$BIN_T/aws" <<'STUB'
#!/usr/bin/env bash
args=("$@")
case "$*" in
  *list-objects-v2*)
    [ -n "${WD_STUB_KEY:-}" ] && echo "$WD_STUB_KEY" || echo "None"; exit 0 ;;
  *"s3 cp"*)
    dst=""
    for ((i=${#args[@]}-1;i>=0;i--)); do case "${args[i]}" in --*) ;; us-east-1) ;; *) dst="${args[i]}"; break;; esac; done
    echo "$dst" >> "${WD_STUB_LOG:-/dev/null}"
    case "$dst" in /*) [ -n "${WD_STUB_SRC:-}" ] && cp "$WD_STUB_SRC" "$dst" ;; esac
    exit 0 ;;
  *) exit 0 ;;
esac
STUB
  chmod +x "$BIN_T/aws"
}

bottles_trig(){ # $1 = n bottles -> a trig file path (echoed)
  local f="$BATS_TEST_TMPDIR/dump-$1.trig"; : > "$f"
  echo '<urn:wine-diary:domains:bottles> {' >> "$f"
  for ((i=0;i<$1;i++)); do echo "  <https://jeffbridwell.com/wine-diary#bottle-$i> a <https://jeffbridwell.com/wine-diary#Bottle> ." >> "$f"; done
  echo '}' >> "$f"; echo "$f"
}

@test "backup script exists and is executable" { [ -x "$BK" ]; }

@test "backup uploads the NEWEST nightly dump under a dated S3 key" {
  mk_aws
  nd="$BATS_TEST_TMPDIR/nightly"; mkdir -p "$nd"
  : > "$nd/wine-diary_2026-12-12_04-00-00.trig"; sleep 1
  : > "$nd/wine-diary_2026-12-14_04-00-00.trig"   # newest
  : > "$nd/wine-diary-bytes_2026-12-14_04-00-00.tar.gz"
  log="$BATS_TEST_TMPDIR/uploads.log"
  PATH="$BIN_T:$PATH" WINE_DIARY_BACKUP_DIR="$nd" WD_STUB_LOG="$log" run bash "$BK" backup
  [ "$status" -eq 0 ] || return 1
  [[ "$output" == *"BACKUP OK"* ]] || return 1
  [[ "$output" == *"wine-diary_2026-12-14_04-00-00.trig"* ]] || return 1   # chose the newest
  grep -q 'dump.trig' "$log" || return 1
  grep -q 'photos.tgz' "$log" || return 1
}

@test "NEGATIVE PROOF: an empty backup dir makes backup RED" {
  mk_aws
  nd="$BATS_TEST_TMPDIR/empty"; mkdir -p "$nd"
  PATH="$BIN_T:$PATH" WINE_DIARY_BACKUP_DIR="$nd" run bash "$BK" backup
  [ "$status" -eq 1 ] || return 1
  [[ "$output" == *"no nightly dump"* ]] || return 1
}

@test "restore-check loads the latest dump and counts its bottles" {
  mk_aws
  fix="$(bottles_trig 3)"
  today="$(date -u +%Y-%m-%d)"
  PATH="$BIN_T:$PATH" WD_STUB_KEY="backups/$today/dump.trig" WD_STUB_SRC="$fix" run bash "$BK" restore-check
  [ "$status" -eq 0 ] || { echo "$output"; return 1; }
  [[ "$output" == *"RESTORE OK (3 bottles)"* ]] || return 1
}

@test "NEGATIVE PROOF: a restored dump with no bottles makes restore-check RED" {
  mk_aws
  fix="$(bottles_trig 0)"
  today="$(date -u +%Y-%m-%d)"
  PATH="$BIN_T:$PATH" WD_STUB_KEY="backups/$today/dump.trig" WD_STUB_SRC="$fix" run bash "$BK" restore-check
  [ "$status" -eq 1 ] || return 1
  [[ "$output" == *"no bottles"* ]] || return 1
}

@test "NEGATIVE PROOF: a stale latest backup (2 days old) makes restore-check RED" {
  # Wren #5115: the latest object HAS bottles (3) — the only reason for RED is its staleness, so this
  # distinguishes "backup present and fresh" from "backup present but a night was missed". Without the
  # freshness check this passed GREEN (the hole Wren caught); with it, a stale latest is red.
  mk_aws
  fix="$(bottles_trig 3)"
  stale="$(date -u -v-2d +%Y-%m-%d 2>/dev/null || date -u -d '2 days ago' +%Y-%m-%d)"
  PATH="$BIN_T:$PATH" WD_STUB_KEY="backups/$stale/dump.trig" WD_STUB_SRC="$fix" run bash "$BK" restore-check
  [ "$status" -eq 1 ] || { echo "$output"; return 1; }
  [[ "$output" == *"stale"* ]] || { echo "$output"; return 1; }
}

@test "NEGATIVE PROOF: a missing night's backup makes restore-check RED" {
  mk_aws   # WD_STUB_KEY unset -> list returns None
  PATH="$BIN_T:$PATH" run bash "$BK" restore-check
  [ "$status" -eq 1 ] || return 1
  [[ "$output" == *"no backup"* ]] || return 1
}
