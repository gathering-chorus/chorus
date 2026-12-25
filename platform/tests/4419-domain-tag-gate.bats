#!/usr/bin/env bats
# @test-type: unit — a fixture git repo and the werk's crawler; no live service
# @domain: tests
# @card: 4419 · owner: kade
# What Jeff sees: a new file with no domain cannot be committed, so a card that
# touches it can always find its tests by domain.

REPO="$(cd "$(dirname "$BATS_TEST_FILENAME")/../.." && pwd)"
GATE="$REPO/platform/scripts/gate-domain-tag.sh"
CRAWL="$REPO/target/$(id -un)/release/chorus-crawl"

setup() {
  T="$(mktemp -d)"; git -C "$T" init -q .
  export DOMAIN_TAG_CRAWL="$CRAWL" CHORUS_VALID_DOMAINS="tests,messages,code"
}
teardown() { rm -rf "$T"; }

# #5128 — the crawler skip is per-test, not file-wide: the per-card-suite gate
# tests below need no crawler, so they must RUN (and be provable), never skip
# because an unrelated binary isn't built.
need_crawl() { [ -x "$CRAWL" ] || skip "chorus-crawl not built at $CRAWL"; }

@test "NEGATIVE PROOF — a new untagged file is refused and named" {
  need_crawl
  mkdir -p "$T/lib"; printf 'export const x = 1;\n' > "$T/lib/orphan.ts"
  git -C "$T" add lib/orphan.ts
  run bash -c "cd '$T' && '$GATE' staged"
  [ "$status" -eq 1 ] || return 1
  [[ "$output" == *"lib/orphan.ts"* ]] || return 1
}

@test "the same file with an @domain header passes" {
  need_crawl
  mkdir -p "$T/lib"; printf '// @domain: messages\nexport const x = 1;\n' > "$T/lib/tagged.ts"
  git -C "$T" add lib/tagged.ts
  run bash -c "cd '$T' && '$GATE' staged"
  [ "$status" -eq 0 ] || return 1
}

@test "only ADDED code files are checked — docs and edits to old files pass" {
  need_crawl
  printf '# notes\n' > "$T/README.md"
  git -C "$T" add README.md
  run bash -c "cd '$T' && '$GATE' staged"
  [ "$status" -eq 0 ] || return 1
}

@test "with no crawler that answers, the gate says so and lets the commit through" {
  mkdir -p "$T/lib"; printf 'export const x = 1;\n' > "$T/lib/orphan.ts"
  git -C "$T" add lib/orphan.ts
  run bash -c "cd '$T' && DOMAIN_TAG_CRAWL=/usr/bin/false PATH=/usr/bin:/bin '$GATE' staged"
  [ "$status" -eq 0 ] || return 1
  [[ "$output" == *"not checked"* ]] || return 1
}

@test "the pre-commit hook runs the gate" {
  grep -q 'gate-domain-tag.sh" staged' "$REPO/platform/hooks/pre-commit" || return 1
}

# #5128 AC1 — a card's tests extend an existing domain/module suite; a NEW test
# file named for a card (<card>-*.bats) is refused at the commit. The gate is
# gate-no-per-card-suite.sh, wired into the same pre-commit hook.
PCS="$REPO/platform/scripts/gate-no-per-card-suite.sh"

@test "new_per_card_suite_rejected" {
  # NEGATIVE PROOF (#3734): a newly ADDED <card>-*.bats is refused and NAMED, while a
  # new suite named by its domain (not a card) passes — so the gate separates the two
  # states it exists to tell apart (per-card file vs domain suite), not just "a new file".
  mkdir -p "$T/platform/tests"
  printf '#!/usr/bin/env bats\n@test "x" { true; }\n' > "$T/platform/tests/5128-foo.bats"
  git -C "$T" add platform/tests/5128-foo.bats
  run bash -c "cd '$T' && '$PCS' staged"
  [ "$status" -eq 1 ] || return 1
  [[ "$output" == *"5128-foo.bats"* ]] || return 1

  # POSITIVE: a domain-named new suite is NOT a per-card file — it passes.
  printf '#!/usr/bin/env bats\n@test "y" { true; }\n' > "$T/platform/tests/widget-behavior.bats"
  git -C "$T" rm --cached -q platform/tests/5128-foo.bats
  git -C "$T" add platform/tests/widget-behavior.bats
  run bash -c "cd '$T' && '$PCS' staged"
  [ "$status" -eq 0 ] || return 1

  # #5128 (quality gate) — the gate names four file types; prove the .test.ts and
  # .test.sh arms can each go RED too, not only .bats (an arm with no proof is a
  # hollow claim, #3734). Each: a card-named file blocked and named.
  git -C "$T" rm --cached -q platform/tests/widget-behavior.bats
  printf '// @domain: tests\nit("x", () => {});\n' > "$T/platform/tests/5128-foo.test.ts"
  git -C "$T" add platform/tests/5128-foo.test.ts
  run bash -c "cd '$T' && '$PCS' staged"
  [ "$status" -eq 1 ] || return 1
  [[ "$output" == *"5128-foo.test.ts"* ]] || return 1

  git -C "$T" rm --cached -q platform/tests/5128-foo.test.ts
  printf '# @domain: tests\necho x\n' > "$T/platform/tests/5128-foo.test.sh"
  git -C "$T" add platform/tests/5128-foo.test.sh
  run bash -c "cd '$T' && '$PCS' staged"
  [ "$status" -eq 1 ] || return 1
  [[ "$output" == *"5128-foo.test.sh"* ]] || return 1

  # POSITIVE for the suffix convention: a domain-named .test.ts (no card prefix) passes.
  git -C "$T" rm --cached -q platform/tests/5128-foo.test.sh
  printf '// @domain: tests\nit("x", () => {});\n' > "$T/platform/tests/widget.test.ts"
  git -C "$T" add platform/tests/widget.test.ts
  run bash -c "cd '$T' && '$PCS' staged"
  [ "$status" -eq 0 ] || return 1
}

@test "an in-file exemption lets a card-named test through, with a reason" {
  mkdir -p "$T/platform/tests"
  printf '#!/usr/bin/env bats\n# per-card-suite: exempt — legacy migration shim\n@test "z" { true; }\n' > "$T/platform/tests/9999-legacy.bats"
  git -C "$T" add platform/tests/9999-legacy.bats
  run bash -c "cd '$T' && '$PCS' staged"
  [ "$status" -eq 0 ] || return 1
}

@test "the pre-commit hook runs the per-card-suite gate" {
  # the gate is BUILT and WIRED (the #3677 lesson: a gate invoked nowhere protects nothing)
  grep -q 'gate-no-per-card-suite.sh" staged' "$REPO/platform/hooks/pre-commit" || return 1
}
