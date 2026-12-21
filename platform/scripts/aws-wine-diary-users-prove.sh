#!/usr/bin/env bash
# aws-wine-diary-users-prove.sh <instance-id> (#5147) — the LIVE half of "Library's users on AWS", run in
# the cicd live arm after `share.sh up`. No password leaves anywhere; the only sign-in is the box-only
# aws-probe, whose password is the box's own file (as in aws-wine-diary-prove.sh).
#   1. a REAL copied account is served by the box: Jeff's public profile on the box's issuer answers 200
#      and names his box-issuer WebID (a profile is public; no password needed).
#   2. a sign-in through the WebID alias saves a name and reads it back: aws-probe's Principal is
#      home-shaped, so this works only because the box maps its own WebIDs to Library's.
#   3. NEGATIVE PROOF (#3734): with the alias taken out of the diary's env, the same sign-in is refused
#      (403); the alias is then put back and the sign-in works again.
# Prints counts and codes only.
set -uo pipefail
iid="${1:?usage: users-prove.sh <instance-id>}"
export AWS_PROFILE="${AWS_PROFILE:-wine-diary-test}" AWS_REGION="${AWS_REGION:-us-east-1}"
BOX_ISS="${WD_PUBLIC_ISSUER:-https://chorusconsulting.ai/wine-diary-aws/id/}"
source "$(dirname "$0")/lib/aws-wine-diary-ssm.sh"
fail=0

# 1. Jeff's profile, from outside, through the public path
card="${BOX_ISS}jeff/profile/card"
code=$(curl -s -o /tmp/wd-card.$$ -w '%{http_code}' -m 20 -H 'Accept: text/turtle' "$card")
if [ "$code" = 200 ] && grep -qF "${card}#me" /tmp/wd-card.$$; then
  echo "users: ok   jeff's profile is served by the box on its issuer (200, ${card}#me)"
else
  echo "users: FAIL jeff's profile on the box: http $code, names box WebID: $(grep -cF "${card}#me" /tmp/wd-card.$$ 2>/dev/null)"; fail=1
fi
rm -f /tmp/wd-card.$$

# 2 + 3, on the box
out=$(ssm_run "save a name through the WebID alias, then refuse without it (on-box)" '
set -e
A=http://127.0.0.1:3510/wine-diary-aws/wine-diary-access
L=http://127.0.0.1:3510/wine-diary-aws/wine-diary-bottles/bottles?limit=1
ENV=/opt/wine-diary/diary.env
tok=$(/opt/wine-diary/mint-by-name.sh aws-probe 2>/tmp/mint.err) || { echo "MINT-FAIL"; exit 1; }
name="AWS Probe $(date +%s)"
save=$(curl -s -o /tmp/s.json -w "%{http_code}" -X POST -H "Authorization: Bearer $tok" -H "Content-Type: application/json" \
  -d "{\"person\":\"principal-aws-probe\",\"change\":\"rename\",\"label\":\"$name\"}" "$A/people-changes")
back=$(curl -s -H "Authorization: Bearer $tok" "$A/members" | python3 -c "import json,sys;print((json.load(sys.stdin).get(\"me\") or {}).get(\"label\",\"\"))" 2>/dev/null)
[ "$back" = "$name" ] && echo "readback=ok" || echo "readback=bad"
echo "save_code=$save"
# alias off: the same token is nobody here
grep -q "^CHORUS_WEBID_ALIAS=" $ENV || { echo "alias_missing"; exit 1; }
keep=$(mktemp); cp $ENV $keep
trap "cp $keep $ENV; rm -f $keep; systemctl restart wine-diary-api" EXIT   # the alias comes back whatever happens
sed -i "/^CHORUS_WEBID_ALIAS=/d" $ENV; systemctl restart wine-diary-api; sleep 3
off=$(curl -s -o /dev/null -w "%{http_code}" -H "Authorization: Bearer $tok" "$L")
cp $keep $ENV; systemctl restart wine-diary-api; sleep 3
on=$(curl -s -o /dev/null -w "%{http_code}" -H "Authorization: Bearer $tok" "$L")
echo "alias_off=$off alias_on=$on"
') || { echo "users: FAIL the on-box sign-in proof did not run: $out"; exit 1; }
echo "users: on-box: $(echo "$out" | tr '\n' ' ')"
echo "$out" | grep -qE 'save_code=20[01]' && echo "$out" | grep -q 'readback=ok' \
  && echo "users: ok   a sign-in through the alias saves a name and reads it back" \
  || { echo "users: FAIL name save/read-back through the alias"; fail=1; }
echo "$out" | grep -q 'alias_off=403' && echo "$out" | grep -q 'alias_on=200' \
  && echo "users: ok   NEGATIVE PROOF: without the alias the same sign-in is 403; with it, 200" \
  || { echo "users: FAIL alias on/off did not give 200/403"; fail=1; }
exit "$fail"
