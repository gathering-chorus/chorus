#!/usr/bin/env bash
# aws-wine-diary-image.sh (#5125 AC3) — the box is BUILT ONCE per source; a run never compiles on-box.
#
# #5115 built the diary ON the box EVERY run: a ~40-min `cargo build --release` (oxigraph RocksDB). Its
# S3 binary cache was keyed on the source TARBALL ETag, which was non-deterministic and never hit, so
# every run recompiled (the #5123 run-16 timeout). AC3 makes the build a once-per-source artifact:
#   - `hash`    prints the DETERMINISTIC source content hash — the cache key (tar-independent).
#   - `resolve` returns the S3 binary for the CURRENT source on a HIT. On a MISS it AUTO-BAKES: it runs
#               box-image provision-and-bake ONCE (the compile, on a separate build machine — NOT the start
#               path), waits with progress, then re-checks and returns the binary; a failed bake fails
#               loud (never a cache state). So a source change is GREEN the first run (slower once), not
#               red-by-design. The START path still never compiles — box-deploy refuses on a miss;
#               resolve only ORCHESTRATES the build-once (#5125 AC3 auto-bake).
# No EC2/AMI, so no IAM beyond the S3 the bot already has (Wren 2026-12-17: a bootable AMI image is a
# recovery-copy follow-up, not needed for AC3 — speed comes from the built box + this S3 binary cache).
# Runs as jeffbridwell. No AI role gains EC2 rights.
set -euo pipefail

HERE="$(cd "$(dirname "$0")" && pwd)"
BUCKET="${WD_BUCKET:-wine-diary-test-backups}"
export AWS_PROFILE="${AWS_PROFILE:-wine-diary-test}" AWS_REGION="${AWS_REGION:-us-east-1}"

# the diary SOURCE trees upload-inputs stages (wine-diary repo + vendored chorus-oidc + its sparql).
SRC_DIR="${WD_SRC_DIR:-/Users/jeffbridwell/CascadeProjects/wine-diary}"
CHORUS_SRC="${WD_CHORUS_DIR:-/Users/jeffbridwell/CascadeProjects/chorus}"
OIDC="$CHORUS_SRC/platform/services/chorus-oidc"
SPARQL="$CHORUS_SRC/platform/api/src/sparql"

# Deterministic content hash of the source: per-file (root-relative path + sha256), sorted, hashed.
# Independent of tar/gzip timestamps and file ordering — the nondeterminism that broke the old cache.
# Identical source -> identical hash -> the prebuilt binary resolves (a hit); changed source -> new hash
# -> a miss, which resolve auto-bakes once (build + cache) before returning the fresh binary.
src_hash() {
  # a caller that already computed the hash passes WD_SRC_HASH, so a single run hashes ONCE.
  [ -n "${WD_SRC_HASH:-}" ] && { echo "$WD_SRC_HASH"; return 0; }
  local d
  for d in "$SRC_DIR" "$OIDC" "$SPARQL"; do
    [ -d "$d" ] || { echo "src_hash: missing source dir $d" >&2; return 1; }
  done
  # EXCLUDE build/vendor dirs at ANY depth, not just top-level: wine-diary's Rust target is nested at
  # api/target and node_modules at web/node_modules — the old `./target/*` / `./node_modules/*` excludes
  # missed them, so src_hash hashed the build output: ~60s AND non-deterministic (the key kept moving).
  # ALSO exclude web/dist: it is the FRONTEND build artifact, now rebuilt from web/src on every upload
  # (upload-inputs) and served at runtime from disk (not compiled into the binary). Hashing it would
  # churn the key on every build (stamp.mjs stamps a timestamp) and force a needless ~40-min rebake.
  # #5123 R9 — the diary part is the git TREE of the commit Library RUNS (aws-wine-diary-release.sh), the
  # exact source upload-inputs now archives for the box. It used to hash Jeff's live checkout, so the
  # cached binary could belong to a tree the box was never given. A git tree id is a content hash.
  local commit tree
  commit="$(bash "$HERE/aws-wine-diary-release.sh" | awk -F'\t' '$1=="commit"{print $2}')"
  [ -n "$commit" ] || { echo "src_hash: no running Library release to key the binary on" >&2; return 1; }
  tree="$(git -C "$SRC_DIR" rev-parse "$commit^{tree}" 2>/dev/null)" || { echo "src_hash: Library's commit $commit is not in $SRC_DIR" >&2; return 1; }
  # #5153 AC4: the chorus part is the git TREE of each vendored dir at chorus HEAD (committed, tracked
  # files only), the exact content upload-inputs archives for the box. A walk of the working folder
  # hashed whatever lay there: the 03:22 coverage run left an untracked llvm-cov-summary.json in
  # chorus-oidc, the key moved, and the next Start refused for a build no one needed (12-22 07:21).
  local oidc_tree sparql_tree
  oidc_tree="$(git -C "$CHORUS_SRC" rev-parse "HEAD:platform/services/chorus-oidc" 2>/dev/null)" \
    && sparql_tree="$(git -C "$CHORUS_SRC" rev-parse "HEAD:platform/api/src/sparql" 2>/dev/null)" \
    || { echo "src_hash: chorus-oidc or its sparql is not committed at $CHORUS_SRC HEAD" >&2; return 1; }
  # #5153 AC3: the sign-in gate and its pages the box runs, from shared-security HEAD (upload-inputs
  # archives the same), so a gate change moves the key and the box gets the new gate on its next Start.
  local sec="${WD_SECURITY_DIR:-/Users/jeffbridwell/CascadeProjects/shared-security}" gate_blob pages_tree
  gate_blob="$(git -C "$sec" rev-parse "HEAD:bin/gate.js" 2>/dev/null)" \
    && pages_tree="$(git -C "$sec" rev-parse "HEAD:pages" 2>/dev/null)" \
    || { echo "src_hash: the sign-in gate is not committed at $sec HEAD" >&2; return 1; }
  printf 'wine-diary tree %s\nchorus-oidc tree %s\nsparql tree %s\ngate %s\ngate pages %s\n' \
    "$tree" "$oidc_tree" "$sparql_tree" "$gate_blob" "$pages_tree" | shasum -a 256 | awk '{print $1}'
}

# the S3 key box-deploy caches the built binary under (same hash) — this is the "built once" artifact.
# A key that cannot be computed is an error, never `bin/wine-diary-api-` with an empty hash (#5123).
binkey() { local h; h="$(src_hash)" && [ -n "$h" ] || return 1; echo "bin/wine-diary-api-$h"; }

cmd="${1:-}"
case "$cmd" in
  hash)
    src_hash
    ;;
  resolve)
    # The prebuilt binary for the CURRENT source must exist in S3. On a HIT, return it. On a MISS,
    # TRIGGER the one-time bake (#5125 AC3 auto-bake): run box-image provision-and-bake — the
    # compile, on a separate build machine (#5149), which is NOT the start path — wait for it with progress on stderr, then
    # re-check. This closes the gap where a source change left no binary and the run red by design: a
    # miss now builds-once instead of refusing, so the first run per source is green (just slower).
    # The START path itself still never compiles — box-deploy refuses on a miss; resolve only ORCHESTRATES
    # the build-once. src_hash is computed ONCE here and passed to the bake so both key identically.
    key="$(binkey)"
    if aws s3api head-object --bucket "$BUCKET" --key "$key" >/dev/null 2>&1; then
      echo "s3://$BUCKET/$key"
      exit 0
    fi
    hash="$(src_hash)"
    echo "resolve: no prebuilt binary (s3://$BUCKET/$key) — baking ONCE for this source now (on a separate build machine, out of the start path). Progress:" >&2
    if [ -n "${WD_BAKE_CMD:-}" ]; then
      WD_SRC_HASH="$hash" bash -c "$WD_BAKE_CMD" >&2 || {
        echo "resolve: BAKE FAILED for this source (s3://$BUCKET/$key) — the binary was not built. This is a build failure, not a cache state; fix it and rerun." >&2
        exit 1
      }
    else
      WD_SRC_HASH="$hash" bash "$HERE/aws-wine-diary-box-image.sh" provision-and-bake >&2 || {
        echo "resolve: BAKE FAILED for this source (s3://$BUCKET/$key) — the binary was not built. This is a build failure, not a cache state; fix it and rerun." >&2
        exit 1
      }
    fi
    # Re-check: the bake MUST have produced the binary. If it did not, fail loud — never a vacuous pass.
    if aws s3api head-object --bucket "$BUCKET" --key "$key" >/dev/null 2>&1; then
      echo "s3://$BUCKET/$key"
      exit 0
    fi
    echo "resolve: bake completed but no binary at s3://$BUCKET/$key — refusing (the start path never compiles)." >&2
    exit 1
    ;;
  *)
    echo "usage: $(basename "$0") hash | resolve"
    exit 2
    ;;
esac
