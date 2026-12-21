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
    # rewrite every absolute IRI on Library's issuer to the box's; '#' is the sed separator (IRIs carry '/')
    grep -rlF "$home" "$tmp" | while IFS= read -r f; do sed -i.bak "s#${home}#${box}#g" "$f" && rm -f "$f.bak"; done
    left=$(grep -rlF "$home" "$tmp" | wc -l | tr -d ' ')
    [ "$left" = 0 ] || { rm -rf "$tmp"; echo "accounts: $left files still name Library's issuer"; exit 1; }
    # a home issuer that matched nothing rewrote nothing: the accounts would keep Library's WebIDs
    moved=$(grep -rlF "$box" "$tmp" | wc -l | tr -d ' ')
    [ "$moved" -gt 0 ] || { rm -rf "$tmp"; echo "accounts: no file names the box issuer after the rewrite; is $home Library's issuer?"; exit 1; }
    # swap in only once the new store is whole
    { rm -rf "$data" && mv "$tmp" "$data"; } || { echo "accounts: could not swap the new store in"; exit 1; }
    echo "accounts: loaded $(find "$data" -name '*.json' | wc -l | tr -d ' ') json files, 0 naming Library's issuer"
    ;;
  *) echo "usage: $0 {pack <css-dir> <out.tgz> | load <in.tgz> <css-data-dir> <home-issuer> <box-issuer>}"; exit 2 ;;
esac
