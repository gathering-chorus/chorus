#!/usr/bin/env bats
# @test-type: unit — reads the Start's own on-box steps; no AWS, no box.
# @domain: tests
# @card: #5153
# @owner: wren
# Covers: platform/scripts/aws-wine-diary-share.sh
# #5153 AC3 (Jeff 12-22 09:41 "still have css interactions in sign-in"): on AWS the sign-in shows the
# Wine Diary's own pages, as Library does. Library gets them from the sign-in gate in front of its
# sign-in server (shared-security bin/gate.js); the AWS box had the sign-in server bare. The Start now
# runs the same gate: CSS on a socket only the gate reaches, the gate on :13612 behind the shim, told
# the path the worker forwards (/wine-diary-aws/id), and the Start fails if the page a browser gets is
# not the Wine Diary's (the live arm of share.bats runs that step on the real box).
# NEGATIVE PROOF: a Start without the gate, without the prefix, or without the page check fails here.

SHARE="${BATS_TEST_DIRNAME}/../scripts/aws-wine-diary-share.sh"

# the checks, run against a given copy of the Start (so a mutant can be checked the same way)
check() {
  local f="$1"
  grep -q -- '--socket /opt/wine-diary/css/css.sock' "$f" || { echo "CSS is not on the socket"; return 1; }
  grep -q 'ExecStart=/usr/bin/env node /opt/wine-diary/gate/bin/gate.js' "$f" || { echo "no gate unit"; return 1; }
  grep -q 'Environment=GATE_PORT=13612' "$f" || { echo "the gate is not where the shim forwards"; return 1; }
  grep -q 'Environment=GATE_PREFIX=/wine-diary-aws/id$' "$f" || { echo "the gate is not told the forwarded path"; return 1; }
  grep -q 'Environment=GATE_CSS_SOCKET=/opt/wine-diary/css/css.sock' "$f" || { echo "the gate does not reach CSS's socket"; return 1; }
  grep -q 'const T=13612' "$f" || { echo "the shim does not forward to the gate"; return 1; }
  grep -q "grep -q 'Sign in to the Wine Diary'" "$f" || { echo "the Start does not check the page a browser gets"; return 1; }
}

@test "#5153 AC3: the Start runs the sign-in gate in front of the box's sign-in server, at the forwarded path" {
  run check "$SHARE"
  [ "$status" -eq 0 ] || { echo "$output"; return 1; }
}

@test "#5153 AC3: the gate ships from shared-security HEAD in the uploaded source (never a hand copy)" {
  grep -q 'tar xzf "\\$t/src.tgz" -C "\\$t/s" ./_vendor/shared-security' "$SHARE" || { echo "the gate is not taken from the uploaded source"; return 1; }
  grep -q 'git -C "$SECURITY_SRC" archive --format=tar HEAD bin/gate.js pages' "${BATS_TEST_DIRNAME}/../scripts/aws-wine-diary-upload-inputs.sh" \
    || { echo "upload-inputs does not ship the committed gate"; return 1; }
}

mutant() { sed "$1" "$SHARE" > "$BATS_TEST_TMPDIR/m.sh"; ! cmp -s "$SHARE" "$BATS_TEST_TMPDIR/m.sh" || { echo "mutant not made: $1"; return 2; }; }

@test "#5153 AC3 NEGATIVE PROOF: a Start without the gate's prefix fails the check" {
  mutant '/Environment=GATE_PREFIX=/d' || return 1
  run check "$BATS_TEST_TMPDIR/m.sh"
  [ "$status" -ne 0 ] && [[ "$output" == *"forwarded path"* ]] || { echo "$output"; return 1; }
}

@test "#5153 AC3 NEGATIVE PROOF: a Start that leaves CSS on a port (the bare sign-in server) fails the check" {
  mutant 's#--socket /opt/wine-diary/css/css.sock#-p 13612#' || return 1
  run check "$BATS_TEST_TMPDIR/m.sh"
  [ "$status" -ne 0 ] && [[ "$output" == *"socket"* ]] || { echo "$output"; return 1; }
}

@test "#5153 AC3 NEGATIVE PROOF: a Start that never checks the page a browser gets fails the check" {
  mutant "s#grep -q 'Sign in to the Wine Diary'#true#" || return 1
  run check "$BATS_TEST_TMPDIR/m.sh"
  [ "$status" -ne 0 ] && [[ "$output" == *"checks the page"* || "$output" == *"check the page"* ]] || { echo "$output"; return 1; }
}
