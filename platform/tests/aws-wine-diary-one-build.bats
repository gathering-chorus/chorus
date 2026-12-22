#!/usr/bin/env bats
# @test-type: integration — a fake product root (receipts + inbox), a real git repo, a stub aws CLI; no AWS.
# @domain: tests
# @card: #5123
# @owner: wren
# Covers: platform/scripts/aws-wine-diary-release.sh
# Covers: platform/scripts/aws-wine-diary-upload-inputs.sh
# #5123 R9 (Jeff 17:32: "the behavior on mac and linux must be functionally the same") — the AWS box
# builds the commit Library RUNS and serves the page Library serves, read from the product installer's
# own receipts; never Jeff's live checkout. Each refusal below is a negative proof.

setup() {
  ROOT="${BATS_TEST_DIRNAME}/../.."
  REL="$ROOT/platform/scripts/aws-wine-diary-release.sh"
  UP="$ROOT/platform/scripts/aws-wine-diary-upload-inputs.sh"
  T="$BATS_TEST_TMPDIR"
  # the diary repo: two commits; Library runs the FIRST
  REPO="$T/wine-diary"; mkdir -p "$REPO"
  g(){ git -C "$REPO" -c user.name=t -c user.email=t@t "$@" >/dev/null; }
  g init -q; echo "v1" > "$REPO/api.rs"; g add .; g commit -qm one
  RUNNING="$(git -C "$REPO" rev-parse HEAD)"
  echo "v2" > "$REPO/api.rs"; g commit -qam two
  echo "dirty, never committed" > "$REPO/scratch.rs"           # Jeff's live tree has more than any commit
  # the product root: an installed release of RUNNING with its page, and a NEWER refused one
  P="$T/product"; mkdir -p "$P/receipts" "$P/inbox" "$T/page"
  echo "<h1>Add a bottle</h1>" > "$T/page/index.html"; tar cf "$P/inbox/100-${RUNNING:0:12}.page.tar" -C "$T/page" .
  sha="$(shasum -a 256 "$P/inbox/100-${RUNNING:0:12}.page.tar" | awk '{print $1}')"
  printf 'cdhash\tabc\nbinary\twine-diary-api\ncommit\t%s\ncard\t1\npage\t%s\n' "$RUNNING" "$sha" > "$P/receipts/100-${RUNNING:0:12}.installed"
  printf 'cdhash\tdef\ncommit\t%s\npage\tzz\n' "$(git -C "$REPO" rev-parse HEAD)" > "$P/receipts/200-ffffffffffff.refused"
  export WD_PRODUCT_ROOT="$P"
}

@test "R9: the release read is the newest INSTALLED one (a newer refused one is not running)" {
  run bash "$REL"
  [ "$status" -eq 0 ] || { echo "$output"; return 1; }
  [[ "$output" == *"commit	$RUNNING"* ]] || { echo "$output"; return 1; }
}

@test "R9 NEGATIVE PROOF: a page that does not match the installer's digest is refused" {
  echo tampered >> "$T/page/index.html"; tar cf "$P/inbox/100-${RUNNING:0:12}.page.tar" -C "$T/page" .
  run bash "$REL"
  [ "$status" -ne 0 ] && [[ "$output" == *"but the installer recorded"* ]] || { echo "$output"; return 1; }
}

@test "R9 NEGATIVE PROOF: no installed receipt, or one with no full commit, is refused" {
  rm "$P/receipts/"*.installed
  run bash "$REL"; [ "$status" -ne 0 ] && [[ "$output" == *"no installed receipt"* ]] || { echo "$output"; return 1; }
  printf 'commit\tabc\npage\tx\n' > "$P/receipts/100-abc.installed"
  run bash "$REL"; [ "$status" -ne 0 ] && [[ "$output" == *"no full commit"* ]] || { echo "$output"; return 1; }
}

@test "R9: the uploaded source is Library's running commit + its page, never the live checkout" {
  # stub aws: keep what would be uploaded; chorus-oidc + sparql dirs the vendor step needs
  mkdir -p "$T/bin" "$T/up" "$T/chorus/platform/services/chorus-oidc" "$T/chorus/platform/api/src/sparql" "$T/bk"
  printf '#!/bin/sh\n[ "$1 $2" = "s3 cp" ] && cp "$3" "%s/$(basename "$4")"\nexit 0\n' "$T/up" > "$T/bin/aws"; chmod +x "$T/bin/aws"
  touch "$T/bk/wine-diary_1.trig" "$T/bk/wine-diary-bytes_1.tar.gz"
  # #5153 AC4: chorus-oidc, its sparql and the sign-in gate are vendored from COMMITTED trees (git archive
  # HEAD), so the fixtures are repos with a commit; an untracked file is never shipped
  echo 'fn x(){}' > "$T/chorus/platform/services/chorus-oidc/lib.rs"; echo q > "$T/chorus/platform/api/src/sparql/q.rq"
  git -C "$T/chorus" init -q && git -C "$T/chorus" add -A && git -C "$T/chorus" -c user.name=t -c user.email=t@t commit -qm c
  echo stray > "$T/chorus/platform/services/chorus-oidc/llvm-cov-summary.json"
  mkdir -p "$T/sec/bin" "$T/sec/pages"; echo '// gate' > "$T/sec/bin/gate.js"; echo '<p>login</p>' > "$T/sec/pages/login.html"
  git -C "$T/sec" init -q && git -C "$T/sec" add -A && git -C "$T/sec" -c user.name=t -c user.email=t@t commit -qm g
  run env PATH="$T/bin:$PATH" WD_SRC_DIR="$REPO" WD_CHORUS_DIR="$T/chorus" WD_SECURITY_DIR="$T/sec" WD_BACKUP_DIR="$T/bk" bash "$UP"
  [ "$status" -eq 0 ] || { echo "$output"; return 1; }
  mkdir "$T/x"; tar xzf "$T/up/wine-diary-src.tgz" -C "$T/x"
  [ "$(cat "$T/x/api.rs")" = "v1" ] || { echo "built from the wrong commit: $(cat "$T/x/api.rs")"; return 1; }
  [ ! -e "$T/x/scratch.rs" ] || { echo "the live checkout leaked into the box source"; return 1; }
  grep -q "Add a bottle" "$T/x/web/dist/index.html" || return 1
  grep -q "commit	$RUNNING" "$T/x/RELEASE" || return 1
  [ -f "$T/x/_vendor/shared-security/bin/gate.js" ] || { echo "the sign-in gate was not shipped"; return 1; }
  [ ! -e "$T/x/_vendor/chorus/platform/services/chorus-oidc/llvm-cov-summary.json" ] || { echo "an untracked chorus file was shipped to the box"; return 1; }
}
