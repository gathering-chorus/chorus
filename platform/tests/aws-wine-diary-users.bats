#!/usr/bin/env bats
# @test-type: unit
# @domain: cicd
# @card: #5147
# @owner: wren
# Covers: platform/scripts/aws-wine-diary-accounts.sh, platform/scripts/aws-wine-diary-share.sh
# #5147 — Jeff 12-21: "the point here is we can have wd run exactly same on library and aws down to
# users". The box keeps its own sign-in server, loaded on every start with Library's accounts, their
# IRIs moved to the box's issuer; the box's diary maps the WebIDs that server issues back to Library's
# (CHORUS_WEBID_ALIAS, chorus-oidc) so each person is the same person on both. A fake sign-in store
# stands in for Library's; no AWS is called.

ACC="${BATS_TEST_DIRNAME}/../scripts/aws-wine-diary-accounts.sh"
SHARE="${BATS_TEST_DIRNAME}/../scripts/aws-wine-diary-share.sh"
HOME_ISS="https://wine-diary-id.chorusconsulting.ai/"
BOX_ISS="https://chorusconsulting.ai/wine-diary-aws/id/"

setup() {
  W="$(mktemp -d)"
  # a Library sign-in store: two accounts, their pods and WebIDs as absolute IRIs on Library's issuer
  mkdir -p "$W/lib/.internal/accounts/data" "$W/lib/jeff/profile" "$W/lib/art/profile"
  printf '{"email":"jeff@x","webId":"%sjeff/profile/card#me","password":"$2a$hash1"}' "$HOME_ISS" > "$W/lib/.internal/accounts/data/a1.json"
  printf '{"email":"art@x","webId":"%sart/profile/card#me","password":"$2a$hash2"}' "$HOME_ISS" > "$W/lib/.internal/accounts/data/a2.json"
  printf '<%sjeff/profile/card#me> a <http://xmlns.com/foaf/0.1/Person> .\n' "$HOME_ISS" > "$W/lib/jeff/profile/card\$.ttl"
  printf '<%sart/profile/card#me> a <http://xmlns.com/foaf/0.1/Person> .\n' "$HOME_ISS" > "$W/lib/art/profile/card\$.ttl"
  # Library's own secrets, which must never leave it
  mkdir -p "$W/lib/.internal/idp/keys" "$W/lib/.internal/cookie" "$W/lib/.internal/accounts/cookies" "$W/lib/.internal/accounts/index"
  echo '{"session":"LOGIN-SESSION-SECRET"}' > "$W/lib/.internal/accounts/cookies/s1.json"
  echo '{"jeff@x":"a1"}' > "$W/lib/.internal/accounts/index/email.json"
  echo '{"d":"SIGNING-KEY-SECRET"}' > "$W/lib/.internal/idp/keys/jwks.json"
  echo '{"secret":"COOKIE-SECRET"}' > "$W/lib/.internal/cookie/c.json"
}
teardown() { rm -rf "$W"; }

@test "pack makes a private archive of Library's sign-in store" {
  run bash "$ACC" pack "$W/lib" "$W/acc.tgz"
  [ "$status" -eq 0 ] || { echo "$output"; return 1; }
  [ "$(stat -f %Lp "$W/acc.tgz" 2>/dev/null || stat -c %a "$W/acc.tgz")" = 600 ] || return 1
  tar tzf "$W/acc.tgz" | grep -q 'a1.json' || return 1
  tar tzf "$W/acc.tgz" | grep -q 'jeff/profile' || return 1
}

@test "NEGATIVE PROOF: Library's signing keys and cookie secrets never go in the archive" {
  bash "$ACC" pack "$W/lib" "$W/acc.tgz" >/dev/null
  ! tar tzf "$W/acc.tgz" | grep -qE 'idp|keys|cookie' || { tar tzf "$W/acc.tgz"; return 1; }
  tar tzf "$W/acc.tgz" | grep -q 'accounts/index/email.json' || return 1   # the index still goes
  ! tar xzOf "$W/acc.tgz" | grep -q 'SECRET' || return 1
  ! tar tzf "$W/acc.tgz" | grep -q '/\._' || return 1
}

@test "load puts every account on the box, on the box's issuer, with the password hashes kept" {
  bash "$ACC" pack "$W/lib" "$W/acc.tgz" >/dev/null
  mkdir -p "$W/box/old"; echo stale > "$W/box/old/x.json"
  run bash "$ACC" load "$W/acc.tgz" "$W/box" "$HOME_ISS" "$BOX_ISS"
  [ "$status" -eq 0 ] || { echo "$output"; return 1; }
  [ "$(find "$W/box/.internal/accounts/data" -name '*.json' | wc -l | tr -d ' ')" = 2 ] || return 1
  grep -q "\"webId\":\"${BOX_ISS}jeff/profile/card#me\"" "$W/box/.internal/accounts/data/a1.json" || { cat "$W/box/.internal/accounts/data/a1.json"; return 1; }
  grep -q "${BOX_ISS}art/profile/card#me" "$W/box/art/profile/card\$.ttl" || return 1
  grep -q '"password":"$2a$hash1"' "$W/box/.internal/accounts/data/a1.json" || return 1
  ! grep -rqF "$HOME_ISS" "$W/box" || return 1
  [ ! -e "$W/box/old/x.json" ] || return 1   # the box's old store is replaced, not merged
}

@test "NEGATIVE PROOF: a load that leaves Library's issuer in the store fails, and the old store stays" {
  bash "$ACC" pack "$W/lib" "$W/acc.tgz" >/dev/null
  mkdir -p "$W/box"; echo keep > "$W/box/keep.json"
  # a rewrite aimed at the wrong issuer leaves Library's IRIs behind: that must be a failure
  run bash "$ACC" load "$W/acc.tgz" "$W/box" "https://not-the-home/" "$BOX_ISS"
  [ "$status" -ne 0 ] || { echo "$output"; return 1; }
  [ -e "$W/box/keep.json" ] || return 1
}

@test "NEGATIVE PROOF: no archive, or no Library store, is a failure, never an empty sign-in server" {
  run bash "$ACC" load "$W/none.tgz" "$W/box" "$HOME_ISS" "$BOX_ISS"
  [ "$status" -ne 0 ] || return 1
  run bash "$ACC" pack "$W/missing" "$W/acc.tgz"
  [ "$status" -ne 0 ] || return 1
}

@test "the box's diary maps its sign-in server's WebIDs to Library's, and up loads the accounts" {
  # box issuer FIRST (from), Library's SECOND (to): swapped, it would map Library's people to the box
  grep -qF "printf 'CHORUS_WEBID_ALIAS=%s %s\\n' '\${WD_PUBLIC_ISSUER}' '\${WD_HOME_ISSUER}'" "$SHARE" || return 1
  grep -q "aws-wine-diary-accounts.sh\" pack" "$SHARE" || return 1
  grep -qF 'accounts.sh load "\$acc"' "$SHARE" || return 1
  # the hashes archive on the box is private (umask 077, root's home), never a fixed /tmp path
  grep -qF 'umask 077; mktemp /root/wd-accounts.' "$SHARE" || return 1
  ! grep -q '/tmp/wd-accounts' "$SHARE" || return 1
  grep -qF 'wait "$acct_pid"' "$SHARE" || return 1
  # the archive goes to the bucket encrypted
  grep -q -- '--sse AES256' "$SHARE" || return 1
}
