// @test-type: unit
// @domain: code
// #4760 — borg-prove reads each AC from the card itself (src/lib checks_from_card):
// an AC line carries its own check (`check: <kind> <target> [expect]`), so the
// data exists when the card is written and is never copied into CardAC rows.
// A line with no check judges unmeasured and fails intake, naming the line.
use borg_prove::*;

const DESC: &str = "## Experience
Jeff sees the land prove itself.

## AC
- [ ] pulse answers  check: http /health 200
- [x] the store has no CardAC  check: sparql ASK { ?a a <https://jeffbridwell.com/chorus#CardAC> } false
- [ ] the parser reads lines  check: test platform/services/borg-prove/tests/card_ac_lines_4760.rs
- [ ] Jeff likes it

## Notes
- [ ] not an AC: outside the AC section  check: http /nope 200
";

#[test]
fn each_ac_line_in_the_ac_section_becomes_one_check_in_card_order() {
    let cs = checks_from_card(4760, DESC);
    assert_eq!(cs.len(), 4, "{cs:?}");
    let names: Vec<&str> = cs.iter().map(|c| c.ac.as_str()).collect();
    assert_eq!(names, ["ac-4760-1", "ac-4760-2", "ac-4760-3", "ac-4760-4"]);
    assert_eq!(cs[0].statement, "pulse answers");
}

#[test]
fn the_check_part_gives_kind_target_and_expect() {
    let cs = checks_from_card(4760, DESC);
    assert_eq!((cs[0].kind.as_str(), cs[0].target.as_str(), cs[0].expect.as_str()), ("http", "/health", "200"));
    assert_eq!(cs[1].kind, "sparql");
    assert_eq!(cs[1].target, "ASK { ?a a <https://jeffbridwell.com/chorus#CardAC> }");
    assert_eq!(cs[1].expect, "false");
    // a test check passes when the test's latest result is pass
    assert_eq!((cs[2].kind.as_str(), cs[2].expect.as_str()), ("test", "pass"));
    assert_eq!(cs[2].target, "platform/services/borg-prove/tests/card_ac_lines_4760.rs");
}

#[test]
fn an_http_check_with_no_expect_wants_200() {
    let cs = checks_from_card(1, "## AC\n- [ ] up  check: http /health\n");
    assert_eq!(cs[0].expect, "200");
}

// NEGATIVE PROOF: an AC with no check is never met, and intake names it
#[test]
fn an_ac_line_with_no_check_is_unmeasured_and_refused_at_intake() {
    let cs = checks_from_card(4760, DESC);
    assert_eq!(cs[3].kind, "none");
    assert_eq!(judge(&cs[3], &Some("anything".into())).word(), "unmeasured");
    let errs = intake(&cs).unwrap_err();
    assert_eq!(errs.len(), 1, "{errs:?}");
    assert!(errs[0].contains("ac-4760-4") && errs[0].contains("Jeff likes it"), "{errs:?}");
}

// NEGATIVE PROOF: intake must go red on a card with no AC lines at all
#[test]
fn a_card_with_no_ac_lines_is_refused_at_intake() {
    let cs = checks_from_card(9, "## Experience\nno AC here\n");
    assert!(cs.is_empty());
    let errs = intake(&cs).unwrap_err();
    assert!(errs[0].contains("no AC"), "{errs:?}");
}

// NEGATIVE PROOF: a failing check is not met, so the land's verdict is not Proven
#[test]
fn a_failing_ac_check_holds_the_verdict() {
    let cs = checks_from_card(4760, "## AC\n- [ ] up  check: http /health 200\n");
    let o = judge(&cs[0], &Some("503".into()));
    assert_eq!(o.word(), "not met");
    assert_ne!(verdict(&[(cs[0].clone(), o)]), "Proven");
}

// #5128 AC2 — the check UNIT is file+case, so two AC naming DIFFERENT cases in one shared
// suite file both pass intake (extend an existing suite, one case per AC).
#[test]
fn two_ac_naming_different_cases_in_one_file_pass_intake() {
    let cs = checks_from_card(5128, "## AC\n- [ ] a  check: test t/x.bats case_a\n- [ ] b  check: test t/x.bats case_b\n");
    assert_eq!(cs.len(), 2);
    assert_eq!(cs[0].target, "t/x.bats case_a");
    assert_eq!(cs[1].target, "t/x.bats case_b");
    assert!(intake(&cs).is_ok(), "{:?}", intake(&cs));
}

// #5128 AC2 NEGATIVE PROOF — same file AND case is one check for two AC: refused at intake,
// naming the AC it collides with. (If uniqueness truncated to the file, the pass-case above
// would red; if it ignored the case, this would pass — the two must be told apart.)
#[test]
fn negative_proof_two_ac_same_file_and_case_refused_at_intake() {
    let cs = checks_from_card(5128, "## AC\n- [ ] a  check: test t/x.bats case_a\n- [ ] b  check: test t/x.bats case_a\n");
    let errs = intake(&cs).unwrap_err();
    assert_eq!(errs.len(), 1, "{errs:?}");
    assert!(errs[0].contains("ac-5128-2") && errs[0].contains("test t/x.bats case_a") && errs[0].contains("ac-5128-1"), "{errs:?}");
}

// #5128 AC2 — an `after` check shares identity with the inner check it defers (told apart by
// the inner target, never by the word "after"): deferring the same file+case another AC proves
// now is still a collision; a different case is not.
#[test]
fn an_after_check_shares_its_inner_checks_identity_at_intake() {
    let same = checks_from_card(5128, "## AC\n- [x] a  check: test t/x.bats case_a\n- [ ] b  check: after test t/x.bats case_a\n");
    assert!(intake(&same).is_err(), "after-defer of the same file+case must collide");
    let diff = checks_from_card(5128, "## AC\n- [x] a  check: test t/x.bats case_a\n- [ ] b  check: after test t/x.bats case_b\n");
    assert!(intake(&diff).is_ok(), "{:?}", intake(&diff));
}

// a red AC's child card carries the parent's check on its one AC line, so the
// child passes intake at pull and proves the same thing (src/lib child_desc)
#[test]
fn a_child_card_carries_its_parents_check_and_passes_intake() {
    let parent = checks_from_card(4760, "## AC\n- [ ] up  check: http /health 200\n");
    let desc = child_desc(4760, &parent[0], &Outcome::NotMet("503".into()));
    let child = checks_from_card(4799, &desc);
    assert_eq!(child.len(), 1, "{desc}");
    assert_eq!((child[0].kind.as_str(), child[0].target.as_str(), child[0].expect.as_str()), ("http", "/health", "200"));
    assert!(intake(&child).is_ok(), "{desc}");
}
