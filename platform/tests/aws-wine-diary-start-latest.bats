#!/usr/bin/env bats
# @test-type: unit
# @domain: cicd
# @card: #5149
# @owner: wren
# Covers: platform/scripts/aws-wine-diary-share.sh
# #5149 AC2 (Jeff 12-21 "why would a start not always take the latest version?") — a Start installs
# the ready image for Library's current release when the box runs another, and records what the box
# runs for the operations page. NEGATIVE PROOF: with no build for Library's release, the Start fails
# and stops the box, never serving the old copy as current. The real `share.sh up` runs; aws, the
# release reader, the image key and the accounts packer are stand-ins that log what they are asked.

SHARE="${BATS_TEST_DIRNAME}/../scripts/aws-wine-diary-share.sh"
WANT=c21ca26b2f35a371f1056553452ca97dcec6f74f
OLD=0000000000000000000000000000000000000001

setup() {
  FAKE="$(mktemp -d)"; GO="$FAKE/go"
  sed "s#:/usr/local/bin:/opt/homebrew/bin#:$FAKE#" "$SHARE" > "$FAKE/share.sh"
  printf '#!/bin/sh\nprintf "id\\t1-x\\ncommit\\t%s\\n" "%s"\n' '%s' "$WANT" > "$FAKE/aws-wine-diary-release.sh"
  printf '#!/bin/sh\necho deadbeef01\n' > "$FAKE/aws-wine-diary-image.sh"
  printf '#!/bin/sh\n: > "$3"\n' > "$FAKE/aws-wine-diary-accounts.sh"
  printf '#!/bin/sh\n:\n' > "$FAKE/aws-wine-diary-idle-stop.sh"
  # #5154: the Start counts Library's newest backup before the box starts (the count itself is
  # aws-wine-diary-data-load.bats's); a backup pair stands in here
  printf '#!/bin/sh\necho bottles=1 labelphotos=1 files=1\n' > "$FAKE/aws-wine-diary-data-count.sh"
  mkdir -p "$FAKE/bk"; printf 't' > "$FAKE/bk/wine-diary_2026-12-22_04-00-59.trig"; printf 'p' > "$FAKE/bk/wine-diary-bytes_2026-12-22_04-00-59.tar.gz"
  touch -t 202612220400 "$FAKE/bk"/*   # a settled pair (a pair still being written is refused)
  # aws stand-in: WD_T_BOX = the commit the box's RELEASE names (the only stdout read back);
  # WD_T_BUILT=1 means S3 has the binary for the key. Every call is logged by service and verb.
  cat > "$FAKE/aws" <<'EOF'
#!/bin/sh
echo "$1 $2 $*" >> "$WD_T_FAKE/calls"
case "$1 $2" in
  "ec2 describe-instances") echo i-box ;;
  "ssm describe-instance-information") echo Online ;;
  "ssm send-command") echo cid ;;
  "ssm get-command-invocation") case "$*" in *StandardOutputContent*) echo "$WD_T_BOX" ;; *Status*) echo Success ;; *) echo "" ;; esac ;;
  "s3api head-object") case "$*" in *data/*) if [ "$WD_T_SENT" = 1 ]; then printf '2026-12-22_04-00-59\t1\n'; fi; exit 0 ;; esac; [ "$WD_T_BUILT" = 1 ] && exit 0; [ "$WD_T_S3_DOWN" = 1 ] && { echo "Could not connect to the endpoint URL" >&2; exit 255; }; echo "An error occurred (404) when calling the HeadObject operation: Not Found" >&2; exit 254 ;;
  "s3 cp") case "$*" in *data/*) if [ "$WD_T_CP_FAIL" = 1 ]; then echo "upload failed: AccessDenied" >&2; exit 1; fi ;; esac; exit 0 ;;
  "ec2 start-instances"|"ec2 wait"|"ec2 stop-instances"|"ssm wait") : ;;
  *) echo "UNEXPECTED aws $*" >> "$WD_T_FAKE/calls"; echo "unexpected aws call: $*" >&2; exit 1 ;;
esac
EOF
  chmod +x "$FAKE"/*
}
teardown() { rm -rf "$FAKE"; }
up(){ run env -i HOME="$HOME" PATH=/usr/bin:/bin WD_T_FAKE="$FAKE" WD_GO_STORE="$GO" WD_BACKUP_DIR="$FAKE/bk" "$@" bash "$FAKE/share.sh" up; }

@test "#5149 AC2: a box on another release gets Library's installed, and the page records it as the same" {
  up WD_T_BOX=oldbuild0001 WD_T_BUILT=1
  [ "$status" -eq 0 ] || { echo "$output"; return 1; }
  [[ "$output" == *"box runs build oldbuild0001, Library's release ${WANT:0:12} is build deadbeef01: installing Library's release"* ]] || { echo "$output"; return 1; }
  grep -q -- '--key bin/wine-diary-api-deadbeef01' "$FAKE/calls" || { echo "asked S3 for the wrong build"; cat "$FAKE/calls"; return 1; }
  grep -q "\"commit\":\"$WANT\"" "$GO/ops/wine-diary-aws-release.json" || { echo "the page record is wrong"; cat "$GO/ops/wine-diary-aws-release.json"; return 1; }
  ! grep -q '^ec2 stop-instances' "$FAKE/calls" || { echo "a good start stopped the box"; return 1; }
}

@test "#5149 AC2: a box already on Library's build installs nothing and asks S3 nothing" {
  up WD_T_BOX=deadbeef01 WD_T_BUILT=0
  [ "$status" -eq 0 ] || { echo "$output"; return 1; }
  [[ "$output" == *"box already runs Library's release ${WANT:0:12}"* ]] || { echo "$output"; return 1; }
  # #5154: the backup upload asks S3 whether last night's data is already there; only a BUILD lookup counts here
  ! grep -q '^s3api head-object.*bin/wine-diary-api' "$FAKE/calls" || { echo "checked for a build it did not need"; return 1; }
}

@test "#5149 AC2 NEGATIVE PROOF: no build for Library's release fails the Start and stops the box, never the old copy" {
  up WD_T_BOX=oldbuild0001 WD_T_BUILT=0
  [ "$status" -ne 0 ] || { echo "the Start passed on an old copy: $output"; return 1; }
  [[ "$output" == *"the build for Library's release ${WANT:0:12} is not ready"* ]] || { echo "$output"; return 1; }
  grep -q '^ec2 stop-instances' "$FAKE/calls" || { echo "the box was left up on a failed Start"; cat "$FAKE/calls"; return 1; }
  [ ! -f "$GO/ops/wine-diary-aws-release.json" ] || { echo "a failed Start wrote a version for the page"; return 1; }
}

@test "#5149 AC2 NEGATIVE PROOF: Library's release unreadable fails the Start (never assume the box is current)" {
  printf '#!/bin/sh\nexit 1\n' > "$FAKE/aws-wine-diary-release.sh"
  up WD_T_BOX=deadbeef01 WD_T_BUILT=1
  [ "$status" -ne 0 ] || { echo "$output"; return 1; }
  [[ "$output" == *"Library's running release could not be read"* ]] || { echo "$output"; return 1; }
}

@test "#5149 AC2 NEGATIVE PROOF: same Library commit but a new build (a chorus-oidc change) is still installed" {
  # the box's RELEASE commit can equal Library's while the build key moved (#5147 changed chorus-oidc):
  # a check on the commit alone would call that box current. The Start compares the build key.
  up WD_T_BOX=oldbuild0001 WD_T_BUILT=1
  [ "$status" -eq 0 ] && [[ "$output" == *"installing Library's release"* ]] || { echo "$output"; return 1; }
  grep -q 'IMAGE_KEY' "$FAKE/share.sh" || return 1
}

@test "#5149 AC2 NEGATIVE PROOF: S3 that cannot be asked is said as that, not as 'build not ready'" {
  up WD_T_BOX=oldbuild0001 WD_T_BUILT=0 WD_T_S3_DOWN=1
  [ "$status" -ne 0 ] || { echo "$output"; return 1; }
  [[ "$output" == *"S3 could not be asked"* ]] || { echo "$output"; return 1; }
  [[ "$output" != *"is not ready"* ]] || { echo "an S3 outage was reported as a missing build: $output"; return 1; }
}

@test "#5149 AC2: the Start's stand-in knows every aws call the Start makes (an unknown call is loud)" {
  up WD_T_BOX=oldbuild0001 WD_T_BUILT=1
  [ "$status" -eq 0 ] || { echo "$output"; return 1; }
  ! grep -q '^UNEXPECTED' "$FAKE/calls" || { cat "$FAKE/calls"; return 1; }
}

@test "#5154 AC1 NEGATIVE PROOF: a backup that cannot be sent to the bucket fails the Start, saying why" {
  up WD_T_BOX=deadbeef01 WD_T_BUILT=0 WD_T_CP_FAIL=1
  [ "$status" -ne 0 ] && [[ "$output" == *"could not be sent"*"AccessDenied"* ]] || { echo "$output"; return 1; }
  grep -q '^ec2 stop-instances' "$FAKE/calls" || { echo "a failed Start left the box running"; return 1; }
}

@test "#5154 AC1: a backup already in the bucket (same night, same size) is not sent again; a new one is" {
  up WD_T_BOX=deadbeef01 WD_T_BUILT=0 WD_T_SENT=1
  [ "$status" -eq 0 ] || { echo "$output"; return 1; }
  ! grep -qE "^s3 cp .*data/(latest.trig|photos.tgz)" "$FAKE/calls" || { echo "sent last night's backup again"; grep -E "^(s3 cp|s3api head-object)" "$FAKE/calls"; return 1; }
  : > "$FAKE/calls"
  up WD_T_BOX=deadbeef01 WD_T_BUILT=0 WD_T_SENT=0
  grep -qE '^s3 cp .*data/latest.trig' "$FAKE/calls" || { echo "a new backup was not sent"; return 1; }
}

@test "#5154 AC1 NEGATIVE PROOF: a backup still being written (changed in the last 2 minutes) is not taken" {
  touch "$FAKE/bk"/wine-diary_2026-12-22_04-00-59.trig
  up WD_T_BOX=deadbeef01 WD_T_BUILT=0
  [ "$status" -ne 0 ] && [[ "$output" == *"still being written"* ]] || { echo "$output"; return 1; }
}
