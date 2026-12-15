#!/usr/bin/env bash
# aws-wine-diary-ssm.sh — shared SSM run helper for the #5115 on-demand AWS proof. Sourced by
# aws-wine-diary-box-deploy.sh and aws-wine-diary-prove.sh (one path, no duplicate — gate-arch).
# The caller sets $iid (the target instance). ssm_run <desc> <shell-command> [max_polls]:
# sends the command via SSM, polls up to max_polls*5s for a terminal status (default 120 = ~10 min;
# the on-box cargo build passes a larger value), prints StandardOutputContent, non-zero unless Success.
# The CLI's own `wait command-executed` caps at ~100s, which read a still-running build as InProgress —
# hence the explicit poll (#5115 runs 13/16).
ssm_run(){
  local desc="$1" cmd="$2" max="${3:-120}" params cid st i=0
  params=$(python3 -c 'import json,sys; print(json.dumps({"commands":[sys.argv[1]]}))' "$cmd")
  cid=$(aws ssm send-command --instance-ids "$iid" --document-name AWS-RunShellScript \
        --timeout-seconds 3600 --comment "$desc" --parameters "$params" \
        --query 'Command.CommandId' --output text) || return 1
  st="Pending"
  while [ "$i" -lt "$max" ]; do
    st=$(aws ssm get-command-invocation --command-id "$cid" --instance-id "$iid" --query 'Status' --output text 2>/dev/null || echo Pending)
    case "$st" in Success|Failed|Cancelled|TimedOut) break ;; esac
    sleep 5; i=$((i+1))
  done
  aws ssm get-command-invocation --command-id "$cid" --instance-id "$iid" --query 'StandardOutputContent' --output text 2>/dev/null
  [ "$st" = "Success" ] && return 0
  # measured failure detail (Wren #5115): print the exit code AND stderr, not just the step name,
  # so the failing line is visible without a second trip to SSM history.
  local rc err
  rc=$(aws ssm get-command-invocation --command-id "$cid" --instance-id "$iid" --query 'ResponseCode' --output text 2>/dev/null)
  err=$(aws ssm get-command-invocation --command-id "$cid" --instance-id "$iid" --query 'StandardErrorContent' --output text 2>/dev/null)
  echo "ssm_run: step FAILED ($st, exit ${rc:-?}): $desc" >&2
  [ -n "$err" ] && [ "$err" != "None" ] && echo "ssm_run: stderr >>> $(printf '%s' "$err" | tail -c 1200)" >&2
  return 1
}
