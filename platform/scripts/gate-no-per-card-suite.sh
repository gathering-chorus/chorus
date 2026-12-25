#!/usr/bin/env bash
# @domain: tests
# gate-no-per-card-suite.sh (#5128 AC1) — a NEW test file named for a card is refused.
#
# Jeff, 2026-12-15: "We don't want tests that are organized, like literally
# implemented for a card. That is an anti-pattern, 100%. I want the card's
# behavior to be covered by a test. That doesn't mean I want a test suite per
# card." A card's behavior is proven by ADDING a case to the existing domain or
# test-type suite it touches — never by creating a new `<card>-*.bats` (or
# `<card>-*.test.sh|ts|rs`) that exists only for that card. #4720's four per-AC
# files (split from one) are the live specimen this gate stops.
#
#   gate-no-per-card-suite.sh staged      # test files ADDED in the index
#   gate-no-per-card-suite.sh <file>...   # explicit files
#
# Only ADDED files are checked — the card-numbered suites already in the tree are
# grandfathered (this is going-forward hygiene, not a mass rename). Exit 0 = no new
# per-card suite; 1 = one was added. A file that must carry a card prefix for a real
# reason declares it in-file: `per-card-suite: exempt — <reason>`.
set -u
REPO="$(git rev-parse --show-toplevel 2>/dev/null || pwd)"
cd "$REPO" || exit 0

if [ "${1:-}" = "staged" ]; then
  files=$(git diff --cached --name-only --diff-filter=A)
else
  files=$(printf '%s\n' "$@")
fi

# A per-card test file: basename begins with a card-number prefix (<digits>-) AND
# is a test file (.bats, or *.test.{sh,ts,rs}).
offenders=""
while IFS= read -r f; do
  [ -n "$f" ] || continue
  base=$(basename -- "$f")
  case "$base" in
    [0-9]*-*.bats|[0-9]*-*.test.sh|[0-9]*-*.test.ts|[0-9]*-*.test.rs) ;;
    *) continue ;;
  esac
  # require the digits are followed by '-' (a card prefix, not a file that merely
  # starts with a number for another reason)
  printf '%s' "$base" | grep -Eq '^[0-9]+-' || continue
  # in-file exemption escape hatch
  if [ -f "$f" ] && grep -q 'per-card-suite: exempt' "$f" 2>/dev/null; then
    continue
  fi
  offenders="$offenders $f"
done <<EOF
$files
EOF

offenders=$(printf '%s\n' $offenders | sed '/^$/d')
[ -z "$offenders" ] && exit 0

echo "per-card-suite: a NEW test file is named for a card — extend an existing domain or test-type suite instead (#5128):" >&2
printf '  %s\n' $offenders >&2
echo "  Add your case to the domain/module suite the card touches; name a genuinely new suite by its domain, not its card." >&2
echo "  (A real exception declares in-file:  # per-card-suite: exempt — <reason>)" >&2
exit 1
