#!/usr/bin/env bats
# @test-type: unit:security
# @domain: tests
# Covers: platform/scripts/aws-wine-diary-terraform.sh
# #5125 AC2 — AWS changes run as plan -> Jeff approves -> apply; nothing is applied in the test step.
# The gate's approval check runs BEFORE terraform, so these are all hermetic (no AWS, terraform stubbed):
#   - apply with NO approved plan is REFUSED (the NEGATIVE PROOF)
#   - apply with an approval that does NOT match the current plan is REFUSED (stale-plan NP)
#   - apply with a matching approval proceeds to terraform apply (the positive path, terraform stubbed)
# The "nothing applied in the test step" property is structural: cicd runs `plan`, never `apply`.
setup() {
  ROOT="$(cd "$(dirname "$BATS_TEST_FILENAME")/../.." && pwd)"
  GATE="$ROOT/platform/scripts/aws-wine-diary-terraform.sh"
  export WD_TF_DIR="$BATS_TEST_TMPDIR/tf"
  export WD_TF_PLAN="$BATS_TEST_TMPDIR/tfplan"
  export WD_TF_APPROVAL="$BATS_TEST_TMPDIR/.approved"
  mkdir -p "$WD_TF_DIR"
  # a terraform stub on PATH so the positive path never touches AWS; it just records it was called
  export STUB_MARK="$BATS_TEST_TMPDIR/tf-ran"
  mkdir -p "$BATS_TEST_TMPDIR/bin"
  cat >"$BATS_TEST_TMPDIR/bin/terraform" <<STUB
#!/usr/bin/env bash
echo "terraform \$*" >> "$STUB_MARK"
exit 0
STUB
  chmod +x "$BATS_TEST_TMPDIR/bin/terraform"
  export PATH="$BATS_TEST_TMPDIR/bin:$PATH"
}

@test "AC2 NEGATIVE PROOF: apply with NO approved plan is refused (and never calls terraform)" {
  printf 'plan-bytes\n' >"$WD_TF_PLAN"   # a plan exists, but nobody approved it
  run bash "$GATE" apply
  [ "$status" -ne 0 ] || { echo "$output"; return 1; }
  [[ "$output" == *"no approved plan"* ]] || { echo "$output"; return 1; }
  [ ! -f "$STUB_MARK" ] || { echo "LEAK: terraform was called despite no approval"; return 1; }
}

@test "AC2 NEGATIVE PROOF: apply with an approval that does not match the current plan is refused" {
  printf 'plan-bytes-v1\n' >"$WD_TF_PLAN"
  bash "$GATE" approve "$(shasum -a 256 "$WD_TF_PLAN" | awk '{print $1}')"
  printf 'plan-bytes-v2-changed\n' >"$WD_TF_PLAN"   # plan changed after approval
  run bash "$GATE" apply
  [ "$status" -ne 0 ] || { echo "$output"; return 1; }
  [[ "$output" == *"changed since approval"* ]] || { echo "$output"; return 1; }
  [ ! -f "$STUB_MARK" ] || { echo "LEAK: terraform was called on a stale approval"; return 1; }
}

@test "AC2 NEGATIVE PROOF: apply with no plan file at all is refused" {
  run bash "$GATE" apply
  [ "$status" -ne 0 ] || { echo "$output"; return 1; }
  [[ "$output" == *"no plan file"* ]] || { echo "$output"; return 1; }
}

@test "AC2 positive: apply with a matching approved plan proceeds to terraform apply" {
  printf 'plan-bytes\n' >"$WD_TF_PLAN"
  bash "$GATE" approve "$(shasum -a 256 "$WD_TF_PLAN" | awk '{print $1}')"
  run bash "$GATE" apply
  [ "$status" -eq 0 ] || { echo "$output"; return 1; }
  grep -q "terraform .*apply" "$STUB_MARK" || { echo "terraform apply was not invoked"; cat "$STUB_MARK" 2>/dev/null; return 1; }
}

@test "AC2 approve requires a hash argument" {
  run bash "$GATE" approve
  [ "$status" -ne 0 ] || { echo "$output"; return 1; }
  [[ "$output" == *"need the plan sha256"* ]] || { echo "$output"; return 1; }
}
