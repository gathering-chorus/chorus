#!/usr/bin/env bash
# aws-wine-diary-image.sh (#5125 AC3) — the box is BUILT ONCE per source; a run never compiles on-box.
#
# #5115 built the diary ON the box EVERY run: a ~40-min `cargo build --release` (oxigraph RocksDB). Its
# S3 binary cache was keyed on the source TARBALL ETag, which was non-deterministic and never hit, so
# every run recompiled (the #5123 run-16 timeout). AC3 makes the build a once-per-source artifact:
#   - `hash`    prints the DETERMINISTIC source content hash — the cache key (tar-independent).
#   - `resolve` REFUSES (exit 1) unless the prebuilt binary for the CURRENT source exists in S3; it never
#               falls back to compiling (the AC3 NEGATIVE PROOF). The binary is produced ONCE, OUTSIDE
#               the cicd per-unit cap, by the wine-diary-box-image DAG (box-deploy bake mode caches it).
# No EC2/AMI, so no IAM beyond the S3 the bot already has (Wren 2026-12-17: a bootable AMI image is a
# recovery-copy follow-up, not needed for AC3 — speed comes from the built box + this S3 binary cache).
# Runs as jeffbridwell. No AI role gains EC2 rights.
set -euo pipefail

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
# -> resolve refuses until the DAG builds + caches a fresh binary.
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
  {
    ( cd "$SRC_DIR" && find . -type f -not -path '*/.git/*' -not -path '*/target/*' -not -path '*/node_modules/*' -print0 | LC_ALL=C sort -z | xargs -0 shasum -a 256 )
    ( cd "$OIDC"    && find . -type f -not -path '*/.git/*' -not -path '*/target/*' -not -path '*/node_modules/*' -print0 | LC_ALL=C sort -z | xargs -0 shasum -a 256 )
    ( cd "$SPARQL"  && find . -type f -not -path '*/.git/*' -print0 | LC_ALL=C sort -z | xargs -0 shasum -a 256 )
  } | shasum -a 256 | awk '{print $1}'
}

# the S3 key box-deploy caches the built binary under (same hash) — this is the "built once" artifact.
binkey() { echo "bin/wine-diary-api-$(src_hash)"; }

cmd="${1:-}"
case "$cmd" in
  hash)
    src_hash
    ;;
  resolve)
    # the prebuilt binary for the CURRENT source must exist in S3, else REFUSE (never compile on-box).
    key="$(binkey)"
    if aws s3api head-object --bucket "$BUCKET" --key "$key" >/dev/null 2>&1; then
      echo "s3://$BUCKET/$key"
    else
      echo "REFUSED: no prebuilt binary for the current source (s3://$BUCKET/$key) — the box is built once per source and never compiles on-box. The wine-diary-box-image DAG must build it first." >&2
      exit 1
    fi
    ;;
  *)
    echo "usage: $(basename "$0") hash | resolve"
    exit 2
    ;;
esac
