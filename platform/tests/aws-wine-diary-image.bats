#!/usr/bin/env bats
# @test-type: unit
# @domain: tests
# Covers: platform/scripts/aws-wine-diary-image.sh
# #5125 AC3 — the box boots from a prebuilt image; no on-box compile. All hermetic (aws stubbed):
#   - resolve with NO prebuilt image REFUSES instead of compiling (the NEGATIVE PROOF)
#   - resolve with a prebuilt image prints its AMI id (the boot path's input)
#   - bake calls ec2 create-image from the box (the snapshot)
#   - the boot path (image.sh, walk.sh) contains NO cargo/rustup compile — compile lives only in the
#     one-time provision that seeds the bake, never in the boot (a grep guard, so "no compile" is proven)
# Live start-to-ready <5 min is measured in cicd; here we prove the refuse-not-compile contract.
setup() {
  ROOT="$(cd "$(dirname "$BATS_TEST_FILENAME")/../.." && pwd)"
  IMG="$ROOT/platform/scripts/aws-wine-diary-image.sh"
  WALK="$ROOT/platform/scripts/aws-wine-diary-walk.sh"
  # aws stub: prints whatever $AWS_OUT holds, records the subcommand; never touches AWS or cargo
  export AWS_OUT_FILE="$BATS_TEST_TMPDIR/aws-out"
  export AWS_CALLS="$BATS_TEST_TMPDIR/aws-calls"
  export CARGO_MARK="$BATS_TEST_TMPDIR/cargo-ran"
  mkdir -p "$BATS_TEST_TMPDIR/bin"
  cat >"$BATS_TEST_TMPDIR/bin/aws" <<STUB
#!/usr/bin/env bash
echo "aws \$*" >> "$AWS_CALLS"
cat "$AWS_OUT_FILE" 2>/dev/null || echo "None"
STUB
  cat >"$BATS_TEST_TMPDIR/bin/cargo" <<STUB
#!/usr/bin/env bash
echo "cargo \$*" >> "$CARGO_MARK"
STUB
  chmod +x "$BATS_TEST_TMPDIR/bin/aws" "$BATS_TEST_TMPDIR/bin/cargo"
  export PATH="$BATS_TEST_TMPDIR/bin:$PATH"
}

@test "AC3 NEGATIVE PROOF: resolve with no prebuilt image REFUSES (never compiles)" {
  printf 'None\n' >"$AWS_OUT_FILE"
  run bash "$IMG" resolve
  [ "$status" -ne 0 ] || { echo "$output"; return 1; }
  [[ "$output" == *"no prebuilt image"* ]] || { echo "$output"; return 1; }
  [ ! -f "$CARGO_MARK" ] || { echo "LEAK: cargo was invoked instead of refusing"; return 1; }
}

@test "AC3 resolve with a prebuilt image prints its AMI id" {
  printf 'ami-0abc123\n' >"$AWS_OUT_FILE"
  run bash "$IMG" resolve
  [ "$status" -eq 0 ] || { echo "$output"; return 1; }
  [[ "$output" == *"ami-0abc123"* ]] || { echo "$output"; return 1; }
}

@test "AC3 bake snapshots the box via ec2 create-image" {
  printf 'ami-0newbaked\n' >"$AWS_OUT_FILE"
  run bash "$IMG" bake
  [ "$status" -eq 0 ] || { echo "$output"; return 1; }
  [[ "$output" == *"ami-0newbaked"* ]] || { echo "$output"; return 1; }
  grep -q "ec2 create-image" "$AWS_CALLS" || { echo "create-image not called"; cat "$AWS_CALLS"; return 1; }
}

@test "AC3 guard: the boot path (image.sh, walk.sh) has NO on-box compile" {
  # the box boots from the baked AMI; compile belongs only to the one-time provision that seeds it.
  # Strip full-line comments first, else the grep matches this file's own prose about cargo (#3725).
  compile=$(cat "$IMG" "$WALK" | grep -vE '^[[:space:]]*#' \
    | grep -nE 'cargo build|cargo install|rustup|npm (ci|install|run build)' || true)
  [ -z "$compile" ] || { echo "on-box compile in boot path:"; echo "$compile"; return 1; }
}
