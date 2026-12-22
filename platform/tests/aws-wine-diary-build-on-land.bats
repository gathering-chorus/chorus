#!/usr/bin/env bats
# @test-type: unit
# @domain: tests
# @card: #5149
# Covers: platform/scripts/wine-diary-image-land
# Covers: platform/pipelines/cicd-land.yaml
# #5149 AC1 — when a wine-diary card lands, the pipeline starts the AWS image build for Library's new
# release; a land that skips it leaves the next Start red, never an old copy reported as current.
# Hermetic: cards and dagu are stubs that log what they are asked; the refuse is the REAL box-deploy
# (Silas 00:44: the negative proof must hit the real refuse, not a stub).
setup() {
  ROOT="$(cd "$(dirname "$BATS_TEST_FILENAME")/../.." && pwd)"
  B="$BATS_TEST_TMPDIR/bin"; mkdir -p "$B" "$BATS_TEST_TMPDIR/scripts"
  LOG="$BATS_TEST_TMPDIR/calls"
  # the trigger runs beside a stand-in image.sh: WD_T_HASH is the key ('' = the hash cannot be computed)
  cp "$ROOT/platform/scripts/wine-diary-image-land" "$BATS_TEST_TMPDIR/scripts/"
  LAND="$BATS_TEST_TMPDIR/scripts/wine-diary-image-land"
  printf '#!/usr/bin/env bash\n[ -n "${WD_T_HASH:-}" ] || { echo "no running Library release" >&2; exit 1; }\necho "$WD_T_HASH"\n' > "$BATS_TEST_TMPDIR/scripts/aws-wine-diary-image.sh"
  # aws stub: head-object answers WD_T_BUILT (1 = a binary exists for that key) and logs the key asked
  cat > "$B/aws" <<'EOF'
#!/usr/bin/env bash
case "$1 $2" in
  "s3api head-object") echo "aws head-object $*" >> "$WD_T_LOG"; [ "${WD_T_BUILT:-}" = 1 ] && exit 0
    [ "${WD_T_S3_DOWN:-}" = 1 ] && { echo "Could not connect to the endpoint URL" >&2; exit 255; }
    echo "An error occurred (404) when calling the HeadObject operation: Not Found" >&2; exit 254 ;;
  *) echo "unexpected aws $*" >&2; exit 1 ;;
esac
EOF
  # dagu stub: logs the enqueue; WD_T_DAGU_FAIL=1 refuses it
  cat > "$B/dagu" <<'EOF'
#!/usr/bin/env bash
echo "dagu $*" >> "$WD_T_LOG"
[ "${WD_T_DAGU_FAIL:-}" = 1 ] && { echo "queue closed" >&2; exit 1; }
echo enqueued
EOF
  chmod +x "$B/aws" "$B/dagu"
  # spine and nudge stand-ins: log what they were asked
  printf '#!/usr/bin/env bash\necho "spine $*" >> "$WD_T_LOG"\n' > "$B/chorus-log"
  printf '#!/usr/bin/env bash\necho "nudge $*" >> "$WD_T_LOG"\n' > "$B/ops-nudge"
  chmod +x "$B/chorus-log" "$B/ops-nudge"
}
land(){ run env PATH="$B:$PATH" WD_IMAGE_LAND_DAGU="$B/dagu" WD_IMAGE_LAND_LOG="$B/chorus-log" WD_IMAGE_LAND_NUDGE="$B/ops-nudge" WD_T_LOG="$LOG" "$@" bash "$LAND" 5999 wren; }

@test "#5149 AC1: a land after which Library's release has no AWS image enqueues the build, on its own pipeline" {
  land WD_T_HASH=abc123
  [ "$status" -eq 0 ] || { echo "$output"; return 1; }
  [[ "$output" == *"result=enqueued"* ]] || { echo "$output"; return 1; }
  grep -q -- '--key bin/wine-diary-api-abc123' "$LOG" || { echo "asked S3 for the wrong key:"; cat "$LOG"; return 1; }
  grep -qE '^dagu --config .* enqueue --run-id wine-diary-image-5999-[0-9]+-[0-9]+ wine-diary-image -- CARD=5999 ROLE=wren$' "$LOG" || { cat "$LOG"; return 1; }
}

@test "#5149 AC1 NEGATIVE PROOF: when the image for Library's release is already built, no build starts" {
  # any card, wine-diary or not: the key is what decides (a chorus-oidc change moves the key; a docs change does not)
  land WD_T_HASH=abc123 WD_T_BUILT=1
  [ "$status" -eq 0 ] && [[ "$output" == *"result=none"* ]] || { echo "$output"; return 1; }
  ! grep -q '^dagu' "$LOG" || { echo "a build was enqueued for a key already built:"; cat "$LOG"; return 1; }
}

@test "#5149 AC1 NEGATIVE PROOF: an uncomputable key or a refused enqueue is loud (spine + nudge to silas), never red for the land" {
  # Silas 00:57: an AWS blip must not red another card's land; it must not be quiet either.
  land WD_T_HASH=""
  [ "$status" -eq 0 ] || { echo "the shared land handler went red: $output"; return 1; }
  [[ "$output" == *"result=failed"* ]] || { echo "$output"; return 1; }
  grep -q '^spine wine-diary.image.trigger.failed wren card=5999 reason=' "$LOG" || { echo "no spine event:"; cat "$LOG"; return 1; }
  grep -q '^nudge silas #5999 land: the AWS image build was not started' "$LOG" || { echo "silas was not told:"; cat "$LOG"; return 1; }
  : > "$LOG"
  land WD_T_HASH=abc123 WD_T_DAGU_FAIL=1
  [ "$status" -eq 0 ] && [[ "$output" == *"result=failed"* ]] || { echo "a refused enqueue: $output"; return 1; }
  grep -q '^spine wine-diary.image.trigger.failed' "$LOG" && grep -q '^nudge silas' "$LOG" || { echo "a refused enqueue was quiet:"; cat "$LOG"; return 1; }
}

@test "#5149 AC1: every werk land's success handler runs the image trigger, and athena-land's failure still shows" {
  for y in cicd-land borg-prove-land; do
    line=$(grep -A1 '^  success:' "$ROOT/platform/pipelines/$y.yaml" | tail -1)
    [[ "$line" == *"platform/scripts/athena-land \${CARD} \${ROLE}"* ]] || { echo "$y: athena-land missing: $line"; return 1; }
    [[ "$line" == *"platform/scripts/wine-diary-image-land \${CARD} \${ROLE}"* ]] || { echo "$y: image trigger missing: $line"; return 1; }
  done
  # NEGATIVE PROOF: the handler's own status is red when athena-land fails, even if the image trigger passes
  line=$(grep -A1 '^  success:' "$ROOT/platform/pipelines/cicd-land.yaml" | tail -1 | sed -E "s/^ *command: '(.*)'$/\1/")
  stubs="$BATS_TEST_TMPDIR/h/platform/scripts"; mkdir -p "$stubs"
  printf '#!/usr/bin/env bash\nexit 0\n' > "$stubs/pair"
  printf '#!/usr/bin/env bash\nexit 1\n' > "$stubs/athena-land"
  printf '#!/usr/bin/env bash\nexit 0\n' > "$stubs/wine-diary-image-land"
  chmod +x "$stubs"/*
  run env CHORUS_HOME="$BATS_TEST_TMPDIR/h" CARD=1 ROLE=wren bash -c "$line"
  [ "$status" -ne 0 ] || { echo "the handler hid athena-land's failure"; return 1; }
  printf '#!/usr/bin/env bash\nexit 0\n' > "$stubs/athena-land"
  run env CHORUS_HOME="$BATS_TEST_TMPDIR/h" CARD=1 ROLE=wren bash -c "$line"
  [ "$status" -eq 0 ] || { echo "the handler failed with both green: $output"; return 1; }
}

@test "#5149 AC1 NEGATIVE PROOF: a release whose build was skipped makes the next Start REFUSE (the real box-deploy)" {
  # A new Library release means a new source hash; with no build, S3 has no binary under that key, and
  # the real box-deploy refuses rather than install an old binary and report it current.
  cat > "$B/aws" <<'EOF'
#!/usr/bin/env bash
case "$1 $2" in
  "ssm send-command") echo cid ;;
  "ssm get-command-invocation") case "$*" in *Status*) echo Success ;; *) echo "" ;; esac ;;
  "s3api head-object") exit 1 ;;   # no binary was built for this release
  *) echo "unexpected aws $*" >&2; exit 1 ;;
esac
EOF
  chmod +x "$B/aws"
  run env PATH="$B:$PATH" WD_SRC_HASH=newrelease0001 WD_SRC_KEY=src/wine-diary-src.tgz \
    bash "$ROOT/platform/scripts/aws-wine-diary-box-deploy.sh" i-testbox
  [ "$status" -ne 0 ] || { echo "the Start passed with no binary for the new release: $output"; return 1; }
  [[ "$output" == *"REFUSE — no prebuilt binary (bin/wine-diary-api-newrelease0001)"* ]] || { echo "$output"; return 1; }
  [[ "$output" != *"install"*"cached binary"* ]] || { echo "an old binary was installed: $output"; return 1; }
}

@test "#5149 AC1: the wine-diary-image pipeline is generated from the graph, on its own queue, and runs the build-once resolve" {
  y="$ROOT/platform/pipelines/wine-diary-image.yaml"
  head -1 "$y" | grep -q 'GENERATED by chorus-make' || { echo "not generated"; return 1; }
  grep -qx 'queue: wine-diary-image' "$y" || { echo "wrong queue"; return 1; }
  grep -qF 'command: "${CHORUS_HOME}/platform/scripts/aws-wine-diary-image.sh resolve"' "$y" || { echo "does not run resolve"; return 1; }
  # NEGATIVE PROOF: its queue exists and is one at a time, and it is never werk-land (the land never waits on it)
  grep -A1 -- '- name: wine-diary-image$' "$ROOT/platform/config/dagu.yaml" | grep -q 'max_concurrency: 1' || { echo "no one-at-a-time queue"; return 1; }
  ! grep -qx 'queue: werk-land' "$y" || return 1
}

@test "#5149 AC1: the trigger and the Start use the same key the build writes (no second list to drift)" {
  grep -q 'aws-wine-diary-image.sh" hash' "$ROOT/platform/scripts/wine-diary-image-land" || { echo "the trigger does not key on image.sh hash"; return 1; }
  grep -q 'key="bin/wine-diary-api-$sha"' "$ROOT/platform/scripts/wine-diary-image-land" || return 1
  ! grep -qE 'repo:wine-diary|chorus-oidc/' "$ROOT/platform/scripts/wine-diary-image-land" || { echo "a label or path list is back in the trigger"; return 1; }
}

@test "#5149 AC1 NEGATIVE PROOF: S3 that cannot be asked is loud, never read as 'not built' (no blind build)" {
  land WD_T_HASH=abc123 WD_T_S3_DOWN=1
  [ "$status" -eq 0 ] && [[ "$output" == *"result=failed"* ]] || { echo "$output"; return 1; }
  [[ "$output" == *"S3 could not be asked"* ]] || { echo "$output"; return 1; }
  ! grep -q '^dagu' "$LOG" || { echo "a build was enqueued on an S3 outage:"; cat "$LOG"; return 1; }
  grep -q '^spine wine-diary.image.trigger.failed' "$LOG" || { cat "$LOG"; return 1; }
}

@test "#5149 AC1 NEGATIVE PROOF: a warning from the key script never becomes part of the S3 key" {
  printf '#!/usr/bin/env bash\necho "warning: slow disk" >&2\necho abc123\n' > "$BATS_TEST_TMPDIR/scripts/aws-wine-diary-image.sh"
  land WD_T_HASH=abc123
  grep -q -- '--key bin/wine-diary-api-abc123 ' "$LOG" || { echo "the key was corrupted:"; cat "$LOG"; return 1; }
}
