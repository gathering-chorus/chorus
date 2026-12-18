#!/usr/bin/env bash
# aws-wine-diary-release.sh (#5123 R9) — the release Library is RUNNING, for the AWS copy to build.
# Jeff 17:32: "the behavior on mac and linux must be functionally the same." So the AWS box builds the
# commit Library runs and serves the page Library serves, read from the product installer's own record:
#   <root>/receipts/<id>.installed   written by product-installer (as the product account) ONLY after
#                                    a successful swap + health check; a failed one is <id>.refused and
#                                    the previous .installed stays the running release
#   <root>/inbox/<id>.page.tar       the built web/dist that release installed (its sha256 is in the receipt)
# Prints key<TAB>value lines: id, commit, cdhash, page, page_tar. Exits non-zero, naming why, when no
# installed release is readable or its page does not match the digest the installer recorded.
set -uo pipefail
ROOT="${WD_PRODUCT_ROOT:-/Users/wine-diary}"
fail(){ echo "release: FAIL $*" >&2; exit 1; }
[ -d "$ROOT/receipts" ] || fail "no receipts dir $ROOT/receipts (is the product installed?)"
# ids are <epoch-ms>-<commit12>: the newest by id is the newest install
rec="$(ls -1 "$ROOT/receipts" 2>/dev/null | grep -E '^[0-9]+-[0-9a-f]+\.installed$' | sort -t- -k1,1n | tail -1)"
[ -n "$rec" ] || fail "no installed receipt in $ROOT/receipts"
id="${rec%.installed}"
field(){ awk -F'\t' -v k="$1" '$1==k{print $2}' "$ROOT/receipts/$rec"; }
commit="$(field commit)"; cdhash="$(field cdhash)"; page="$(field page)"
printf '%s' "$commit" | grep -qE '^[0-9a-f]{40}$' || fail "receipt $rec names no full commit ('$commit')"
[ -n "$page" ] || fail "receipt $rec names no page digest (the release shipped no web/dist)"
page_tar="$ROOT/inbox/$id.page.tar"
[ -f "$page_tar" ] || fail "the page of release $id is gone from $ROOT/inbox"
got="$(shasum -a 256 "$page_tar" | awk '{print $1}')"
[ "$got" = "$page" ] || fail "page $page_tar is $got, but the installer recorded $page"
printf 'id\t%s\ncommit\t%s\ncdhash\t%s\npage\t%s\npage_tar\t%s\n' "$id" "$commit" "$cdhash" "$page" "$page_tar"
