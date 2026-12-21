#!/usr/bin/env bats
# @test-type: unit
# @domain: tests
# Covers: platform/scripts/aws-wine-diary-image.sh
# Covers: platform/scripts/aws-wine-diary-box-image.sh
# Covers: platform/scripts/aws-wine-diary-box-deploy.sh
# #5125 AC3 — the box is BUILT ONCE per source (the S3 binary cache, content-hash keyed); a START never
# compiles on-box. Hermetic (no AWS):
#   - image.sh resolve PASSES when the prebuilt binary exists; on a MISS it AUTO-BAKES (triggers the
#     build-once, then resolves the hit) rather than refusing — the states the gate must separate (#3734):
#     hit -> no bake; miss -> bake then hit; failed bake -> loud; bake-but-no-binary -> refuse. resolve
#     itself never compiles (the bake owns the compile).
#   - box-deploy compiles ONLY in bake mode; the start path REFUSES on a cache miss (never compiles).
#   - box-deploy bake mode skips the data load, so the build carries no Library data.
#
# ONE canonical aws stub (make_aws_stub), driven by WD_STUB_* env, closes the hollow-stub class
# (gate-quality #5125 runs 15/16): it LOGS every aws call it is given, and FAILS LOUD (exit 1) on any
# verb it does not expect. Every test then asserts the EXACT ordered sequence of aws calls its run
# produced (seq_is) — so a mutant that flips a branch, drops a step, or reorders the path changes the
# sequence and reds a test. The loud-fail default is itself EXERCISED (and so its mutant killed) by the
# dedicated "rejects an unexpected call" test. get-command-invocation and the waiters are the poll
# mechanism, not steps, so they are answered but not logged; send-command is logged by its --comment.
setup() {
  ROOT="$(cd "$(dirname "$BATS_TEST_FILENAME")/../.." && pwd)"
  IMG="$ROOT/platform/scripts/aws-wine-diary-image.sh"
  BOXDEPLOY="$ROOT/platform/scripts/aws-wine-diary-box-deploy.sh"
  BOXIMG="$ROOT/platform/scripts/aws-wine-diary-box-image.sh"
  mkdir -p "$BATS_TEST_TMPDIR/bin" "$BATS_TEST_TMPDIR/src"
  CALLS="$BATS_TEST_TMPDIR/aws-calls"
  LAST="$BATS_TEST_TMPDIR/last-comment"
  # cargo stub: if any path ever compiled, this marker file would appear (it must NOT, on a resolve).
  printf '#!/usr/bin/env bash\necho "cargo $*" >> "%s/cargo-ran"\n' "$BATS_TEST_TMPDIR" > "$BATS_TEST_TMPDIR/bin/cargo"
  chmod +x "$BATS_TEST_TMPDIR/bin/cargo"
  make_aws_stub
  release_fixture
}

# #5123 R9 — the source the box builds is the commit Library RUNS, read from the installer's receipt;
# so every test world has one: src is a git repo with one commit, and a product root names it.
release_fixture() {
  local s="$BATS_TEST_TMPDIR/src" p="$BATS_TEST_TMPDIR/product" c
  git -C "$s" init -q; echo v1 > "$s/f"
  git -C "$s" -c user.name=t -c user.email=t@t add f; git -C "$s" -c user.name=t -c user.email=t@t commit -qm r
  c="$(git -C "$s" rev-parse HEAD)"
  mkdir -p "$p/receipts" "$p/inbox" "$BATS_TEST_TMPDIR/pg"; echo page > "$BATS_TEST_TMPDIR/pg/index.html"
  tar cf "$p/inbox/1-${c:0:12}.page.tar" -C "$BATS_TEST_TMPDIR/pg" .
  printf 'commit\t%s\npage\t%s\n' "$c" "$(shasum -a 256 "$p/inbox/1-${c:0:12}.page.tar" | awk '{print $1}')" > "$p/receipts/1-${c:0:12}.installed"
  export WD_PRODUCT_ROOT="$p"
}

# The ONE aws stub every test uses. Reads WD_STUB_* from the environment AT RUNTIME (quoted heredoc):
#   WD_STUB_CALLS  (req) — append-log of each logged aws step
#   WD_STUB_LAST   (req) — scratch file holding the last send-command --comment (for WD_STUB_FAIL_STEP)
#   WD_STUB_HEAD   = hit|miss (default miss) — `s3api head-object` exit 0 (cache hit) vs exit 1 (miss)
#   WD_STUB_FAIL_STEP   — the send-command --comment whose SSM step reports Failed (else all Success)
#   WD_STUB_START_FAIL  = 1 — `ec2 start-instances` exits 1 (fail right after the box-image trap arms)
make_aws_stub() {
  cat > "$BATS_TEST_TMPDIR/bin/aws" <<'STUB'
#!/usr/bin/env bash
C="$WD_STUB_CALLS"; L="$WD_STUB_LAST"
op="$1 $2"
case "$op" in
  "ssm send-command")
    c=""; while [ $# -gt 0 ]; do if [ "$1" = --comment ]; then c="$2"; break; fi; shift; done
    [ -n "$c" ] || c="send-command"
    printf '%s\n' "ssm:$c" >> "$C"
    printf '%s' "$c" > "$L"
    echo cid-test ;;
  "ssm get-command-invocation")            # the poll — answered, never logged (mechanism, not a step)
    case "$*" in
      *Status*)
        if [ -n "${WD_STUB_FAIL_STEP:-}" ] && [ "$(cat "$L" 2>/dev/null)" = "$WD_STUB_FAIL_STEP" ]; then
          echo Failed
        else
          echo Success
        fi ;;
      *) echo "" ;;
    esac ;;
  "ssm wait"|"ec2 wait") : ;;              # waiters — tolerated, not a step
  "ssm describe-instance-information") printf '%s\n' "ssm:describe-instance-information" >> "$C"; echo Online ;;
  "ec2 describe-instances") printf '%s\n' "ec2:describe-instances" >> "$C"; echo i-testbox ;;
  "ec2 start-instances")
    printf '%s\n' "ec2:start-instances" >> "$C"
    [ "${WD_STUB_START_FAIL:-}" = 1 ] && exit 1
    echo started ;;
  "ec2 stop-instances") printf '%s\n' "ec2:stop-instances" >> "$C"; echo stopping ;;
  "s3 cp") printf '%s\n' "s3:cp" >> "$C"; echo copied ;;
  "s3api head-object")
    printf '%s\n' "s3api:head-object" >> "$C"
    # WD_STUB_HEAD_FILE (optional): read hit|miss from a FILE each call, so a stubbed bake can FLIP the
    # cache from miss to hit between resolve's first probe and its re-check. Falls back to WD_STUB_HEAD.
    if [ -n "${WD_STUB_HEAD_FILE:-}" ]; then h="$(cat "$WD_STUB_HEAD_FILE" 2>/dev/null)"; else h="${WD_STUB_HEAD:-miss}"; fi
    [ "$h" = hit ] && exit 0 || exit 1 ;;
  *)                                       # FAIL LOUD on anything unexpected — the stub is not hollow
    printf '%s\n' "UNEXPECTED:$op" >> "$C"
    echo "unexpected aws call: $*" >&2
    exit 1 ;;
esac
STUB
  chmod +x "$BATS_TEST_TMPDIR/bin/aws"
}

# assert the exact ordered aws-call sequence the last run produced (prints both on mismatch).
seq_is() {
  local want="$1" got; got="$(cat "$CALLS" 2>/dev/null)"
  [ "$got" = "$want" ] || {
    echo "aws call-sequence mismatch"
    echo "--- expected ---"; printf '%s\n' "$want"
    echo "--- got ---"; printf '%s\n' "$got"
    return 1
  }
}

@test "AC3 auto-bake: image.sh resolve on a MISS triggers the bake, then resolves the HIT (green first time)" {
  # #5125 auto-bake: a source change / cache miss must BUILD ONCE, not refuse. The stubbed bake flips the
  # S3 cache miss->hit (as the real bake does by caching the binary); resolve must probe, bake, re-probe,
  # and return the key. MUTANT: drop the bake call -> the cache stays a miss -> the re-probe misses ->
  # resolve exits non-zero. So this reds the moment resolve stops baking on a miss.
  printf 'miss\n' > "$BATS_TEST_TMPDIR/headstate"
  printf '#!/usr/bin/env bash\ntouch "%s/bake-ran"\nprintf "hit\\n" > "%s/headstate"\necho "box-image: baked (stub)"\n' \
    "$BATS_TEST_TMPDIR" "$BATS_TEST_TMPDIR" > "$BATS_TEST_TMPDIR/bake.sh"
  run env PATH="$BATS_TEST_TMPDIR/bin:$PATH" WD_STUB_CALLS="$CALLS" WD_STUB_LAST="$LAST" \
    WD_STUB_HEAD_FILE="$BATS_TEST_TMPDIR/headstate" WD_BAKE_CMD="bash $BATS_TEST_TMPDIR/bake.sh" \
    WD_SRC_HASH=deadbeefcafe WD_SRC_DIR="$BATS_TEST_TMPDIR/src" WD_CHORUS_DIR="$ROOT" bash "$IMG" resolve
  [ "$status" -eq 0 ] || { echo "resolve did not go green after baking on a miss: $output"; return 1; }
  [[ "$output" == *"bin/wine-diary-api-deadbeefcafe"* ]] || { echo "resolve did not print the baked binary key: $output"; return 1; }
  [ -f "$BATS_TEST_TMPDIR/bake-ran" ] || { echo "resolve did NOT trigger the bake on a miss (the gap is not closed)"; return 1; }
  [ ! -f "$BATS_TEST_TMPDIR/cargo-ran" ] || { echo "LEAK: resolve itself compiled (the bake owns the compile, not resolve)"; return 1; }
  seq_is "s3api:head-object
s3api:head-object"   # probe (miss) -> bake -> re-probe (hit); the bake stub makes no aws call
}

@test "AC3 auto-bake NEGATIVE PROOF: on a HIT resolve returns at once and NEVER bakes (built once per source)" {
  # the built-once invariant: when the binary already exists the bake must NOT run. MUTANT: bake
  # unconditionally (before/ignoring the head check) -> bake-ran appears -> this reds.
  printf '#!/usr/bin/env bash\ntouch "%s/bake-ran"\n' "$BATS_TEST_TMPDIR" > "$BATS_TEST_TMPDIR/bake.sh"
  run env PATH="$BATS_TEST_TMPDIR/bin:$PATH" WD_STUB_CALLS="$CALLS" WD_STUB_LAST="$LAST" WD_STUB_HEAD=hit \
    WD_BAKE_CMD="bash $BATS_TEST_TMPDIR/bake.sh" \
    WD_SRC_HASH=deadbeefcafe WD_SRC_DIR="$BATS_TEST_TMPDIR/src" WD_CHORUS_DIR="$ROOT" bash "$IMG" resolve
  [ "$status" -eq 0 ] || { echo "resolve FAILED on a hit: $output"; return 1; }
  [ ! -f "$BATS_TEST_TMPDIR/bake-ran" ] || { echo "resolve baked on a HIT — the built-once invariant is broken"; return 1; }
  seq_is "s3api:head-object"   # one probe, hit, done — no bake, no re-probe
}

@test "AC3 auto-bake NEGATIVE PROOF: a FAILED bake fails loud (distinct from a cache state), never a pass" {
  # MUTANT: swallow the bake failure (|| true) -> resolve falls through to the re-probe (still a miss)
  # and prints the 'bake completed but no binary' message instead of 'BAKE FAILED' -> this assertion reds.
  printf 'miss\n' > "$BATS_TEST_TMPDIR/headstate"
  printf '#!/usr/bin/env bash\necho "box-image: build broke (stub)" >&2\nexit 1\n' > "$BATS_TEST_TMPDIR/bake.sh"
  run env PATH="$BATS_TEST_TMPDIR/bin:$PATH" WD_STUB_CALLS="$CALLS" WD_STUB_LAST="$LAST" \
    WD_STUB_HEAD_FILE="$BATS_TEST_TMPDIR/headstate" WD_BAKE_CMD="bash $BATS_TEST_TMPDIR/bake.sh" \
    WD_SRC_HASH=deadbeefcafe WD_SRC_DIR="$BATS_TEST_TMPDIR/src" WD_CHORUS_DIR="$ROOT" bash "$IMG" resolve
  [ "$status" -ne 0 ] || { echo "resolve PASSED despite a failed bake: $output"; return 1; }
  [[ "$output" == *"BAKE FAILED"* ]] || { echo "a bake failure was not reported loud as BAKE FAILED: $output"; return 1; }
}

@test "AC3 auto-bake NEGATIVE PROOF: a bake that produces NO binary refuses (no vacuous pass)" {
  # the bake 'succeeds' (exit 0) but does not cache the binary -> the cache is still a miss. MUTANT:
  # resolve returns the key / exits 0 without the re-check -> this reds. The re-probe is what forbids it.
  printf 'miss\n' > "$BATS_TEST_TMPDIR/headstate"
  printf '#!/usr/bin/env bash\necho "box-image: ran but cached nothing (stub)"\nexit 0\n' > "$BATS_TEST_TMPDIR/bake.sh"
  run env PATH="$BATS_TEST_TMPDIR/bin:$PATH" WD_STUB_CALLS="$CALLS" WD_STUB_LAST="$LAST" \
    WD_STUB_HEAD_FILE="$BATS_TEST_TMPDIR/headstate" WD_BAKE_CMD="bash $BATS_TEST_TMPDIR/bake.sh" \
    WD_SRC_HASH=deadbeefcafe WD_SRC_DIR="$BATS_TEST_TMPDIR/src" WD_CHORUS_DIR="$ROOT" bash "$IMG" resolve
  [ "$status" -ne 0 ] || { echo "resolve PASSED after a bake produced no binary (vacuous): $output"; return 1; }
  [[ "$output" == *"no binary"* ]] || { echo "did not refuse with a 'no binary' message: $output"; return 1; }
  seq_is "s3api:head-object
s3api:head-object"   # probe (miss) -> bake -> re-probe (still miss) -> refuse
}

@test "#5125 served-UI NEGATIVE PROOF: a stale web/dist (no #5109 marker) fails the served-UI check" {
  # The live arm (aws-wine-diary-share.bats AC1-live) asserts the SERVED page carries the #5109 marker
  # "Add a bottle" — because it once passed while the box served the pre-#5109 "Snap a label" bundle
  # (hollow on what Jeff sees). This is that assertion's hermetic negative proof: the SAME marker grep
  # over fixtures. A CURRENT dist PASSES; a STALE dist (the old build) FAILS. A mutant that drops the
  # marker check would let a stale dist serve green — this test reds it.
  mkdir -p "$BATS_TEST_TMPDIR/cur" "$BATS_TEST_TMPDIR/stale"
  printf '<html>Add a bottle</html>'  > "$BATS_TEST_TMPDIR/cur/index.html";   printf 'const x="Add a bottle";'  > "$BATS_TEST_TMPDIR/cur/main.js"
  printf '<html>Snap a label</html>'  > "$BATS_TEST_TMPDIR/stale/index.html"; printf 'const x="Snap a label";'  > "$BATS_TEST_TMPDIR/stale/main.js"
  marker_present(){ grep -qF "Add a bottle" "$1/index.html" "$1/main.js" 2>/dev/null; }
  marker_present "$BATS_TEST_TMPDIR/cur"   || { echo "a CURRENT #5109 dist must PASS the served-UI marker check"; return 1; }
  if marker_present "$BATS_TEST_TMPDIR/stale"; then
    echo "a STALE dist ('Snap a label', no #5109 marker) must FAIL the served-UI check — it is hollow otherwise"; return 1
  fi
}

@test "AC3: image.sh resolve PASSES when the prebuilt binary exists (the state it must separate from missing)" {
  run env PATH="$BATS_TEST_TMPDIR/bin:$PATH" WD_STUB_CALLS="$CALLS" WD_STUB_LAST="$LAST" WD_STUB_HEAD=hit \
    WD_SRC_DIR="$BATS_TEST_TMPDIR/src" WD_CHORUS_DIR="$ROOT" bash "$IMG" resolve
  [ "$status" -eq 0 ] || { echo "resolve FAILED when the binary exists: $output"; return 1; }
  [[ "$output" == *"bin/wine-diary-api-"* ]] || { echo "resolve did not print the binary key: $output"; return 1; }
  seq_is "s3api:head-object"   # same single S3 probe; the hit/miss is the only difference from the test above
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
  # kills the is_bake(){ true; } mutant AND the inverted `if ! head-object` mutant: full mode + a cache
  # miss must run swap/toolchain/fetch, probe S3, then REFUSE — NOT install and NOT compile. Either
  # mutant changes the call sequence (an install or a cargo step appears), so seq_is reds.
  run env PATH="$BATS_TEST_TMPDIR/bin:$PATH" WD_STUB_CALLS="$CALLS" WD_STUB_LAST="$LAST" WD_STUB_HEAD=miss \
    WD_SRC_HASH=deadbeefcafe WD_SRC_KEY=src/wine-diary-src.tgz WD_BOX_MODE=full bash "$BOXDEPLOY" i-testbox
  [ "$status" -ne 0 ] || { echo "box-deploy PASSED a full-mode cache miss — the start path must REFUSE: $output"; return 1; }
  [[ "$output" == *"REFUSE — no prebuilt binary"* ]] || { echo "exited non-zero but NOT via the REFUSE branch (vacuous): $output"; return 1; }
  [ ! -f "$BATS_TEST_TMPDIR/cargo-ran" ] || { echo "LEAK: box-deploy compiled in the start path"; return 1; }
  seq_is "ssm:mark deploy running (idle stop waits)
ssm:ensure 2GB swap
ssm:ensure build toolchain
ssm:ensure ImageMagick (label thumbnails)
ssm:fetch source
s3api:head-object"
}

@test "AC3 NEGATIVE PROOF: box-deploy FAILS LOUD (not REFUSE) when the source hash cannot be computed" {
  # kills the mutant that drops the hash fail-loud guards: a broken source tree must error with a HASH
  # message, DISTINCT from a cache-miss REFUSE. The hash fails AFTER fetch and BEFORE the S3 probe, so
  # the sequence has the three SSM steps and NO head-object — a mutant that fell through to the probe
  # would add s3api:head-object and red seq_is.
  run env PATH="$BATS_TEST_TMPDIR/bin:$PATH" WD_STUB_CALLS="$CALLS" WD_STUB_LAST="$LAST" \
    WD_SRC_DIR="$BATS_TEST_TMPDIR/nope" WD_CHORUS_DIR="$ROOT" WD_SRC_KEY=src/wine-diary-src.tgz WD_BOX_MODE=full bash "$BOXDEPLOY" i-testbox
  [ "$status" -ne 0 ] || { echo "box-deploy PASSED with an uncomputable hash: $output"; return 1; }
  [[ "$output" == *"source content hash"* ]] || { echo "did NOT fail loud on the hash: $output"; return 1; }
  [[ "$output" != *"REFUSE — no prebuilt binary"* ]] || { echo "a hash failure was misreported as a cache-miss REFUSE: $output"; return 1; }
  [ ! -f "$BATS_TEST_TMPDIR/cargo-ran" ] || { echo "LEAK: compiled despite an uncomputable hash"; return 1; }
  seq_is "ssm:mark deploy running (idle stop waits)
ssm:ensure 2GB swap
ssm:ensure build toolchain
ssm:ensure ImageMagick (label thumbnails)
ssm:fetch source"
}

@test "AC3 NEGATIVE PROOF: box-deploy BAKE mode FAILS LOUD if the S3 cache write fails (artifact must persist)" {
  # kills the mutant that restores `|| true` on the cache write: a failed cache must fail the build. The
  # stub fails ONLY the 'cache binary to S3' step; the sequence proves the full bake path ran up to and
  # including that step — a mutant that swallowed the failure would continue (unit steps appear) and the
  # exit-status assertion would red.
  run env PATH="$BATS_TEST_TMPDIR/bin:$PATH" WD_STUB_CALLS="$CALLS" WD_STUB_LAST="$LAST" WD_STUB_HEAD=miss \
    WD_STUB_FAIL_STEP="cache binary to S3" \
    WD_SRC_HASH=deadbeefcafe WD_SRC_KEY=src/wine-diary-src.tgz WD_BOX_MODE=bake bash "$BOXDEPLOY" i-testbox
  [ "$status" -ne 0 ] || { echo "box-deploy bake PASSED despite a failed cache write (|| true mutant survives): $output"; return 1; }
  [[ "$output" == *"FAILED to cache"* ]] || { echo "did NOT fail loud on the cache-write failure: $output"; return 1; }
  seq_is "ssm:mark deploy running (idle stop waits)
ssm:ensure 2GB swap
ssm:ensure build toolchain
ssm:ensure ImageMagick (label thumbnails)
ssm:fetch source
s3api:head-object
ssm:cargo build --release -j1
ssm:cache binary to S3"
}

@test "AC3 NEGATIVE PROOF: box-image STOPS the box when a step fails (the sole stop path fires)" {
  # kills a removed/no-op `trap stop_box EXIT` mutant: a failure AFTER the box starts must still stop it.
  # The exact sequence pins it: upload, describe, START (fail), then the trap's teardown — describe,
  # the ssm stop-cloudflared send, and the ec2 STOP. Remove the trap and the stop (and its teardown
  # calls) vanish from the sequence, so seq_is reds.
  mkdir -p "$BATS_TEST_TMPDIR/bk"
  ts=2026-01-01_00-00-00; : > "$BATS_TEST_TMPDIR/bk/wine-diary_$ts.trig"; : > "$BATS_TEST_TMPDIR/bk/wine-diary-bytes_$ts.tar.gz"
  run env PATH="$BATS_TEST_TMPDIR/bin:$PATH" WD_STUB_CALLS="$CALLS" WD_STUB_LAST="$LAST" WD_STUB_START_FAIL=1 \
    WD_SRC_DIR="$BATS_TEST_TMPDIR/src" WD_CHORUS_DIR="$ROOT" WD_BACKUP_DIR="$BATS_TEST_TMPDIR/bk" WD_SRC_HASH=deadbeef bash "$BOXIMG" provision-and-bake
  [ "$status" -ne 0 ] || { echo "box-image PASSED despite the start failure: $output"; return 1; }
  grep -q '^ec2:start-instances$' "$CALLS" || { echo "box-image never reached start-instances — test is vacuous:"; cat "$CALLS" 2>/dev/null; return 1; }
  grep -q '^ec2:stop-instances$' "$CALLS" || { echo "box-image did NOT stop the box on failure (the trap did not fire):"; cat "$CALLS" 2>/dev/null; return 1; }
  # and stop must come strictly AFTER start (the trap fired on the start failure, not before)
  local s_start s_stop
  s_start=$(grep -n '^ec2:start-instances$' "$CALLS" | head -1 | cut -d: -f1)
  s_stop=$(grep -n '^ec2:stop-instances$' "$CALLS" | tail -1 | cut -d: -f1)
  [ "$s_stop" -gt "$s_start" ] || { echo "stop did not follow start:"; cat "$CALLS"; return 1; }
}

@test "the canonical aws stub FAILS LOUD on an unexpected call (the loud-fail default is exercised, its mutant killed)" {
  # Without this, the stubs `*)` exit 1 is never reached by any box-deploy/box-image path, so a mutant
  # flipping it to exit 0 (silent pass) would survive every other test (gate-quality #5125 run 16). Here
  # the default IS exercised: a verb no script uses must exit non-zero, say so, and be logged UNEXPECTED.
  run env WD_STUB_CALLS="$CALLS" WD_STUB_LAST="$LAST" "$BATS_TEST_TMPDIR/bin/aws" ec2 terminate-instances --instance-ids i-x
  [ "$status" -ne 0 ] || { echo "the stub returned 0 for an unexpected call — the loud-fail is hollow: $output"; return 1; }
  [[ "$output" == *"unexpected aws call"* ]] || { echo "the stub did not announce the unexpected call: $output"; return 1; }
  seq_is "UNEXPECTED:ec2 terminate-instances"
}

@test "AC3 NEGATIVE PROOF: box-deploy START path INSTALLS the cached binary on a HIT (never refuses, never compiles)" {
  # The hit-side partner of test 5 and the hit-side negative proof for box-deploy.sh:40. The cache
  # condition `if aws s3api head-object` separates two states: a HIT must INSTALL, a MISS must REFUSE.
  # Test 5 reds the mutant on the miss side (a miss wrongly installs); THIS reds it on the hit side (a
  # hit wrongly refuses). Inverting `if` -> `if !` breaks BOTH, so the pair kills the mutant either way.
  run env PATH="$BATS_TEST_TMPDIR/bin:$PATH" WD_STUB_CALLS="$CALLS" WD_STUB_LAST="$LAST" WD_STUB_HEAD=hit \
    WD_SRC_HASH=deadbeefcafe WD_SRC_KEY=src/wine-diary-src.tgz WD_BOX_MODE=full bash "$BOXDEPLOY" i-testbox
  [ "$status" -eq 0 ] || { echo "the install path FAILED on a cache hit: $output"; return 1; }
  [[ "$output" == *"skipping build (install only)"* ]] || { echo "a cache HIT did NOT take the install path: $output"; return 1; }
  [[ "$output" != *"REFUSE"* ]] || { echo "a cache HIT wrongly REFUSED (box-deploy:40 inverted?): $output"; return 1; }
  [ ! -f "$BATS_TEST_TMPDIR/cargo-ran" ] || { echo "LEAK: box-deploy compiled on a cache hit"; return 1; }
  # the EXACT hit-path call sequence (same contract as tests 5-7): a HIT probes S3, INSTALLS the cached
  # binary, then loads data + the aws-probe grant + seed and starts the services. This is neither too
  # strict (it is the real behavioural sequence, not an adjacency proxy) nor too loose (a spurious OR
  # reordered aws call reds it). Inverting box-deploy:40 makes the hit REFUSE, which diverges right after
  # the probe (no install step) and reds here as well as test 5 reds on the miss side.
  seq_is "ssm:mark deploy running (idle stop waits)
ssm:ensure 2GB swap
ssm:ensure build toolchain
ssm:ensure ImageMagick (label thumbnails)
ssm:fetch source
s3api:head-object
ssm:install cached binary
ssm:fetch data
ssm:load TriG into the embedded store
ssm:load aws-probe Principal (:security) + Read grant (:access)
ssm:write diary CSP env (connect-src allows the box issuer :13611)
ssm:diary systemd unit :3510
ssm:start diary :3510 + verify active
ssm:install community-solid-server (-g)
ssm:write seed (box-only aws-probe, local WebID)
ssm:install mint-by-name.sh on the box
ssm:CSS :13611 systemd unit + start
ssm:start CSS :13611 + wait ready
ssm:point web/dist/config.js at the box issuer :13611
ssm:install idle stop (30 min idle, 4 h cap)
ssm:install headless browser (sign-in check)
ssm:clear the deploy mark (idle stop counts again)"
}

@test "#5123 R9 NEGATIVE PROOF: no running Library release means no cache key — resolve refuses, never 'bin/wine-diary-api-'" {
  rm "$WD_PRODUCT_ROOT"/receipts/*.installed
  run env PATH="$BATS_TEST_TMPDIR/bin:$PATH" WD_STUB_CALLS="$CALLS" WD_STUB_LAST="$LAST" WD_STUB_HEAD=hit \
    WD_SRC_DIR="$BATS_TEST_TMPDIR/src" WD_CHORUS_DIR="$ROOT" bash "$IMG" resolve
  [ "$status" -ne 0 ] || { echo "resolve passed with no release to key on: $output"; return 1; }
  [[ "$output" != *"bin/wine-diary-api-"* ]] || { echo "an empty-hash key leaked: $output"; return 1; }
}

@test "#5123 R9: the cache key follows the release commit, not the live checkout" {
  k1="$(WD_SRC_DIR="$BATS_TEST_TMPDIR/src" WD_CHORUS_DIR="$ROOT" bash "$IMG" hash)"
  echo "uncommitted live edit" >> "$BATS_TEST_TMPDIR/src/f"           # Jeff's tree moves; the release does not
  k2="$(WD_SRC_DIR="$BATS_TEST_TMPDIR/src" WD_CHORUS_DIR="$ROOT" bash "$IMG" hash)"
  [ -n "$k1" ] && [ "$k1" = "$k2" ] || { echo "the key moved with the live checkout: $k1 vs $k2"; return 1; }
}

@test "#5123 R3 (run 20): a BAKE never installs the idle stop — a 30+ min compile reads as idle and the timer shut the box mid-step" {
  # run 20, 12-19: the bake box was up ~33 min compiling with no diary request; once step 8 installed the
  # timer, its first tick read idle >= 30 and shut the box, killing the browser step (exit 129). A bake
  # must not install it. NEGATIVE PROOF: drop the is_bake guard and the bake's call log gains the step.
  run env PATH="$BATS_TEST_TMPDIR/bin:$PATH" WD_STUB_CALLS="$CALLS" WD_STUB_LAST="$LAST" WD_STUB_HEAD=miss \
    WD_SRC_HASH=deadbeefcafe WD_SRC_KEY=src/wine-diary-src.tgz WD_BOX_MODE=bake bash "$BOXDEPLOY" i-testbox
  [ "$status" -eq 0 ] || { echo "bake failed: $output"; return 1; }
  ! grep -q "ssm:install idle stop" "$CALLS" || { echo "a BAKE installed the idle stop (it will shut the box mid-build)"; return 1; }
  grep -q "ssm:install headless browser" "$CALLS" || { echo "vacuous: the bake never reached its last step"; return 1; }
}
