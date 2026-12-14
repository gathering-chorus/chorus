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
    --timeout-seconds 3600 --parameters "$params" --query 'Command.CommandId' --output text) || return 1
  # poll up to ~10 min (Wren 20:51: a hung sign-in must not hide in a long waiter; the step prints its
  # own measured mint/list seconds, and a >100s sign-in is a finding, not a waiter problem).
  st="Pending"
  for _ in $(seq 1 120); do
    st=$(aws ssm get-command-invocation --command-id "$cid" --instance-id "$iid" --query 'Status' --output text 2>/dev/null || echo Pending)
    case "$st" in Success|Failed|Cancelled|TimedOut) break ;; esac
    sleep 5
  done
  aws ssm get-command-invocation --command-id "$cid" --instance-id "$iid" --query 'StandardOutputContent' --output text 2>/dev/null
  [ "$st" = "Success" ] || { echo "prove: SSM step FAILED ($st): $desc"; return 1; }
}

# On the box: mint 678a by name (DEFAULT helper /opt/wine-diary/mint-by-name.sh — BQ/seed confirm the
# real mint; it reads the seeded cred locally and prints only a short-lived token), then list bottles.
out=$(ssm_run "sign in as 678a + list bottles (on-box)" '
set -e
t0=$(date +%s)
tok=$(/opt/wine-diary/mint-by-name.sh aws-probe 2>/tmp/mint.err) || { echo "MINT-FAIL rc=$? :: $(tr "\n" " " </tmp/mint.err | tail -c 500)"; exit 1; }
t1=$(date +%s)
code=$(curl -s -o /tmp/b.json -w "%{http_code}" -H "Authorization: Bearer $tok" "http://127.0.0.1:3510/wine-diary/wine-diary-bottles/bottles?limit=1000")
t2=$(date +%s)
n=$(python3 -c "import json;print(len(json.load(open(\"/tmp/b.json\")).get(\"data\",[])))" 2>/dev/null || echo 0)
echo "signin_code=$code bottles=$n mint_s=$((t1-t0)) list_s=$((t2-t1))"
if [ "$code" != 200 ]; then
  echo "body=$(head -c 400 /tmp/b.json | tr "\n" " ")"
  echo "jwt_claims=$(printf %s "$tok" | cut -d. -f2 | python3 -c "import json,sys,base64; s=sys.stdin.read().strip(); s+=chr(61)*(-len(s)%4); d=json.loads(base64.urlsafe_b64decode(s)); print({k:d.get(k) for k in [\"webid\",\"aud\",\"iss\",\"azp\",\"sub\"]})" 2>/dev/null)"
fi
[ "$code" = "200" ] && [ "$n" -ge 1 ]
') || { echo "FAIL: 678a sign-in + list bottles on the AWS copy"; echo "$out"; exit 1; }
note "on-box proof ok: $out"
echo "PROVE OK"
