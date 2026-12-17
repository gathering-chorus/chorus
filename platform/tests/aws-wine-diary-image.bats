#!/usr/bin/env bats
# @test-type: unit
# @domain: tests
# Covers: platform/scripts/aws-wine-diary-image.sh
# Covers: platform/scripts/aws-wine-diary-box-image.sh
# Covers: platform/scripts/aws-wine-diary-box-deploy.sh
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

@test "AC3 NEGATIVE PROOF: box-deploy in the START path (full mode) REFUSES on a cache miss, never compiles" {
  # kills the is_bake(){ true; } mutant: full mode + cache miss must hit the REFUSE branch, not compile.
  mkdir -p "$BATS_TEST_TMPDIR/bin"
  cat > "$BATS_TEST_TMPDIR/bin/aws" <<'STUB'
#!/usr/bin/env bash
case "$1 $2" in
  "ssm send-command") echo cid-test ;;
  "ssm get-command-invocation") case "$*" in *Status*) echo Success ;; *) echo "" ;; esac ;;
  "s3api head-object") exit 1 ;;   # the prebuilt binary is NOT cached -> a miss (explicit, matches before the wildcard)
  *) echo "unexpected aws: $1 $2" >&2; exit 1 ;;   # fail loud: nothing else should be called, and this can never silently pass head-object
esac
STUB
  printf '#!/usr/bin/env bash\necho "cargo $*" >> "%s/cargo-ran"\n' "$BATS_TEST_TMPDIR" > "$BATS_TEST_TMPDIR/bin/cargo"
  chmod +x "$BATS_TEST_TMPDIR/bin/aws" "$BATS_TEST_TMPDIR/bin/cargo"
  run env PATH="$BATS_TEST_TMPDIR/bin:$PATH" WD_SRC_HASH=deadbeefcafe WD_SRC_KEY=src/wine-diary-src.tgz WD_BOX_MODE=full bash "$BOXDEPLOY" i-testbox
  [ "$status" -ne 0 ] || { echo "box-deploy PASSED a full-mode cache miss — the start path must REFUSE: $output"; return 1; }
  # branch-specific: it must reach the REFUSE line, not die early — this is what makes the test non-vacuous.
  [[ "$output" == *"REFUSE — no prebuilt binary"* ]] || { echo "exited non-zero but NOT via the REFUSE branch (vacuous): $output"; return 1; }
  [ ! -f "$BATS_TEST_TMPDIR/cargo-ran" ] || { echo "LEAK: box-deploy compiled in the start path (is_bake mutant would survive)"; return 1; }
}

@test "AC3 NEGATIVE PROOF: box-deploy FAILS LOUD (not REFUSE) when the source hash cannot be computed" {
  # kills the mutant that drops the hash fail-loud guards: a broken source tree must error with a HASH
  # message, DISTINCT from a cache-miss REFUSE — so the two states cannot be confused (gate-quality #5125).
  mkdir -p "$BATS_TEST_TMPDIR/bin"
  cat > "$BATS_TEST_TMPDIR/bin/aws" <<'STUB'
#!/usr/bin/env bash
case "$1 $2" in
  "ssm send-command") echo cid-test ;;
  "ssm get-command-invocation") case "$*" in *Status*) echo Success ;; *) echo "" ;; esac ;;
  *) echo "unexpected aws: $1 $2" >&2; exit 1 ;;
esac
STUB
  printf '#!/usr/bin/env bash\necho "cargo $*" >> "%s/cargo-ran"\n' "$BATS_TEST_TMPDIR" > "$BATS_TEST_TMPDIR/bin/cargo"
  chmod +x "$BATS_TEST_TMPDIR/bin/aws" "$BATS_TEST_TMPDIR/bin/cargo"
  # WD_SRC_DIR missing + no WD_SRC_HASH override -> image.sh hash exits non-zero -> box-deploy must catch it.
  run env PATH="$BATS_TEST_TMPDIR/bin:$PATH" WD_SRC_DIR="$BATS_TEST_TMPDIR/nope" WD_CHORUS_DIR="$ROOT" WD_SRC_KEY=src/wine-diary-src.tgz WD_BOX_MODE=full bash "$BOXDEPLOY" i-testbox
  [ "$status" -ne 0 ] || { echo "box-deploy PASSED with an uncomputable hash: $output"; return 1; }
  [[ "$output" == *"source content hash"* ]] || { echo "did NOT fail loud on the hash (mutant would misreport a cache miss): $output"; return 1; }
  [[ "$output" != *"REFUSE — no prebuilt binary"* ]] || { echo "a hash failure was misreported as a cache-miss REFUSE: $output"; return 1; }
  [ ! -f "$BATS_TEST_TMPDIR/cargo-ran" ] || { echo "LEAK: compiled despite an uncomputable hash"; return 1; }
}

@test "AC3 NEGATIVE PROOF: box-deploy BAKE mode FAILS LOUD if the S3 cache write fails (artifact must persist)" {
  # kills the mutant that restores `|| true` on the cache write: a failed cache must fail the build, not
  # silently succeed with no persisted artifact. The stub fails ONLY the 'cache binary to S3' step.
  mkdir -p "$BATS_TEST_TMPDIR/bin"
  last="$BATS_TEST_TMPDIR/last-comment"
  cat > "$BATS_TEST_TMPDIR/bin/aws" <<STUB
#!/usr/bin/env bash
case "\$1 \$2" in
  "ssm send-command")
    c=""; while [ \$# -gt 0 ]; do [ "\$1" = --comment ] && c="\$2"; shift; done
    printf '%s' "\$c" > "$last"; echo cid-test ;;
  "ssm get-command-invocation")
    case "\$*" in
      *Status*) if [ "\$(cat "$last" 2>/dev/null)" = "cache binary to S3" ]; then echo Failed; else echo Success; fi ;;
      *) echo "" ;;
    esac ;;
  "s3api head-object") exit 1 ;;   # cache miss -> bake compiles, then tries to cache (explicit, before the wildcard)
  *) echo "unexpected aws: \$1 \$2" >&2; exit 1 ;;
esac
STUB
  chmod +x "$BATS_TEST_TMPDIR/bin/aws"
  run env PATH="$BATS_TEST_TMPDIR/bin:$PATH" WD_SRC_HASH=deadbeefcafe WD_SRC_KEY=src/wine-diary-src.tgz WD_BOX_MODE=bake bash "$BOXDEPLOY" i-testbox
  [ "$status" -ne 0 ] || { echo "box-deploy bake PASSED despite a failed cache write (|| true mutant survives): $output"; return 1; }
  [[ "$output" == *"FAILED to cache"* ]] || { echo "did NOT fail loud on the cache-write failure: $output"; return 1; }
}

@test "AC3 NEGATIVE PROOF: box-image STOPS the box when a step fails (the sole stop path fires)" {
  # kills a removed/no-op `trap stop_box EXIT` mutant: a failure AFTER the box starts must still stop it.
  mkdir -p "$BATS_TEST_TMPDIR/bin" "$BATS_TEST_TMPDIR/src" "$BATS_TEST_TMPDIR/bk"
  : > "$BATS_TEST_TMPDIR/src/f"
  ts=2026-01-01_00-00-00; : > "$BATS_TEST_TMPDIR/bk/wine-diary_$ts.trig"; : > "$BATS_TEST_TMPDIR/bk/wine-diary-bytes_$ts.tar.gz"
  calls="$BATS_TEST_TMPDIR/aws-calls"
  cat > "$BATS_TEST_TMPDIR/bin/aws" <<STUB
#!/usr/bin/env bash
echo "\$1 \$2" >> "$calls"
case "\$1 \$2" in
  "ec2 describe-instances") echo i-testbox ;;
  "ec2 start-instances") exit 1 ;;   # FAIL right after the trap is armed -> box-image must stop the box
  "ssm describe-instance-information") echo Online ;;
  "ssm send-command") echo cid ;;
  "ssm get-command-invocation") echo Success ;;
  *) echo None ;;
esac
STUB
  chmod +x "$BATS_TEST_TMPDIR/bin/aws"
  run env PATH="$BATS_TEST_TMPDIR/bin:$PATH" WD_SRC_DIR="$BATS_TEST_TMPDIR/src" WD_CHORUS_DIR="$ROOT" WD_BACKUP_DIR="$BATS_TEST_TMPDIR/bk" WD_SRC_HASH=deadbeef bash "$BOXIMG" provision-and-bake
  [ "$status" -ne 0 ] || { echo "box-image PASSED despite the start failure: $output"; return 1; }
  # non-vacuous: the box must actually have reached start-instances (trap armed) before failing...
  grep -q 'ec2 start-instances' "$calls" || { echo "box-image never reached start-instances — test is vacuous:"; cat "$calls" 2>/dev/null; return 1; }
  # ...and the trap must then have STOPPED it.
  grep -q 'ec2 stop-instances' "$calls" || { echo "box-image did NOT stop the box on failure (the trap did not fire):"; cat "$calls" 2>/dev/null; return 1; }
}
