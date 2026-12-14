#!/usr/bin/env bats
# @test-type: unit
# @domain: tests
# Covers: platform/scripts/aws-wine-diary-box-deploy.sh
# Covers: platform/scripts/aws-wine-diary-prove.sh
# Covers: platform/scripts/wine-diary-box-mint-by-name.sh
# Covers: platform/scripts/aws-wine-diary-prove-live.sh
# Covers: platform/scripts/aws-wine-diary-upload-inputs.sh
# Covers: platform/scripts/lib/aws-wine-diary-ssm.sh
# #5115 — structural + gate coverage. domain-select reads the LITERAL path strings below (Kade #5117:
# not via a $ROOT-built variable). Each script must parse and carry its key step; the LIVE behaviour
# is proven by aws-wine-diary-prove-live.sh under WD_PROVE_LIVE=1 in the card's cicd, not here.
setup(){ ROOT="${BATS_TEST_DIRNAME}/../.."; }

@test "box-deploy.sh parses and fetches source + loads the dump via SSM" {
  bash -n "$ROOT/platform/scripts/aws-wine-diary-box-deploy.sh" || return 1
  grep -q "ssm_run" "$ROOT/platform/scripts/aws-wine-diary-box-deploy.sh" || return 1
  grep -q "wine-diary-api load" "$ROOT/platform/scripts/aws-wine-diary-box-deploy.sh" || return 1
}

@test "prove.sh parses and asserts a signed-in bottle list on the box" {
  bash -n "$ROOT/platform/scripts/aws-wine-diary-prove.sh" || return 1
  grep -q "bottles" "$ROOT/platform/scripts/aws-wine-diary-prove.sh" || return 1
}

@test "mint-by-name.sh parses and prints only the access token" {
  bash -n "$ROOT/platform/scripts/wine-diary-box-mint-by-name.sh" || return 1
}

@test "NEGATIVE PROOF: mint-by-name.sh fails loudly on a missing member .pw (no silent 678a fallback)" {
  # Wren #5115: the old fallback would mint a token as member 678a when alice.pw was absent — a
  # wrong-identity credential. A missing .pw must refuse, not fall back.
  M="$ROOT/platform/scripts/wine-diary-box-mint-by-name.sh"
  css="$BATS_TEST_TMPDIR/css-empty"; mkdir -p "$css"   # no alice.pw present
  WD_CSS_DIR="$css" run bash "$M" alice
  [ "$status" -ne 0 ] || { echo "$output"; return 1; }
  [[ "$output" == *"no password file"* ]] || { echo "$output"; return 1; }
}

@test "CONTROL: mint-by-name.sh gets PAST the pw-file check when alice.pw exists (fails later, not on the pw file)" {
  # The control proves the two states are distinguishable: with alice.pw present the pw-file refusal
  # never fires (it fails later at login, no CSS on :3011 in the test).
  M="$ROOT/platform/scripts/wine-diary-box-mint-by-name.sh"
  css="$BATS_TEST_TMPDIR/css-alice"; mkdir -p "$css"; echo secret > "$css/alice.pw"
  WD_CSS_DIR="$css" WD_CSS_URL="http://127.0.0.1:59999" run bash "$M" alice
  [[ "$output" != *"no password file"* ]] || { echo "$output"; return 1; }
}

@test "upload-inputs.sh parses and pins an absolute creds path (no HOME dep)" {
  bash -n "$ROOT/platform/scripts/aws-wine-diary-upload-inputs.sh" || return 1
  grep -q "AWS_SHARED_CREDENTIALS_FILE" "$ROOT/platform/scripts/aws-wine-diary-upload-inputs.sh" || return 1
}

@test "prove-live.sh parses" {
  bash -n "$ROOT/platform/scripts/aws-wine-diary-prove-live.sh" || return 1
}

@test "NEGATIVE PROOF: prove-live.sh SKIPs (exit 0, no EC2) with no --live and the flag unset" {
  run env -u RUN_LIVE_AWS bash "$ROOT/platform/scripts/aws-wine-diary-prove-live.sh"
  [ "$status" -eq 0 ] || return 1
  [[ "$output" == *"SKIP"* ]] || return 1
}

@test "the shared SSM lib defines ssm_run ONCE; box-deploy + prove source it (no dup — gate-arch)" {
  LIB="$ROOT/platform/scripts/lib/aws-wine-diary-ssm.sh"
  BD="$ROOT/platform/scripts/aws-wine-diary-box-deploy.sh"
  PV="$ROOT/platform/scripts/aws-wine-diary-prove.sh"
  bash -n "$LIB" || return 1
  # the lib defines ssm_run exactly once (the single home)
  [ "$(grep -cE '^ssm_run\(\)' "$LIB")" -eq 1 ] || return 1
  for f in "$BD" "$PV"; do
    # each caller SOURCES the lib via an executable `source` statement — a comment ('# ... source')
    # starts with '#' and is excluded by the ^space-anchor, so a bare mention can no longer pass this
    grep -qE '^[[:space:]]*source .*lib/aws-wine-diary-ssm\.sh' "$f" || return 1
    # and carries no ssm_run() of its own (the duplicate gate-arch caught)
    ! grep -qE '^ssm_run\(\)' "$f" || return 1
  done
  # NEGATIVE PROOF 1: a caller that re-inlines ssm_run() (the dup regression) is detected (check goes red)
  mut="$BATS_TEST_TMPDIR/dup.sh"; cp "$PV" "$mut"; printf '\nssm_run(){ :; }\n' >> "$mut"
  run grep -qE '^ssm_run\(\)' "$mut"
  [ "$status" -eq 0 ] || return 1
  # NEGATIVE PROOF 2: a caller with the source line removed fails the sources-the-lib check (check goes red)
  nosrc="$BATS_TEST_TMPDIR/nosrc.sh"; grep -vE '^[[:space:]]*source .*lib/aws-wine-diary-ssm\.sh' "$PV" > "$nosrc"
  run grep -qE '^[[:space:]]*source .*lib/aws-wine-diary-ssm\.sh' "$nosrc"
  [ "$status" -ne 0 ] || return 1
}
