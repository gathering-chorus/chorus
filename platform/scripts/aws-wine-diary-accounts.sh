#!/usr/bin/env bash
# aws-wine-diary-accounts.sh {pack <css-dir> <out.tgz> | load <in.tgz> <css-data-dir> <home-issuer> <box-issuer>}
# #5147 (Jeff 12-21: "the point here is we can have wd run exactly same on library and aws down to
# users"; "a": the box keeps its own sign-in server, with Library's accounts copied). Two halves:
#   pack  — on Library, as the pipeline account that owns the sign-in store: tar the accounts and
#           pods (never the signing keys or cookie secrets) at 0600.
#   load  — on the box, with its sign-in server stopped: replace its store with Library's and rewrite
#           Library's issuer to the box's (the file backend stores absolute IRIs, #3669). Passwords stay
#           hashed, keyed by email; nothing here reads or prints them.
# Prints counts only. Any failure exits non-zero, never a half-loaded store reported as loaded.
set -uo pipefail

case "${1:-}" in
  pack)
    src="${2:?pack <css-dir> <out.tgz>}"; out="${3:?pack <css-dir> <out.tgz>}"
    [ -d "$src" ] || { echo "accounts: Library's sign-in store $src is missing"; exit 1; }
    # ONLY the accounts and the people's pods (their profiles). Never the rest of .internal: Library's
    # token signing keys, cookie secrets and setup state stay on Library (the box makes its own).
    [ -d "$src/.internal/accounts/data" ] || { echo "accounts: $src has no .internal/accounts/data"; exit 1; }
    case "$out" in /*) ;; *) out="$PWD/$out" ;; esac
    # the account records and their index, never .internal/accounts/cookies (login sessions, Silas 15:57)
    items=(.internal/accounts/data)
    [ -d "$src/.internal/accounts/index" ] && items+=(.internal/accounts/index)
    while IFS= read -r p; do items+=("$p"); done < <(cd "$src" && find . -mindepth 1 -maxdepth 1 -type d ! -name '.*' | sed 's#^\./##')
    # COPYFILE_DISABLE: macOS tar would add ._* AppleDouble files, which unpack as real files on the box
    ( umask 077; cd "$src" && COPYFILE_DISABLE=1 tar czf "$out" "${items[@]}" ) \
      || { rm -f "$out"; echo "accounts: could not pack $src"; exit 1; }
    chmod 600 "$out"
    echo "accounts: packed $(tar tzf "$out" | grep -c '\.json$') json files"
    ;;
  load)
    in="${2:?load <in.tgz> <css-data-dir> <home-issuer> <box-issuer>}"; data="${3:?}"; home="${4:?}"; box="${5:?}"
    [ -s "$in" ] || { echo "accounts: no accounts archive at $in"; exit 1; }
    tmp="$data.loading"
    rm -rf "$tmp"; mkdir -p "$tmp"
    tar xzf "$in" -C "$tmp" || { rm -rf "$tmp"; echo "accounts: the archive did not unpack"; exit 1; }
    # #5151: the sign-in server keys its WebID-to-account index by encodeURIComponent(webId) IN THE FILE
    # NAME (WrappedIndexedStorage getIndexKey). Jeff's real sign-in on 12-21 failed ("WebID does not
    # belong to this account") because only the literal form inside files was rewritten. So rewrite both
    # forms, literal and percent-encoded, in contents AND in file and directory names.
    enc(){ python3 -c 'import sys,urllib.parse;print(urllib.parse.quote(sys.argv[1],safe=""))' "$1"; }
    ehome=$(enc "$home"); ebox=$(enc "$box")
    [ -n "$ehome" ] && [ -n "$ebox" ] || { rm -rf "$tmp"; echo "accounts: could not encode the issuers"; exit 1; }
    # names first, deepest first, so a renamed directory never strands its children
    find "$tmp" -depth -name "*${ehome}*" | while IFS= read -r f; do
      d=$(dirname "$f"); b=$(basename "$f"); mv "$f" "$d/${b//"$ehome"/$ebox}" || exit 1
    done || { rm -rf "$tmp"; echo "accounts: could not rename the index entries"; exit 1; }
    # then contents: the literal form ('#' is the sed separator; IRIs carry '/') and the encoded form
    grep -rlF -e "$home" -e "$ehome" "$tmp" | while IFS= read -r f; do
      sed -i.bak -e "s#${home}#${box}#g" -e "s#${ehome}#${ebox}#g" "$f" && rm -f "$f.bak"
    done
    left=$(grep -rlF -e "$home" -e "$ehome" "$tmp" | wc -l | tr -d ' ')
    [ "$left" = 0 ] || { rm -rf "$tmp"; echo "accounts: $left files still name Library's issuer"; exit 1; }
    lnames=$(find "$tmp" -name "*${ehome}*" | wc -l | tr -d ' ')
    [ "$lnames" = 0 ] || { rm -rf "$tmp"; echo "accounts: $lnames file names still name Library's issuer"; exit 1; }
    # a home issuer that matched nothing rewrote nothing: the accounts would keep Library's WebIDs
    moved=$(grep -rlF "$box" "$tmp" | wc -l | tr -d ' ')
    [ "$moved" -gt 0 ] || { rm -rf "$tmp"; echo "accounts: no file names the box issuer after the rewrite; is $home Library's issuer?"; exit 1; }
    # swap in only once the new store is whole
    { rm -rf "$data" && mv "$tmp" "$data"; } || { echo "accounts: could not swap the new store in"; exit 1; }
    echo "accounts: loaded $(find "$data" -name '*.json' | wc -l | tr -d ' ') json files, 0 naming Library's issuer"
    ;;
  boxpw)
    # #5151 (Silas 18:15): BOX ONLY, after load. Give one copied Library account a box-only password, so
    # the pipeline can sign in as a real copied account (aws-probe is box-made and never goes through the
    # copy). The password is generated on the box, kept in <pwfile> at 0600, hashed into the box copy of
    # the account only; never in the pack, never back to Library. Prints the account's email only.
    data="${2:?boxpw <css-data-dir> <member> <pwfile>}"; member="${3:?}"; pwfile="${4:?}"
    f=$(grep -rlF "/${member}/profile/card#me" "$data/.internal/accounts/data" 2>/dev/null | head -1)
    [ -n "$f" ] || { echo "accounts: no copied account for $member"; exit 1; }
    # #5150 AC4 (Jeff 12-30 "can user / password not change on every start"): the sign-in must stay the
    # SAME across box stop/start. The pwfile lives on the persistent data volume (never the image or boot
    # script), so a kept one survives a restart. Reuse it when kept; MINT only when none is kept. The store
    # is wiped and reseeded on each deploy, so the kept password is re-hashed into the fresh account below
    # either way — what must not change across a start is the password itself.
    if [ -s "$pwfile" ]; then
      pw=$(cat "$pwfile") || exit 1
    else
      pw=$(openssl rand -hex 24) || exit 1
    fi
    bc="${WD_BCRYPTJS:-$(npm root -g 2>/dev/null)/@solid/community-server/node_modules/bcryptjs}"
    hash=$(PW="$pw" node -e "process.stdout.write(require(process.argv[1]).hashSync(process.env.PW, 10))" "$bc") \
      && [ -n "$hash" ] || { echo "accounts: could not hash the box-only password"; exit 1; }
    email=$(HASH="$hash" python3 -I - "$f" <<'PY'
import json, os, sys
p = sys.argv[1]; d = json.load(open(p)); n = 0; email = ''
def walk(o):
    global n, email
    if isinstance(o, dict):
        if isinstance(o.get('password'), str) and o['password'].startswith('$2'):
            o['password'] = os.environ['HASH']; n += 1; email = o.get('email', email)
        for v in o.values(): walk(v)
    elif isinstance(o, list):
        for v in o: walk(v)
walk(d)
if n != 1: sys.exit(f'expected one password login, found {n}')
json.dump(d, open(p, 'w')); print(email)
PY
) || { echo "accounts: could not set the box-only password"; exit 1; }
    ( umask 077; printf '%s' "$pw" > "$pwfile"; printf '%s' "$email" > "${pwfile%.pw}.email" ) && chmod 600 "$pwfile" "${pwfile%.pw}.email"
    echo "accounts: box-only sign-in set for $member ($email)"
    ;;
  *) echo "usage: $0 {pack <css-dir> <out.tgz> | load <in.tgz> <css-data-dir> <home-issuer> <box-issuer>}"; exit 2 ;;
esac
