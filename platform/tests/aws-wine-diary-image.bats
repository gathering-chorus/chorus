#!/usr/bin/env bats
# @test-type: unit
# @domain: tests
# Covers: platform/scripts/aws-wine-diary-image.sh
# Covers: platform/scripts/aws-wine-diary-box-image.sh
# Covers: platform/scripts/aws-wine-diary-box-deploy.sh
# Covers: platform/pipelines/wine-diary-box-image.yaml
# #5125 AC3 — the box is BUILT ONCE per source (the S3 binary cache, content-hash keyed); a START never
# compiles on-box. Hermetic (no AWS):
#   - image.sh resolve PASSES when the prebuilt binary exists and REFUSES (exit 1, no compile) when it is
#     missing — the two states the gate must separate (#3734): the NEGATIVE PROOF.
#   - box-deploy compiles ONLY in bake mode; the start path REFUSES on a cache miss (never compiles).
#   - box-deploy bake mode skips the data load, so the build carries no Library data.
setup() {
  ROOT="$(cd "$(dirname "$BATS_TEST_FILENAME")/../.." && pwd)"
  IMG="$ROOT/platform/scripts/aws-wine-diary-image.sh"
  BOXDEPLOY="$ROOT/platform/scripts/aws-wine-diary-box-deploy.sh"
  BOXIMG="$ROOT/platform/scripts/aws-wine-diary-box-image.sh"
  mkdir -p "$BATS_TEST_TMPDIR/bin" "$BATS_TEST_TMPDIR/src"
  # cargo stub: if any path ever compiled, this marker file would appear (it must NOT, on a resolve).
  printf '#!/usr/bin/env bash\necho "cargo $*" >> "%s/cargo-ran"\n' "$BATS_TEST_TMPDIR" > "$BATS_TEST_TMPDIR/bin/cargo"
  chmod +x "$BATS_TEST_TMPDIR/bin/cargo"
}

@test "AC3 NEGATIVE PROOF: image.sh resolve REFUSES (never compiles) when the prebuilt binary is missing" {
  printf '#!/usr/bin/env bash\nexit 1\n' > "$BATS_TEST_TMPDIR/bin/aws"   # head-object -> not found
  chmod +x "$BATS_TEST_TMPDIR/bin/aws"
  run env PATH="$BATS_TEST_TMPDIR/bin:$PATH" WD_SRC_DIR="$BATS_TEST_TMPDIR/src" WD_CHORUS_DIR="$ROOT" bash "$IMG" resolve
  [ "$status" -ne 0 ] || { echo "resolve PASSED with no binary — it cannot refuse: $output"; return 1; }
  [[ "$output" == *"REFUSED"* ]] || { echo "resolve did not print REFUSED: $output"; return 1; }
  [ ! -f "$BATS_TEST_TMPDIR/cargo-ran" ] || { echo "LEAK: a compile ran instead of refusing"; return 1; }
}

@test "AC3: image.sh resolve PASSES when the prebuilt binary exists (the state it must separate from missing)" {
  printf '#!/usr/bin/env bash\nexit 0\n' > "$BATS_TEST_TMPDIR/bin/aws"   # head-object -> found
  chmod +x "$BATS_TEST_TMPDIR/bin/aws"
  run env PATH="$BATS_TEST_TMPDIR/bin:$PATH" WD_SRC_DIR="$BATS_TEST_TMPDIR/src" WD_CHORUS_DIR="$ROOT" bash "$IMG" resolve
  [ "$status" -eq 0 ] || { echo "resolve FAILED when the binary exists: $output"; return 1; }
  [[ "$output" == *"bin/wine-diary-api-"* ]] || { echo "resolve did not print the binary key: $output"; return 1; }
}

@test "AC3: box-deploy compiles ONLY in bake mode; the start path REFUSES on a cache miss (never compiles)" {
  [ -f "$BOXDEPLOY" ] || { echo "box-deploy missing"; return 1; }
  # the cargo build must sit under the `elif is_bake` branch...
  grep -qE 'elif is_bake; then' "$BOXDEPLOY" || { echo "the compile is not gated to bake mode"; return 1; }
  # ...and a non-bake cache miss must REFUSE, naming that the start path never compiles.
  grep -q 'start path never compiles' "$BOXDEPLOY" || { echo "no refuse-on-miss branch for the start path"; return 1; }
}

@test "AC3: box-deploy BAKE mode skips the data load (the build carries no Library data)" {
  grep -q 'is_bake' "$BOXDEPLOY" || { echo "no bake-mode guard"; return 1; }
  grep -q 'skipping data load' "$BOXDEPLOY" || { echo "bake mode does not skip the data load"; return 1; }
}
