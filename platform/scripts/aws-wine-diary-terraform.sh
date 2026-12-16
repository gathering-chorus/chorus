#!/usr/bin/env bash
# aws-wine-diary-terraform.sh (#5125 AC2) — AWS changes run as: plan -> Jeff approves -> apply.
#
# The test step runs `plan` ONLY; nothing is applied there. `apply` refuses unless the CURRENT plan
# file is byte-identical (by sha256) to a plan Jeff approved. No approved plan, or a plan that
# changed since approval, is refused before terraform ever runs — that refusal is the NEGATIVE PROOF
# (platform/tests/aws-wine-diary-terraform-gate.bats). The approval is the gate token here; in cicd
# the approval is Jeff's go/human-task, same DEC-048 shape (a human authority, never a role).
set -euo pipefail

TF_DIR="${WD_TF_DIR:-$(cd "$(dirname "${BASH_SOURCE[0]}")/../terraform/wine-diary" && pwd)}"
PLAN="${WD_TF_PLAN:-$TF_DIR/tfplan}"
APPROVAL="${WD_TF_APPROVAL:-$TF_DIR/.approved-plan.sha256}"

plan_hash() { shasum -a 256 "$PLAN" 2>/dev/null | awk '{print $1}'; }

# #5123 — the Cloudflare provider reads CLOUDFLARE_API_TOKEN from the ENVIRONMENT, loaded here from
# SSM. NEVER via an aws_ssm_parameter data source: that writes the decrypted value into tfstate
# (run 8 review note). WD_CF_PARAM names the SecureString; the value lives only in this process env.
if [ -z "${CLOUDFLARE_API_TOKEN:-}" ] && [ -n "${WD_CF_PARAM:-}" ]; then
  CLOUDFLARE_API_TOKEN="$(aws ssm get-parameter --name "$WD_CF_PARAM" --with-decryption --query Parameter.Value --output text 2>/dev/null || true)"
  export CLOUDFLARE_API_TOKEN
fi

cmd="${1:-}"
case "$cmd" in
  plan)
    # produce the reviewable, saved plan Jeff reads before approving
    terraform -chdir="$TF_DIR" plan -input=false -out="$PLAN" "${@:2}"
    echo "plan written: $PLAN"
    echo "sha256: $(plan_hash)"
    echo "approve with: $0 approve $(plan_hash)"
    ;;
  approve)
    # Jeff-only in practice: records the sha256 of the plan he approved. Apply checks against it.
    h="${2:-}"
    [ -n "$h" ] || { echo "approve: need the plan sha256 (from \`$0 plan\`)"; exit 2; }
    printf '%s\n' "$h" >"$APPROVAL"
    echo "approved: $h"
    ;;
  apply)
    # the gate: every check runs BEFORE terraform, so a missing/stale approval is refused with no AWS call
    [ -f "$PLAN" ] || { echo "REFUSED: no plan file ($PLAN) — run \`$0 plan\` first"; exit 1; }
    [ -f "$APPROVAL" ] || { echo "REFUSED: no approved plan — Jeff must approve the plan before apply"; exit 1; }
    cur="$(plan_hash)"
    app="$(cat "$APPROVAL")"
    [ "$cur" = "$app" ] || { echo "REFUSED: plan changed since approval (plan $cur != approved $app) — re-plan and re-approve"; exit 1; }
    terraform -chdir="$TF_DIR" apply -input=false "$PLAN"
    ;;
  *)
    echo "usage: $(basename "$0") plan [tf-args] | approve <sha256> | apply"
    exit 2
    ;;
esac
