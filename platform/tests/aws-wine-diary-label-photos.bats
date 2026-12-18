#!/usr/bin/env bats
# @test-type: unit — a stub curl serves a fake copy; no network, no AWS.
# @domain: infra
# @card: #5123
# @owner: wren
# Covers: platform/scripts/aws-wine-diary-label-photos.sh
# #5123 R8 — every label photo on a copy loads (HTTP 200) when signed in, fetched the way the page does
# (wine-diary-bottles/photos/<fileSha256>). A missing photo is named; an empty list proves nothing.

setup() {
  S="${BATS_TEST_DIRNAME}/../../platform/scripts/aws-wine-diary-label-photos.sh"
  T="$BATS_TEST_TMPDIR"; mkdir -p "$T/bin"
  # stub curl: the token must arrive on stdin (never argv); answers from files named after the path
  cat > "$T/bin/curl" <<'SH'
#!/bin/sh
hdr="$(cat)"; out=""; w=""; url=""
case "$*" in *Bearer*) echo "TOKEN ON ARGV" >> "$STUB/argv-leak";; esac
while [ $# -gt 0 ]; do case "$1" in -o) out="$2"; shift 2;; -w) w="$2"; shift 2;; -H|--max-time) shift 2;; -*) shift;; *) url="$1"; shift;; esac; done
case "$hdr" in *"Bearer secret-token"*) ;; *) [ -n "$w" ] && echo 401; exit 0;; esac
path="${url#*example/}"; f="$STUB/$(printf '%s' "${path%%\?*}" | tr '/' '_')"
if [ -n "$w" ]; then [ -f "$f" ] && echo 200 || echo 404; [ -n "$out" ] && : > "$out"; else cat "$f.json" 2>/dev/null; fi
SH
  chmod +x "$T/bin/curl"
  export STUB="$T" WD_CURL="$T/bin/curl" WD_TOKEN="secret-token"
  echo '{"data":[{"label":"p-aaa","fileSha256":"aaa"},{"label":"p-bbb","fileSha256":"bbb"}]}' > "$T/wine-diary-bottles_labelphotos.json"
  touch "$T/wine-diary-bottles_photos_aaa" "$T/wine-diary-bottles_photos_bbb"
}

@test "R8: every label photo loads, each named ok" {
  run bash "$S" https://example/
  [ "$status" -eq 0 ] || { echo "$output"; return 1; }
  [[ "$output" == *"p-aaa	200	ok"* && "$output" == *"p-bbb	200	ok"* ]] || { echo "$output"; return 1; }
  [ ! -f "$T/argv-leak" ] || { echo "the token was on curl's argv"; return 1; }
}

@test "R8 NEGATIVE PROOF: a photo the copy cannot serve (the AWS 404) is named missing and fails" {
  rm "$T/wine-diary-bottles_photos_bbb"
  run bash "$S" https://example/
  [ "$status" -eq 1 ] && [[ "$output" == *"p-bbb	404	missing"* ]] || { echo "$output"; return 1; }
}

@test "R8 NEGATIVE PROOF: no photos to check, or an unreadable list, is never a pass" {
  echo '{"data":[]}' > "$T/wine-diary-bottles_labelphotos.json"
  run bash "$S" https://example/
  [ "$status" -eq 2 ] && [[ "$output" == *"empty check proves nothing"* ]] || { echo "$output"; return 1; }
  echo 'not json' > "$T/wine-diary-bottles_labelphotos.json"
  run bash "$S" https://example/
  [ "$status" -eq 2 ] || { echo "$output"; return 1; }
}

@test "R8 NEGATIVE PROOF: a wrong token sees no photo as loaded" {
  run env WD_TOKEN=wrong bash "$S" https://example/
  [ "$status" -ne 0 ] || { echo "$output"; return 1; }
}
