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
    # #5150 AC4 (Jeff 12-31): diary-test's ONE stable sign-in is the SAME on Library and the box. Its
    # bcrypt HASH is the single source in SSM (set by Jeff's Library script, hidden prompt). The box writes
    # THAT SAME hash into its own copy of the account, so the sign-in matches Library. No plaintext ever
    # reaches the box; no role can read the value (SSM holds the hash, the box decrypts via its scoped role).
    data="${2:?boxpw <css-data-dir> <member> [ssm-param]}"; member="${3:?}"
    param="${4:-/wine-diary/diary-test/password-hash}"
    f=$(grep -rlF "/${member}/profile/card#me" "$data/.internal/accounts/data" 2>/dev/null | head -1)
    [ -n "$f" ] || { echo "accounts: no copied account for $member"; exit 1; }
    # the shared hash comes from SSM (WD_HASH_CMD is the test seam); it is NEVER minted on the box
    if [ -n "${WD_HASH_CMD:-}" ]; then hash=$($WD_HASH_CMD)
    # on the box the instance role answers (no profile); a profile is used only when one is named
    else hash=$(aws ${AWS_PROFILE:+--profile "$AWS_PROFILE"} --region "${AWS_REGION:-us-east-1}" \
                 ssm get-parameter --name "$param" --with-decryption --query Parameter.Value --output text); fi
    case "$hash" in '$2'*) : ;; *) echo "accounts: $param did not return a bcrypt hash"; exit 1 ;; esac
    email=$(HASH="$hash" python3 -I - "$f" <<'PYY'
import json, os, sys, shutil, tempfile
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
shutil.copy2(p, p + '.bak')
dirn = os.path.dirname(p) or '.'; fd, tmp = tempfile.mkstemp(dir=dirn)
try:
    with os.fdopen(fd, 'w') as fh: json.dump(d, fh)
    os.chmod(tmp, os.stat(p).st_mode & 0o777); os.replace(tmp, p)
except Exception:
    os.unlink(tmp); raise
print(email)
PYY
) || { echo "accounts: could not set $member's sign-in from SSM"; exit 1; }
    echo "accounts: $member sign-in set from SSM $param ($email)"
    ;;
  *) echo "usage: $0 {pack <css-dir> <out.tgz> | load <in.tgz> <css-data-dir> <home-issuer> <box-issuer>}"; exit 2 ;;
esac
