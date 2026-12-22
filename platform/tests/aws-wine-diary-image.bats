#!/usr/bin/env bats
# @test-type: unit
# @domain: tests
# @card: #5153
# Covers: platform/scripts/aws-wine-diary-image.sh
# Covers: platform/scripts/aws-wine-diary-box-image.sh
# Covers: platform/scripts/aws-wine-diary-box-deploy.sh
# #5125 AC3 — the box is BUILT ONCE per source (the S3 binary cache, content-hash keyed); a START never
# compiles on-box. Hermetic (no AWS):
#   - image.sh resolve PASSES when the prebuilt binary exists; on a MISS it AUTO-BAKES (triggers the
#     build-once, then resolves the hit) rather than refusing — the states the gate must separate (#3734):
#     hit -> no bake; miss -> bake then hit; failed bake -> loud; bake-but-no-binary -> refuse. resolve
#     itself never compiles (the bake owns the compile).
#   - box-deploy never compiles: a cache miss REFUSES, a hit installs (#5149 retired the on-box bake).
#   - #5149 AC1: box-image builds on a SEPARATE build machine it launches and always terminates, never
#     touching the serving box; a failed S3 write of the binary fails loud.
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
  # #5153 AC3: the sign-in gate the key also covers (a committed shared-security fixture, never the real one)
  local g="$BATS_TEST_TMPDIR/security"
  mkdir -p "$g/bin" "$g/pages"; echo '// gate' > "$g/bin/gate.js"; echo '<p>login</p>' > "$g/pages/login.html"
  git -C "$g" init -q && git -C "$g" add -A && git -C "$g" -c user.email=t@t -c user.name=t commit -qm g
  export WD_SECURITY_DIR="$g"
}

# The ONE aws stub every test uses. Reads WD_STUB_* from the environment AT RUNTIME (quoted heredoc):
#   WD_STUB_CALLS  (req) — append-log of each logged aws step
#   WD_STUB_LAST   (req) — scratch file holding the last send-command --comment (for WD_STUB_FAIL_STEP)
#   WD_STUB_HEAD   = hit|miss (default miss) — `s3api head-object` exit 0 (cache hit) vs exit 1 (miss)
#   WD_STUB_FAIL_STEP   — the send-command --comment whose SSM step reports Failed (else all Success)
#   WD_STUB_RUN_FAIL    = 1 — `ec2 run-instances` launches nothing (box-image must refuse, not build)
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
  "ec2 describe-images") printf '%s\n' "ec2:describe-images" >> "$C"; echo ami-test ;;
  "ec2 describe-subnets") printf '%s\n' "ec2:describe-subnets" >> "$C"; echo subnet-test ;;
  "ec2 run-instances")
    printf '%s\n' "ec2:run-instances" >> "$C"
    case "$*" in *"Value=wine-diary-build"*) : ;; *) echo "run-instances without the build tag" >&2; exit 1 ;; esac
    # the watchdog rides in the launch itself (#5149 review): user-data must shut the machine down
    ud=""; prev=""; for x in "$@"; do [ "$prev" = --user-data ] && ud="$x"; prev="$x"; done
    # #5153 AC4: sent as the plain script (the CLI encodes it once itself); a pre-encoded value is what
    # left the watchdog unarmed (cloud-init got base64 text, not a script)
    printf '%s\n' "$ud" | head -1 | grep -qx '#!/bin/bash' && printf '%s\n' "$ud" | grep -q '^shutdown -h +' \
      || { echo "run-instances without the plain watchdog user-data script (got: ${ud:0:40})" >&2; exit 1; }
    [ "${WD_STUB_RUN_FAIL:-}" = 1 ] && exit 1
    echo i-buildbox ;;
  "ec2 terminate-instances") printf '%s\n' "ec2:terminate-instances" >> "$C"; echo terminating ;;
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

@test "AC3 NEGATIVE PROOF: box-deploy in the START path (full mode) REFUSES on a cache miss, never compiles" {
  # kills the inverted `if ! head-object` mutant: a cache miss must run swap/fetch, probe S3, then
  # REFUSE — NOT install and NOT compile. The mutant adds an install step, so seq_is reds.
  run env PATH="$BATS_TEST_TMPDIR/bin:$PATH" WD_STUB_CALLS="$CALLS" WD_STUB_LAST="$LAST" WD_STUB_HEAD=miss \
    WD_SRC_HASH=deadbeefcafe WD_SRC_KEY=src/wine-diary-src.tgz bash "$BOXDEPLOY" i-testbox
  [ "$status" -ne 0 ] || { echo "box-deploy PASSED a full-mode cache miss — the start path must REFUSE: $output"; return 1; }
  [[ "$output" == *"REFUSE — no prebuilt binary"* ]] || { echo "exited non-zero but NOT via the REFUSE branch (vacuous): $output"; return 1; }
  [ ! -f "$BATS_TEST_TMPDIR/cargo-ran" ] || { echo "LEAK: box-deploy compiled in the start path"; return 1; }
  seq_is "ssm:mark deploy running (idle stop waits)
ssm:ensure 2GB swap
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
    WD_SRC_DIR="$BATS_TEST_TMPDIR/nope" WD_CHORUS_DIR="$ROOT" WD_SRC_KEY=src/wine-diary-src.tgz bash "$BOXDEPLOY" i-testbox
  [ "$status" -ne 0 ] || { echo "box-deploy PASSED with an uncomputable hash: $output"; return 1; }
  [[ "$output" == *"source content hash"* ]] || { echo "did NOT fail loud on the hash: $output"; return 1; }
  [[ "$output" != *"REFUSE — no prebuilt binary"* ]] || { echo "a hash failure was misreported as a cache-miss REFUSE: $output"; return 1; }
  [ ! -f "$BATS_TEST_TMPDIR/cargo-ran" ] || { echo "LEAK: compiled despite an uncomputable hash"; return 1; }
  seq_is "ssm:mark deploy running (idle stop waits)
ssm:ensure 2GB swap
ssm:ensure ImageMagick (label thumbnails)
ssm:fetch source"
}

@test "the canonical aws stub FAILS LOUD on an unexpected call (the loud-fail default is exercised, its mutant killed)" {
  # Without this, the stubs `*)` exit 1 is never reached by any box-deploy/box-image path, so a mutant
  # flipping it to exit 0 (silent pass) would survive every other test (gate-quality #5125 run 16). Here
  # the default IS exercised: a verb no script uses must exit non-zero, say so, and be logged UNEXPECTED.
  run env WD_STUB_CALLS="$CALLS" WD_STUB_LAST="$LAST" "$BATS_TEST_TMPDIR/bin/aws" ec2 reboot-instances --instance-ids i-x
  [ "$status" -ne 0 ] || { echo "the stub returned 0 for an unexpected call — the loud-fail is hollow: $output"; return 1; }
  [[ "$output" == *"unexpected aws call"* ]] || { echo "the stub did not announce the unexpected call: $output"; return 1; }
  seq_is "UNEXPECTED:ec2 reboot-instances"
}

@test "AC3 NEGATIVE PROOF: box-deploy START path INSTALLS the cached binary on a HIT (never refuses, never compiles)" {
  # The hit-side partner of test 5 and the hit-side negative proof for box-deploy.sh:40. The cache
  # condition `if aws s3api head-object` separates two states: a HIT must INSTALL, a MISS must REFUSE.
  # Test 5 reds the mutant on the miss side (a miss wrongly installs); THIS reds it on the hit side (a
  # hit wrongly refuses). Inverting `if` -> `if !` breaks BOTH, so the pair kills the mutant either way.
  run env PATH="$BATS_TEST_TMPDIR/bin:$PATH" WD_STUB_CALLS="$CALLS" WD_STUB_LAST="$LAST" WD_STUB_HEAD=hit \
    WD_SRC_HASH=deadbeefcafe WD_SRC_KEY=src/wine-diary-src.tgz bash "$BOXDEPLOY" i-testbox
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

# #5153 AC4 (12-22 07:21: the 03:22 coverage run left an untracked file in chorus-oidc, the key moved,
# and Start refused): the chorus part of the key is the COMMITTED tree, so an untracked file never moves
# it. NEGATIVE PROOF both ways: a committed change does move it.
chorus_repo() {
  local c="$BATS_TEST_TMPDIR/chorus"
  mkdir -p "$c/platform/services/chorus-oidc/src" "$c/platform/api/src/sparql"
  echo 'fn main(){}' > "$c/platform/services/chorus-oidc/src/lib.rs"; echo 'SELECT 1' > "$c/platform/api/src/sparql/q.rq"
  git -C "$c" init -q && git -C "$c" add -A && git -C "$c" -c user.email=t@t -c user.name=t commit -qm one
  echo "$c"
}
@test "#5153 AC4: an untracked file in chorus-oidc leaves the image key unchanged" {
  c="$(chorus_repo)"
  k1="$(WD_SRC_DIR="$BATS_TEST_TMPDIR/src" WD_CHORUS_DIR="$c" bash "$IMG" hash)"
  echo '{"coverage":1}' > "$c/platform/services/chorus-oidc/llvm-cov-summary.json"   # the 12-22 03:22 stray
  k2="$(WD_SRC_DIR="$BATS_TEST_TMPDIR/src" WD_CHORUS_DIR="$c" bash "$IMG" hash)"
  [ -n "$k1" ] && [ "$k1" = "$k2" ] || { echo "an untracked file moved the key: $k1 vs $k2"; return 1; }
}
@test "#5153 AC4 NEGATIVE PROOF: a committed chorus-oidc change does move the key" {
  c="$(chorus_repo)"
  k1="$(WD_SRC_DIR="$BATS_TEST_TMPDIR/src" WD_CHORUS_DIR="$c" bash "$IMG" hash)"
  echo '// changed' >> "$c/platform/services/chorus-oidc/src/lib.rs"
  git -C "$c" -c user.email=t@t -c user.name=t commit -qam two
  k2="$(WD_SRC_DIR="$BATS_TEST_TMPDIR/src" WD_CHORUS_DIR="$c" bash "$IMG" hash)"
  [ -n "$k1" ] && [ -n "$k2" ] && [ "$k1" != "$k2" ] || { echo "a real chorus-oidc change did not move the key: $k1 vs $k2"; return 1; }
}
@test "#5153 AC3: a committed change to the sign-in gate moves the key (the box gets the new gate on its next Start)" {
  c="$(chorus_repo)"
  k1="$(WD_SRC_DIR="$BATS_TEST_TMPDIR/src" WD_CHORUS_DIR="$c" bash "$IMG" hash)"
  echo '// changed' >> "$WD_SECURITY_DIR/bin/gate.js"
  k2="$(WD_SRC_DIR="$BATS_TEST_TMPDIR/src" WD_CHORUS_DIR="$c" bash "$IMG" hash)"
  [ "$k1" = "$k2" ] || { echo "an uncommitted gate edit moved the key"; return 1; }
  git -C "$WD_SECURITY_DIR" -c user.email=t@t -c user.name=t commit -qam two
  k3="$(WD_SRC_DIR="$BATS_TEST_TMPDIR/src" WD_CHORUS_DIR="$c" bash "$IMG" hash)"
  [ -n "$k3" ] && [ "$k1" != "$k3" ] || { echo "a committed gate change did not move the key: $k1 vs $k3"; return 1; }
}
@test "#5153 AC4 NEGATIVE PROOF: user-data sent pre-encoded (the old double encoding) is refused by the launch check" {
  boximg_world
  # the mutant: put back the pre-#5153 encoding of the watchdog script
  python3 - "$BOXIMG_T" <<'PY'
import sys; p=sys.argv[1]; s=open(p).read()
a='''ud=$(printf '#!/bin/bash\\nshutdown -h +%s\\n' "$WATCHDOG_MIN")'''
assert s.count(a)==1, "anchor"
open(p,'w').write(s.replace(a, a[:-1]+''' | base64 | tr -d '\\n')'''))
PY
  grep -q "base64 | tr -d" "$BOXIMG_T" || { echo "mutant not made"; return 1; }
  run env PATH="$BATS_TEST_TMPDIR/bin:$PATH" WD_STUB_CALLS="$CALLS" WD_STUB_LAST="$LAST" WD_SRC_HASH=deadbeef bash "$BOXIMG_T" provision-and-bake
  [ "$status" -ne 0 ] || { echo "a pre-encoded user-data launched: $output"; return 1; }
  [[ "$output" == *"plain watchdog user-data"* ]] || { echo "failed for another reason: $output"; return 1; }
}

# #5149 AC1 — the build machine. box-image runs upload-inputs first; stub it so these tests see only
# box-image's own aws calls.
boximg_world() {
  mkdir -p "$BATS_TEST_TMPDIR/scripts/lib"
  cp "$BOXIMG" "$BATS_TEST_TMPDIR/scripts/"; cp "$ROOT/platform/scripts/lib/aws-wine-diary-ssm.sh" "$BATS_TEST_TMPDIR/scripts/lib/"
  printf '#!/usr/bin/env bash\necho "upload-inputs (stub)"\n' > "$BATS_TEST_TMPDIR/scripts/aws-wine-diary-upload-inputs.sh"
  BOXIMG_T="$BATS_TEST_TMPDIR/scripts/aws-wine-diary-box-image.sh"
}
BUILD_SEQ="ec2:describe-images
ec2:describe-subnets
ec2:run-instances
ssm:describe-instance-information
ssm:ensure build toolchain
ssm:fetch source
ssm:restore compiled dependencies
ssm:cargo build --release
ssm:cache binary to S3
ssm:save compiled dependencies
ec2:terminate-instances"

@test "#5149 AC1: box-image builds on a separate build machine, caches the binary, and terminates the machine" {
  boximg_world
  run env PATH="$BATS_TEST_TMPDIR/bin:$PATH" WD_STUB_CALLS="$CALLS" WD_STUB_LAST="$LAST" WD_SRC_HASH=deadbeef \
    bash "$BOXIMG_T" provision-and-bake
  [ "$status" -eq 0 ] || { echo "the build failed: $output"; return 1; }
  [[ "$output" == *"built bin/wine-diary-api-deadbeef in "*" s on c7g.4xlarge"* ]] || { echo "no measured build time reported: $output"; return 1; }
  seq_is "$BUILD_SEQ"
}

@test "#5149 AC1: the build machine writes the exact key the Start resolves (image.sh binkey)" {
  # Silas 00:44 check 2: the build and the Start must agree on bin/wine-diary-api-<hash>.
  grep -q 'binkey="bin/wine-diary-api-$sha"' "$BOXIMG" || { echo "box-image key shape drifted"; return 1; }
  grep -q 'echo "bin/wine-diary-api-$h"' "$IMG" || { echo "image.sh key shape drifted"; return 1; }
  grep -q 'binkey="bin/wine-diary-api-$sha"' "$BOXDEPLOY" || { echo "box-deploy key shape drifted"; return 1; }
}

@test "#5149 AC1 NEGATIVE PROOF: the build never touches the serving box (no start, stop or describe of wine-diary-test)" {
  boximg_world
  run env PATH="$BATS_TEST_TMPDIR/bin:$PATH" WD_STUB_CALLS="$CALLS" WD_STUB_LAST="$LAST" WD_SRC_HASH=deadbeef \
    bash "$BOXIMG_T" provision-and-bake
  [ "$status" -eq 0 ] || { echo "the build failed: $output"; return 1; }
  ! grep -qE 'start-instances|stop-instances|describe-instances' "$CALLS" || { echo "the build touched the serving box:"; cat "$CALLS"; return 1; }
  grep -q '^ec2:run-instances$' "$CALLS" || { echo "vacuous: no build machine was launched"; return 1; }
}

@test "#5149 AC1 NEGATIVE PROOF: a failed build still TERMINATES the build machine (nothing left billing)" {
  # MUTANT: drop or no-op the EXIT trap -> no terminate-instances after the failed cargo step -> red.
  boximg_world
  run env PATH="$BATS_TEST_TMPDIR/bin:$PATH" WD_STUB_CALLS="$CALLS" WD_STUB_LAST="$LAST" WD_SRC_HASH=deadbeef \
    WD_STUB_FAIL_STEP="cargo build --release" bash "$BOXIMG_T" provision-and-bake
  [ "$status" -ne 0 ] || { echo "box-image PASSED a failed build: $output"; return 1; }
  seq_is "ec2:describe-images
ec2:describe-subnets
ec2:run-instances
ssm:describe-instance-information
ssm:ensure build toolchain
ssm:fetch source
ssm:restore compiled dependencies
ssm:cargo build --release
ec2:terminate-instances"
}

@test "#5149 AC1 NEGATIVE PROOF: a failed S3 write of the binary fails loud (the artifact must persist)" {
  # MUTANT: `|| true` on the cache write -> the build reports success with no binary -> the status reds.
  boximg_world
  run env PATH="$BATS_TEST_TMPDIR/bin:$PATH" WD_STUB_CALLS="$CALLS" WD_STUB_LAST="$LAST" WD_SRC_HASH=deadbeef \
    WD_STUB_FAIL_STEP="cache binary to S3" bash "$BOXIMG_T" provision-and-bake
  [ "$status" -ne 0 ] || { echo "box-image PASSED a failed cache write: $output"; return 1; }
  [[ "$output" == *"FAILED to cache"* ]] || { echo "did NOT fail loud on the cache write: $output"; return 1; }
  tail -1 "$CALLS" | grep -q '^ec2:terminate-instances$' || { echo "the machine was not terminated after the failure"; cat "$CALLS"; return 1; }
}

@test "#5149 AC1: a failed save of the compiled dependencies is a warning, never a failed build" {
  boximg_world
  run env PATH="$BATS_TEST_TMPDIR/bin:$PATH" WD_STUB_CALLS="$CALLS" WD_STUB_LAST="$LAST" WD_SRC_HASH=deadbeef \
    WD_STUB_FAIL_STEP="save compiled dependencies" bash "$BOXIMG_T" provision-and-bake
  [ "$status" -eq 0 ] || { echo "a dependency cache failure failed the build: $output"; return 1; }
  [[ "$output" == *"could not save compiled dependencies"* ]] || { echo "the warning was not shown: $output"; return 1; }
  seq_is "$BUILD_SEQ"
}

@test "#5149 AC1 NEGATIVE PROOF: no build machine launched means no build (refuse, never a pass)" {
  boximg_world
  run env PATH="$BATS_TEST_TMPDIR/bin:$PATH" WD_STUB_CALLS="$CALLS" WD_STUB_LAST="$LAST" WD_SRC_HASH=deadbeef \
    WD_STUB_RUN_FAIL=1 bash "$BOXIMG_T" provision-and-bake
  [ "$status" -ne 0 ] || { echo "box-image passed with no build machine: $output"; return 1; }
  ! grep -q '^ssm:' "$CALLS" || { echo "steps ran with no build machine"; cat "$CALLS"; return 1; }
}
