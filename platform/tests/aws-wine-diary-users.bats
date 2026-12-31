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
  # the sign-in server's WebID index, named the way CSS names it: encodeURIComponent(webId) (#5151)
  ENC=$(python3 -c 'import sys,urllib.parse;print(urllib.parse.quote(sys.argv[1],safe=""))' "${HOME_ISS}jeff/profile/card#me")
  mkdir -p "$W/lib/.internal/accounts/index/webIdLink/webId"
  echo '["a1"]' > "$W/lib/.internal/accounts/index/webIdLink/webId/${ENC}\$.json"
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

@test "#5151 the WebID index file named by the encoded WebID moves to the box's issuer, so the account is found" {
  bash "$ACC" pack "$W/lib" "$W/acc.tgz" >/dev/null
  run bash "$ACC" load "$W/acc.tgz" "$W/box" "$HOME_ISS" "$BOX_ISS"
  [ "$status" -eq 0 ] || { echo "$output"; return 1; }
  want=$(python3 -c 'import sys,urllib.parse;print(urllib.parse.quote(sys.argv[1],safe=""))' "${BOX_ISS}jeff/profile/card#me")
  [ -f "$W/box/.internal/accounts/index/webIdLink/webId/${want}\$.json" ] || { find "$W/box/.internal/accounts/index"; return 1; }
  # NEGATIVE PROOF: nothing anywhere still names Library's issuer, literal or encoded, in names or contents
  old=$(python3 -c 'import sys,urllib.parse;print(urllib.parse.quote(sys.argv[1],safe=""))' "$HOME_ISS")
  [ -z "$(find "$W/box" -name "*${old}*")" ] || return 1
  ! grep -rqF -e "$HOME_ISS" -e "$old" "$W/box" || return 1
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

@test "#5151/#5150 boxpw sets a copied account's sign-in from the shared SSM hash, never a minted one" {
  # #5150 AC4 (Jeff 12-31): diary-test's sign-in is ONE hash kept in SSM; boxpw writes that hash into the
  # box copy of the account. WD_HASH_CMD stands in for the SSM read; no password is minted or kept on the box.
  mkdir -p "$W/box/.internal/accounts/data"
  printf '{"id":"a9","password":{"l1":{"email":"dt@x","password":"$2a$10$OLDHASHOLDHASHOLDHASHOLDHASHOLDHASHOLDHASHOLDHASHOLDH","verified":true}},"webIdLink":{"w":{"webId":"%sdiary-test/profile/card#me"}}}' "$BOX_ISS" > "$W/box/.internal/accounts/data/a9\$.json"
  SHARED='$2a$10$SHAREDHASHSHAREDHASHSHAREDHASHSHAREDHASHSHAREDHASHSHAR'
  printf "#!/bin/sh\nprintf '%%s' '%s'\n" "$SHARED" > "$W/hash.sh"; chmod +x "$W/hash.sh"
  run env WD_HASH_CMD="$W/hash.sh" bash "$ACC" boxpw "$W/box" diary-test
  [ "$status" -eq 0 ] || { echo "$output"; return 1; }
  [[ "$output" == *"dt@x"* ]] || { echo "$output"; return 1; }
  grep -qF "$SHARED" "$W/box/.internal/accounts/data/a9\$.json" || { echo "the shared hash was not written"; return 1; }
  ! grep -q OLDHASH "$W/box/.internal/accounts/data/a9\$.json" || return 1
  [ ! -e "$W/dt.pw" ] || { echo "a password file was kept on the box"; return 1; }
  # NEGATIVE PROOF: an SSM answer that is not a bcrypt hash is refused, and the account is left alone
  printf '#!/bin/sh\nprintf "plaintext"\n' > "$W/bad.sh"; chmod +x "$W/bad.sh"
  run env WD_HASH_CMD="$W/bad.sh" bash "$ACC" boxpw "$W/box" diary-test
  [ "$status" -ne 0 ] || { echo "a non-hash was accepted"; return 1; }
  grep -qF "$SHARED" "$W/box/.internal/accounts/data/a9\$.json" || return 1
  # NEGATIVE PROOF: no such member is a failure, never a silent pass
  run env WD_HASH_CMD="$W/hash.sh" bash "$ACC" boxpw "$W/box" nobody
  [ "$status" -ne 0 ] || return 1
}
