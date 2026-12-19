#!/usr/bin/env bats
# @test-type: unit — a stub curl answers for two fake copies; no network.
# @domain: tests
# @card: #5123
# @owner: wren
# Covers: platform/scripts/aws-wine-diary-parity.sh
# #5123 R9 part A (Jeff 17:37: "i need to see same behavior and data to prove all works") — the two
# live copies are compared probe by probe on data-free shape: same / drift (exit 1) / down (exit 2).
# The negative proofs: a copy at an older build (a route missing, a document gated) goes RED by name,
# and copies holding DIFFERENT data but the same behavior stay green (the probe never compares bottles).

setup() {
  P="${BATS_TEST_DIRNAME}/../../platform/scripts/aws-wine-diary-parity.sh"
  T="$BATS_TEST_TMPDIR"; mkdir -p "$T/bin" "$T/lib" "$T/aws"
  printf 'domain: "wd-bottles", name: "Bottle", segment: "bottles",\ndomain: "wd-bottles", name: "Photo", segment: "photos",\n' > "$T/model.rs"
  # a stub curl: serves <dir>/<path>.code + .body for the copy whose base url names the dir
  cat > "$T/bin/curl" <<'SH'
#!/bin/sh
out=""; url=""
while [ $# -gt 0 ]; do case "$1" in -o) out="$2"; shift 2;; -w|--max-time) shift 2;; -*) shift;; *) url="$1"; shift;; esac; done
# the copy is the dir ending in /lib or /aws; the segment after it is that copy's base (e.g. __)
dir="${url#file://}"; base="$(printf '%s' "$dir" | sed -E 's#^(.*/(lib|aws))/[^/]+.*#\1#')"
path="$(printf '%s' "$dir" | sed -E 's#^.*/(lib|aws)/[^/]+/?##')"
f="$base/$(printf '%s' "${path:-index}" | tr '/' '_')"
cat "$f.body" > "$out" 2>/dev/null || : > "$out"
printf '%s 0.10\n' "$(cat "$f.code" 2>/dev/null || echo 000)"
SH
  chmod +x "$T/bin/curl"
  export WD_CURL="$T/bin/curl"
  copy "$T/lib" "lib bottles"; copy "$T/aws" "aws bottles"
}

# a copy that behaves like the current release; $2 is its DATA (never compared)
copy() {
  local d="$1"
  echo 200 > "$d/index.code"; echo '<link href="a.js?v=ec9cda073c59">' > "$d/index.body"
  for c in bottles photos; do
    echo 401 > "$d/wd-bottles_$c.code"; echo '{"error":"no-token","detail":"Missing","instance":"'"$2"'"}' > "$d/wd-bottles_$c.body"
    echo 200 > "$d/wd-bottles_${c}_openapi.json.code"
    echo '{"paths":{"/x/'$c'":{}},"components":{"schemas":{"'$c'":{}}}}' > "$d/wd-bottles_${c}_openapi.json.body"
  done
}

run_parity() { run bash "$P" "file://$T/lib/__" "file://$T/aws/__" "$T/model.rs"; }

@test "two copies that behave alike are the same, even holding different data" {
  run_parity
  [ "$status" -eq 0 ] || { echo "$output"; return 1; }
  [ "$(printf '%s\n' "$output" | grep -c '	same$')" -eq 5 ] || { echo "$output"; return 1; }
  [[ "$output" == *"# latency"* ]] || return 1
}

@test "NEGATIVE PROOF: an older AWS build — no photos route, gated OpenAPI — is drift, named" {
  echo 404 > "$T/aws/wd-bottles_photos.code"
  echo 401 > "$T/aws/wd-bottles_bottles_openapi.json.code"; echo '{"error":"no-token"}' > "$T/aws/wd-bottles_bottles_openapi.json.body"
  run_parity
  [ "$status" -eq 1 ] || { echo "$output"; return 1; }
  [[ "$output" == *"wd-bottles/photos	401	404	drift"* ]] || { echo "$output"; return 1; }
  [[ "$output" == *"wd-bottles/bottles/openapi.json	200	401	drift"* ]] || { echo "$output"; return 1; }
}

@test "NEGATIVE PROOF: a different page build is drift" {
  echo '<link href="a.js?v=0000000old00">' > "$T/aws/index.body"
  run_parity
  [ "$status" -eq 1 ] && [[ "$output" == *"/	200	200	drift"* ]] || { echo "$output"; return 1; }
}

@test "a copy that does not answer is down (exit 2), kept apart from drift" {
  rm "$T/aws/index.code"
  run_parity
  [ "$status" -eq 2 ] && [[ "$output" == *"/	200	000	down"* ]] || { echo "$output"; return 1; }
}

@test "NEGATIVE PROOF: a model with no collections is refused, never a vacuous green" {
  : > "$T/model.rs"
  run_parity
  [ "$status" -eq 2 ] && [[ "$output" == *"no collections"* ]] || { echo "$output"; return 1; }
}

# ---- the record the operations page reads (aws-wine-diary-parity-record.sh) ----
# Covers: platform/scripts/aws-wine-diary-parity-record.sh

record_world() {
  R="$BATS_TEST_DIRNAME/../../platform/scripts/aws-wine-diary-parity-record.sh"
  REPO="$T/repo"; mkdir -p "$REPO/api/src"; cp "$T/model.rs" "$REPO/api/src/model.rs"
  git -C "$REPO" init -q; git -C "$REPO" -c user.name=t -c user.email=t@t add .; git -C "$REPO" -c user.name=t -c user.email=t@t commit -qm m
  C="$(git -C "$REPO" rev-parse HEAD)"
  PR="$T/product"; mkdir -p "$PR/receipts" "$PR/inbox" "$T/pg"; echo x > "$T/pg/i"; tar cf "$PR/inbox/1-${C:0:12}.page.tar" -C "$T/pg" .
  printf 'commit\t%s\npage\t%s\n' "$C" "$(shasum -a 256 "$PR/inbox/1-${C:0:12}.page.tar" | awk '{print $1}')" > "$PR/receipts/1-${C:0:12}.installed"
  printf 'commit\t%s\n' "$C" > "$T/aws-release"
}

@test "the record lands in the go store in the pinned schema, 0600 in a 0700 dir" {
  record_world
  run env WD_PRODUCT_ROOT="$PR" WD_SRC_DIR="$REPO" WD_GO_STORE="$T/go" WD_LIBRARY_URL="file://$T/lib/__" WD_AWS_URL="file://$T/aws/__" bash "$R" "$T/aws-release"
  [ "$status" -eq 0 ] || { echo "$output"; return 1; }
  f="$T/go/ops/wine-diary-parity.json"
  [ "$(stat -f %Lp "$f")" = 600 ] && [ "$(stat -f %Lp "$T/go/ops")" = 700 ] || return 1
  python3 -c 'import json,sys; r=json.load(open(sys.argv[1])); assert r["schema"]==1 and r["library_commit"]==sys.argv[2]==r["aws_commit"] and "same" in r["lines"] and r["at"]>0' "$f" "$C"
}

@test "NEGATIVE PROOF: a drifting AWS copy is recorded as drift and the writer exits 1" {
  record_world; echo 404 > "$T/aws/wd-bottles_photos.code"
  run env WD_PRODUCT_ROOT="$PR" WD_SRC_DIR="$REPO" WD_GO_STORE="$T/go" WD_LIBRARY_URL="file://$T/lib/__" WD_AWS_URL="file://$T/aws/__" bash "$R" "$T/aws-release"
  [ "$status" -eq 1 ] || { echo "$output"; return 1; }
  grep -q 'drift' "$T/go/ops/wine-diary-parity.json"
}

@test "NEGATIVE PROOF (Silas 17:46): a role account cannot write the record into the pipeline's go store" {
  store="$(/usr/bin/dscl . -read /Users/jeffbridwell NFSHomeDirectory 2>/dev/null | sed "s/^NFSHomeDirectory: *//")/.chorus/go"
  [ -d "$store" ] || skip "no pipeline go store on this machine"
  if [ "$(id -un)" = jeffbridwell ]; then
    # run as the pipeline: the store is its own, closed to every other account
    [ "$(stat -f %Lp "$store")" = 700 ] && [ "$(stat -f %Su "$store")" = jeffbridwell ] || return 1
  else
    run touch "$store/ops-forged-by-$(id -un)"
    [ "$status" -ne 0 ] || { rm -f "$store/ops-forged-by-$(id -un)"; echo "a role wrote into the go store"; return 1; }
  fi
}

@test "NEGATIVE PROOF (Silas 17:55): a down copy writes NO record — no fresh row from a half result" {
  record_world; rm "$T/aws/index.code"
  run env WD_PRODUCT_ROOT="$PR" WD_SRC_DIR="$REPO" WD_GO_STORE="$T/go" WD_LIBRARY_URL="file://$T/lib/__" WD_AWS_URL="file://$T/aws/__" bash "$R" "$T/aws-release"
  [ "$status" -eq 2 ] || { echo "$output"; return 1; }
  [ ! -e "$T/go/ops/wine-diary-parity.json" ] || { echo "a down check wrote a record"; cat "$T/go/ops/wine-diary-parity.json"; return 1; }
}

@test "#5133: each copy naming its OWN base in its API paths is the same, not drift" {
  echo '{"paths":{"/wine-diary/x/bottles":{}},"components":{"schemas":{"bottles":{}}}}' > "$T/lib/wd-bottles_bottles_openapi.json.body"
  echo '{"paths":{"/wine-diary-aws/x/bottles":{}},"components":{"schemas":{"bottles":{}}}}' > "$T/aws/wd-bottles_bottles_openapi.json.body"
  run bash "$P" "file://$T/lib/wine-diary" "file://$T/aws/wine-diary-aws" "$T/model.rs"
  [ "$status" -eq 0 ] || { echo "$output"; return 1; }
}

@test "#5133 NEGATIVE PROOF: an AWS document that names Library's base is drift (the link would leave the AWS copy)" {
  echo '{"paths":{"/wine-diary/x/bottles":{}},"components":{"schemas":{"bottles":{}}}}' > "$T/lib/wd-bottles_bottles_openapi.json.body"
  echo '{"paths":{"/wine-diary/x/bottles":{}},"components":{"schemas":{"bottles":{}}}}' > "$T/aws/wd-bottles_bottles_openapi.json.body"
  run bash "$P" "file://$T/lib/wine-diary" "file://$T/aws/wine-diary-aws" "$T/model.rs"
  [ "$status" -eq 1 ] && [[ "$output" == *"wd-bottles/bottles/openapi.json"*"drift"* ]] || { echo "$output"; return 1; }
}
