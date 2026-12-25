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
# Checked: files ADDED in the index, AND files RENAMED into a card-numbered name
# (a rename that introduces the name is an addition of it, so it is caught too —
# #5128 code review). A card-numbered suite already tracked under that same name is
# grandfathered: going-forward hygiene, not a mass rename. Exit 0 = no new per-card
# suite; 1 = one was added. A file that must carry a card prefix for a real reason
# declares it in-file: `per-card-suite: exempt — <reason>`.
set -u
REPO="$(git rev-parse --show-toplevel 2>/dev/null || pwd)"
cd "$REPO" || exit 0

mode="${1:-}"
if [ "$mode" = "staged" ]; then
  # #5128 (code review) — ACR, not A alone: a per-card name introduced by a RENAME
  # of an existing file is an addition of that name and must be caught too.
  files=$(git diff --cached --name-only --diff-filter=ACR)
else
  files=$(printf '%s\n' "$@")
fi

# read a candidate's bytes: in `staged` mode the STAGED blob (what the commit will
# carry — an unstaged edit must not grant an exemption), otherwise the working tree.
read_content() {
  if [ "$mode" = "staged" ]; then
    git show ":$1" 2>/dev/null
  elif [ -f "$1" ]; then
    cat -- "$1" 2>/dev/null
  fi
}

# A per-card test file: basename begins with a CARD-NUMBER prefix (3 TO 5 digits
# then '-') AND is a test file (.bats, or *.test.{sh,ts}). The 3..5-digit bound is
# deliberate: a 1-2 digit ordinal (01-setup, 12-foo) and an 8-digit date
# (20261225-foo) are NOT cards, and both are excluded by it. Rust integration tests
# use the suffix form `<name>_<card>.rs`, which IS the repo's domain-suite
# convention — not a per-card prefix — so it is deliberately not matched here.
offenders=()
while IFS= read -r f; do
  [ -n "$f" ] || continue
  base=$(basename -- "$f")
  case "$base" in
    [0-9]*-*.bats|[0-9]*-*.test.sh|[0-9]*-*.test.ts) ;;
    *) continue ;;
  esac
  # 3..5 digits: excludes a 1-2 digit ordinal AND an 8-digit date (see above).
  printf '%s' "$base" | grep -Eq '^[0-9]{3,5}-' || continue
  # in-file exemption escape hatch — must declare a REASON after the marker: a
  # separator THEN at least one alphanumeric character. A bare `exempt`, or a marker
  # followed only by punctuation, is not an exemption.
  if read_content "$f" | grep -Eq 'per-card-suite: exempt[^[:alnum:]]+[[:alnum:]]'; then
    continue
  fi
  offenders+=("$f")
done <<EOF
$files
EOF

[ "${#offenders[@]}" -eq 0 ] && exit 0

echo "per-card-suite: a NEW test file is named for a card — extend an existing domain or test-type suite instead (#5128):" >&2
for o in "${offenders[@]}"; do printf '  %s\n' "$o" >&2; done
echo "  Add your case to the domain/module suite the card touches; name a genuinely new suite by its domain, not its card." >&2
echo "  (A real exception declares in-file:  # per-card-suite: exempt — <reason>)" >&2
exit 1
