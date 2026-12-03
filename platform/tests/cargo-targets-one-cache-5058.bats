#!/usr/bin/env bats
# @test-type: contract — reads the repo for references to the two old build folders; states their size when present.
# @domain: builds
# @card: #5058
# @owner: silas
#
# #5058 AC5 — ~/.chorus/nightly-cargo-target (28 GB) and ~/.chorus/after-land-cargo-target
# (4.6 GB), 32.6 GB together on 2026-12-02 20:20, are not used by anything: the nightly and
# the land build in canonical's own per-account folder (account_target_dir). Nothing in the
# code names them, so nothing refills them once they are swept (Jeff's account owns them).
# NEGATIVE PROOF: a script that names one is found.

ROOT="$(cd "$BATS_TEST_DIRNAME/../.." && pwd)"
CANON="$(dirname "$(git -C "$ROOT" rev-parse --path-format=absolute --git-common-dir)")"   # canonical, also from inside a werk

live_refs() {
  (cd "$1" && git grep -nE 'nightly-cargo-target|after-land-cargo-target' -- \
     '*.rs' '*.sh' '*.py' '*.ts' '*.yaml' '*.yml' '*.plist' 'platform/scripts/*' \
     ':!*/tests/*' ':!*.json' ':!*.md' ':!*.bats' | grep -vE '^[^:]+:[0-9]+:\s*(//|#)')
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
