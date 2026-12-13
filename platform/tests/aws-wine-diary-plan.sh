#!/usr/bin/env bash
# @domain: tests
# @test-type: unit
# #5115 AC1 — the one-page plan Jeff reads before anything is created in AWS. Scope (Jeff 14:08):
# a mostly-off, on-demand CAN-run proof, no cut-over. The plan must carry: monthly cost in dollars,
# the server size, what runs on demand (start -> sign in -> list bottles -> stop), the data copied
# for the test, and that Library stays live (no cut-over). This gates the doc's content.
# Covers: designing/docs/aws-wine-diary-plan.md
set -uo pipefail

SCRIPT_DIR="$(cd "$(dirname "$0")" && pwd)"
ROOT="$SCRIPT_DIR/../.."
DOC="$ROOT/designing/docs/aws-wine-diary-plan.md"

# Print "missing:<fields>" and return 1 if any required AC1 field is absent from <doc>; else rc 0.
plan_missing_fields() {
  local d="$1" miss=""
  [ -f "$d" ] || { echo "no-such-doc"; return 1; }
  { grep -qiE 'monthly cost' "$d" && grep -qE '\$[0-9]|[0-9]+\.[0-9]{2}' "$d" && grep -qiE 'month' "$d"; } || miss="$miss cost-dollars"
  { grep -qiE 'server size' "$d" && grep -qiE 't4g|ec2' "$d" && grep -qiE '[0-9]+ ?GB' "$d"; } || miss="$miss server-size"
  { grep -qiE 'on demand' "$d" && grep -qiE 'sign in' "$d" && grep -qiE 'list bottles' "$d" && grep -qiE 'stop' "$d"; } || miss="$miss on-demand-run"
  { grep -qiE 'copied|copy' "$d" && grep -qiE 'dump' "$d" && grep -qiE 'photos' "$d"; } || miss="$miss data-copied"
  { grep -qiE 'no cut-over' "$d" && grep -qiE 'Library' "$d" && grep -qiE 'live|unaffected' "$d"; } || miss="$miss library-untouched"
  { grep -qiE 'no aws changes|before anything is created in aws' "$d"; } || miss="$miss no-aws-assertion"
  miss="${miss# }"
  [ -z "$miss" ] || { echo "missing:$miss"; return 1; }
}

fail=0
pass() { echo "ok - $1"; }
die()  { echo "FAIL - $1"; fail=1; }

# 1) the real plan carries every AC1 field
if out=$(plan_missing_fields "$DOC"); then pass "plan has all AC1 fields"; else die "plan incomplete ($out)"; fi

T=$(mktemp -d); trap 'rm -rf "$T"' EXIT

# 2) NEGATIVE PROOF A: a plan with no dollar cost must fail, by name
sed -E 's/\$[0-9][0-9.]*//g; s/[0-9]+\.[0-9][0-9]//g' "$DOC" | grep -viE 'monthly cost' > "$T/no-cost.md"
if out=$(plan_missing_fields "$T/no-cost.md"); then
  die "NP cost: a plan with no dollar cost passed"
else
  case "$out" in *cost-dollars*) pass "NP: plan with no dollar cost fails ($out)";; *) die "NP cost: failed for the wrong reason ($out)";; esac
fi

# 3) NEGATIVE PROOF B: a plan missing the no-cut-over safety statement must fail, by name
grep -viE 'no cut-over' "$DOC" > "$T/no-safety.md"
if out=$(plan_missing_fields "$T/no-safety.md"); then
  die "NP library: a plan with no cut-over statement passed"
else
  case "$out" in *library-untouched*) pass "NP: plan missing the no-cut-over statement fails ($out)";; *) die "NP library: failed for the wrong reason ($out)";; esac
fi

# 4) NEGATIVE PROOF C: a missing doc must fail loudly, never pass vacuously
if plan_missing_fields "$T/does-not-exist.md" >/dev/null 2>&1; then die "NP absent: a missing plan passed"; else pass "NP: a missing plan doc fails"; fi

[ "$fail" = 0 ] && echo "PASS all" || echo "FAILED"
exit "$fail"
