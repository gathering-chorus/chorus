#!/usr/bin/env bats
# @test-type: e2e
# @domain: tests
# Covers: platform/terraform/wine-diary/main.tf
# Covers: platform/terraform/wine-diary/versions.tf
# Covers: platform/terraform/wine-diary/variables.tf
# Covers: platform/terraform/wine-diary/.terraform.lock.hcl
# Covers: platform/terraform/wine-diary/.gitignore
# #5125 AC1 — the Wine Diary AWS resources are declared in Terraform and `terraform plan` against
# the live account shows NO changes (state imported via import {} blocks, nothing recreated).
#
# Hermetic (always): the config is well-formed — `terraform fmt -check` and `terraform validate`.
# Live (RUN_LIVE_AWS=1, only the card's cicd as jeffbridwell): `terraform plan -detailed-exitcode`
# must exit 0 (no changes). Exit 2 means the config does not match the live resources — that is the
# AC1 failure, and it is also the NEGATIVE PROOF: a drifted/recreated resource makes plan exit 2.
# SKIPs otherwise so no AWS call runs on the nightly.
setup() {
  ROOT="$(cd "$(dirname "$BATS_TEST_FILENAME")/../.." && pwd)"
  TF_DIR="$ROOT/platform/terraform/wine-diary"
  command -v terraform >/dev/null || skip "terraform not installed"
}

@test "AC1 hermetic: the Terraform is canonically formatted (fmt -check)" {
  run terraform -chdir="$TF_DIR" fmt -check -recursive
  [ "$status" -eq 0 ] || { echo "$output"; echo "run: terraform -chdir=$TF_DIR fmt -recursive"; return 1; }
}

@test "AC1 hermetic: the Terraform validates (well-formed, resolvable refs)" {
  run terraform -chdir="$TF_DIR" init -backend=false -input=false
  [ "$status" -eq 0 ] || { echo "$output"; return 1; }
  run terraform -chdir="$TF_DIR" validate
  [ "$status" -eq 0 ] || { echo "$output"; return 1; }
}

@test "AC1 live: terraform plan against the live account shows NO changes (import to clean)" {
  [ "${RUN_LIVE_AWS:-}" = "1" ] || skip "RUN_LIVE_AWS unset — no AWS call (nightly safety)"
  # discover the box by its Project tag (not pinned to one hard-coded instance id), falling back
  # to the known box; then read its live image + vpc so the config matches the live resources
  box=$(aws ec2 describe-instances --filters Name=tag:Project,Values=wine-diary-test \
    --query 'Reservations[0].Instances[0].InstanceId' --output text 2>/dev/null)
  [ -n "$box" ] && [ "$box" != None ] || box=i-0bda1b28730bbfa47
  read -r ami vpc < <(aws ec2 describe-instances --instance-ids "$box" \
    --query 'Reservations[0].Instances[0].[ImageId,VpcId]' --output text)
  acct=$(aws sts get-caller-identity --query Account --output text)
  sg=$(aws ec2 describe-security-groups --filters "Name=vpc-id,Values=$vpc" "Name=group-name,Values=default" \
    --query 'SecurityGroups[0].GroupId' --output text)
  [ -n "$ami" ] && [ -n "$vpc" ] && [ -n "$acct" ] && [ -n "$sg" ] || { echo "could not discover live ids (ami=$ami vpc=$vpc acct=$acct sg=$sg)"; return 1; }
  v=(-var "account_id=$acct" -var "box_ami=$ami" -var "vpc_id=$vpc")
  terraform -chdir="$TF_DIR" init -input=false >/dev/null || { echo "init failed"; return 1; }
  # the 5 import{} blocks adopt their resources on plan; budget + default SG have no static id, so
  # import them imperatively here (|| true: already-in-state on a re-run is fine)
  terraform -chdir="$TF_DIR" import -input=false "${v[@]}" aws_budgets_budget.monthly "$acct:wine-diary-test-budget" 2>/dev/null || true
  terraform -chdir="$TF_DIR" import -input=false "${v[@]}" aws_default_security_group.default "$sg" 2>/dev/null || true
  # -detailed-exitcode: 0 = no changes (AC1 pass), 2 = changes present (fail), 1 = error
  run terraform -chdir="$TF_DIR" plan -detailed-exitcode -input=false "${v[@]}"
  [ "$status" -eq 0 ] || { echo "plan is NOT clean (exit $status — 2=changes present, nothing should change):"; echo "$output"; return 1; }
}

@test "AC1 NEGATIVE PROOF: a config that omits the import makes plan non-clean (exit 2)" {
  [ "${RUN_LIVE_AWS:-}" = "1" ] || skip "RUN_LIVE_AWS unset — no AWS call (nightly safety)"
  # Prove the plan gate can go red: a self-contained scratch config that declares the bucket WITHOUT
  # importing it must show a create (exit 2), never a clean 0. 0 here would mean the gate is hollow.
  tmp="$BATS_TEST_TMPDIR/np"; mkdir -p "$tmp"
  cat > "$tmp/main.tf" <<'TF'
terraform { required_providers { aws = { source = "hashicorp/aws" } } }
provider "aws" { region = "us-east-1" }
resource "aws_s3_bucket" "np" { bucket = "wine-diary-test-backups" }
TF
  terraform -chdir="$tmp" init -input=false >/dev/null || { echo "init failed"; return 1; }
  run terraform -chdir="$tmp" plan -detailed-exitcode -input=false
  # exit 2 = changes present (the un-imported bucket wants creating). 0 would mean the gate is hollow.
  [ "$status" -eq 2 ] || { echo "expected exit 2 (changes present), got $status:"; echo "$output"; return 1; }
}
