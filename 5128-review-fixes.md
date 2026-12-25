# #5128 — demo review findings, fixed (run 3 red → fixed for run 4)

**Commit on the werk branch:** `c659babade0e955e06318dc2cf5861ea5dfe5eb0` (12 files)
Built on the run-3 commit `80c2a9307`; squashed into one.

## FIXED (werk)

1. **gate-no-per-card-suite.sh** — catch renames too (`--diff-filter=ACR`, not just added);
   the exemption now reads the **staged blob** (not the working tree) and must carry a
   **reason** after the marker; card prefix is **3+ digits** (`01-setup.bats` no longer
   caught); dropped the dead `.test.rs` arm (matched nothing); offenders quoted safely.
2. **4419-domain-tag-gate.bats** — `need_crawl()` is now **wired into the 3 crawler tests**
   (it was defined but called nowhere, so those tests ran with no crawler — the code AND
   arch finding); added `.test.ts` and `.test.sh` negative proofs so each gate arm is
   proven, not only `.bats` (the quality finding).
3. **4459-claudemd-gen-stamp.bats** — the tautological negative proof (`grep -v` the phrase
   then assert `grep` misses it — true for any input) replaced with a **hand-written
   guidance-absent fixture**; the check is shown to go red on it and green on the real
   fragment (#3734).
4. **werk-demo `unrelated_checks`** — raw substring case match → **whole-token match**
   (`case_in_file`), so a comment word or a fragment of a longer case name no longer counts
   as proof; added a negative proof for the substring case.
5. **borg-prove `intake`** — the uniqueness key now **includes the expect**, agreeing with
   werk-demo's `ac_check_problems`; two AC with different http/sparql expectations on one
   target no longer collide at pull.
6. **borg-prove query** — the case is matched by its **label after `| json`**, not a raw
   line prefilter; a case name holding a quote or backslash no longer drops its own event.

**Suites green by hand:** borg-prove 24, werk-demo 84 lib + all integration (ac_checks 9/9,
ac_item 9/9 incl. the new substring proof), bats 4419 8/8 (crawler built), 4459 4/4;
bats-hollow-checks 0; clippy-ratchet PASS.

## JUDGED FALSE / NOTED (with reason)

- **"gate should also catch the `<name>_<card>.rs` form"** — that suffix form IS the repo's
  standard integration-suite naming (`ac_checks_4889.rs`, `card_ac_lines_4760.rs`). Matching
  it would over-block legitimate domain suites. The gate targets the card-**prefix** form by
  design.
- **"bare multi-word case name breaks"** — the documented form is file-then-case (file
  first); the single-token file-or-case match is kept; a bare multi-word case with no file
  is undocumented and unused. Low risk, left as-is.
- **"case-exists guard lets a pre-existing case count as proof"** — matches AC2's own
  wording ("the named case must exist and have run green") — existence, not newness.
- **full borg-prove/werk-demo parser dedup** — the divergence that mattered (the expect in
  the key) is fixed; a one-parser cross-crate refactor is out of scope for this fix.

## AC 0/3 — NOT a werk edit, it is the card's AC

Each AC's `check:` names only the file, so any test in the file satisfies it. Append the
case the AC text already names ("Proven by case X"):

```
AC1  check: test platform/tests/4419-domain-tag-gate.bats new_per_card_suite_rejected
AC2  check: test platform/services/werk-demo/tests/ac_checks_4889.rs two_ac_different_cases_one_file_pass
AC3  check: test platform/tests/4459-claudemd-gen-stamp.bats fragment_and_werk_test_docs_say_extend_existing
```

Owner is me, but it is your authoring lane. I can apply it on your go. **Without it, run 4
stays AC 0/3 at demo-validate.**

## Run 4

Not started (per your instruction). It will also need a fresh `card.check.passed` receipt
because HEAD moved past the run-3 receipt.
