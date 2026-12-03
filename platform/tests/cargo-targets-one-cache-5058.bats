#!/usr/bin/env bats
# @test-type: contract — reads the repo for references to the two old build folders; states their size when present.
# @domain: builds
# @card: #5058
# @owner: silas
#
# #5058 AC5 — ~/.chorus/nightly-cargo-target (28 GB) and ~/.chorus/after-land-cargo-target
# (4.6 GB), 32.6 GB together on 2026-12-02 20:20, are not used by anything: the nightly and
# the land build in canonical's own per-account folder (account_target_dir). Nothing in the
# code names them, so nothing refills them once they are swept. The sweep is the card's
# after-land step, platform/scripts/land-5058-rows, run by the land under Jeff's account,
# which owns them (Jeff 2026-12-03 08:30, option B). The go proves that step exists, sweeps,
# reads sizes before and after, and fails red when a folder cannot be removed; it does not
# prove the live sweep happened, which only the land does.
# NEGATIVE PROOFS: a script that names one is found; a folder that refuses removal turns the
# step red.

ROOT="$(cd "$BATS_TEST_DIRNAME/../.." && pwd)"
CANON="$(dirname "$(git -C "$ROOT" rev-parse --path-format=absolute --git-common-dir)")"   # canonical, also from inside a werk

live_refs() {
  (cd "$1" && git grep -nE 'nightly-cargo-target|after-land-cargo-target' -- \
     '*.rs' '*.sh' '*.py' '*.ts' '*.yaml' '*.yml' '*.plist' 'platform/scripts/*' \
     ':!*/tests/*' ':!*.json' ':!*.md' ':!*.bats' ':!platform/scripts/land-5058-rows' | grep -vE '^[^:]+:[0-9]+:\s*(//|#)')
}

@test "AC5: no code names the old build folders" {
  run live_refs "$ROOT"
  [ -z "$output" ] || { echo "$output"; return 1; }
  for d in nightly-cargo-target after-land-cargo-target; do
    p="${CHORUS_OWNER_HOME:-$(eval echo ~"$(stat -f %Su "$CANON")")}/.chorus/$d"   # the repo owner's home, whoever runs it
    [ -d "$p" ] && echo "$d: $(du -sh "$p" 2>/dev/null | cut -f1) (to sweep)" >&3 || echo "$d: swept" >&3
  done
}

@test "AC5 NEGATIVE: a script naming one is found" {
  T="$BATS_TEST_TMPDIR/repo"; mkdir -p "$T/platform/scripts"; (cd "$T" && git init -q .)
  echo 'export CARGO_TARGET_DIR=$HOME/.chorus/nightly-cargo-target' > "$T/platform/scripts/x.sh"
  (cd "$T" && git add -A)
  run live_refs "$T"
  [[ "$output" == *"x.sh"* ]] || { echo "not found: $output"; return 1; }
}

# sweep_home <dir> — a stand-in home holding both old folders with real files in them
sweep_home() {
  for d in nightly-cargo-target after-land-cargo-target; do
    mkdir -p "$1/.chorus/$d/release/deps"; head -c 1048576 /dev/urandom > "$1/.chorus/$d/release/deps/lib.rlib"
  done
}

@test "AC5: the after-land step sweeps both folders and states their sizes before and after" {
  H="$BATS_TEST_TMPDIR/home"; sweep_home "$H"
  run env SWEEP_HOME="$H" python3 "$ROOT/platform/scripts/land-5058-rows"
  [ "$status" -eq 0 ] && [ -d "$H/.chorus/nightly-cargo-target" ] || { echo "dry run must delete nothing: $output"; return 1; }
  run env SWEEP_HOME="$H" python3 "$ROOT/platform/scripts/land-5058-rows" --apply
  echo "$output" >&3
  [ "$status" -eq 0 ] || { echo "$output"; return 1; }
  [ ! -e "$H/.chorus/nightly-cargo-target" ] && [ ! -e "$H/.chorus/after-land-cargo-target" ] || return 1
  [[ "$output" == *"nightly-cargo-target: 10"*" KB before, 0 KB after"* ]] || { echo "$output"; return 1; }
  run env SWEEP_HOME="$H" python3 "$ROOT/platform/scripts/land-5058-rows" --apply
  [ "$status" -eq 0 ] && [[ "$output" == *"SAME"*"gone"* ]] || { echo "a second land must be SAME: $output"; return 1; }
}

@test "AC5 NEGATIVE: a folder that cannot be removed turns the step red" {
  H="$BATS_TEST_TMPDIR/home2"; sweep_home "$H"
  chmod a-w "$H/.chorus/after-land-cargo-target/release/deps"
  run env SWEEP_HOME="$H" python3 "$ROOT/platform/scripts/land-5058-rows" --apply
  chmod u+w "$H/.chorus/after-land-cargo-target/release/deps"
  [ "$status" -eq 1 ] || { echo "a refused removal must exit 1: $output"; return 1; }
  [[ "$output" == *"REFUSED"*"after-land-cargo-target"* ]] || { echo "$output"; return 1; }
}
