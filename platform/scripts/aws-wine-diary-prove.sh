#!/usr/bin/env bash
# aws-wine-diary-prove.sh <instance-id> (#5115 AC2) — the proof, as jeffbridwell. It runs ON the box
# via SSM so principal-crawler-678a's sign-in never leaves it: mint 678a's token by name against the
# box CSS, GET the diary's bottles with it, assert a 200 + >=1 bottle from the copied data. The
# "test hostname" reachability (SSM port-forward, Wren) and its stopped-box NP are asserted by the
# oncall .bats. Nothing secret is printed. DEFAULT mint helper path (Wren 16:35: default, BQ corrects).
set -uo pipefail
iid="${1:?usage: prove.sh <instance-id>}"
export AWS_PROFILE="${AWS_PROFILE:-wine-diary-test}" AWS_REGION="${AWS_REGION:-us-east-1}"
note(){ echo "prove: $*"; }

ssm_run(){ local desc="$1" cmd="$2" params cid st
  params=$(python3 -c 'import json,sys; print(json.dumps({"commands":[sys.argv[1]]}))' "$cmd")
  cid=$(aws ssm send-command --instance-ids "$iid" --document-name AWS-RunShellScript --comment "$desc" \
    --parameters "$params" --query 'Command.CommandId' --output text) || return 1
  aws ssm wait command-executed --command-id "$cid" --instance-id "$iid" 2>/dev/null || true
  st=$(aws ssm get-command-invocation --command-id "$cid" --instance-id "$iid" --query 'Status' --output text)
  aws ssm get-command-invocation --command-id "$cid" --instance-id "$iid" --query 'StandardOutputContent' --output text
  [ "$st" = "Success" ] || { echo "prove: SSM step FAILED ($st): $desc"; return 1; }
}

# On the box: mint 678a by name (DEFAULT helper /opt/wine-diary/mint-by-name.sh — BQ/seed confirm the
# real mint; it reads the seeded cred locally and prints only a short-lived token), then list bottles.
out=$(ssm_run "sign in as 678a + list bottles (on-box)" '
set -e
tok=$(/opt/wine-diary/mint-by-name.sh aws-probe) || { echo "MINT-FAIL (DEFAULT helper — confirm)"; exit 1; }
code=$(curl -s -o /tmp/b.json -w "%{http_code}" -H "Authorization: Bearer $tok" "http://127.0.0.1:3510/wine-diary/wine-diary-bottles/bottles?limit=1000")
n=$(python3 -c "import json;print(len(json.load(open(\"/tmp/b.json\")).get(\"data\",[])))" 2>/dev/null || echo 0)
echo "signin_code=$code bottles=$n"
[ "$code" = "200" ] && [ "$n" -ge 1 ]
') || { echo "FAIL: 678a sign-in + list bottles on the AWS copy"; echo "$out"; exit 1; }
note "on-box proof ok: $out"
echo "PROVE OK"
