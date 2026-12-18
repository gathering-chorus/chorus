// #5129 — the review gate set: the SINGLE source of truth for the demo's REQUIRED_GATES (werk-demo,
// the producer and the land). werk-demo is the sole consumer today; chorus-go's use (validating a
// signed go's overrule `waives`) was reverted with the AC3 split and returns on the #5129 overrule
// reopen. Kept in shared/ and pulled in with `include!` (ADR-032, no cross-crate dep) so that re-add
// is a one-line consumer, not a move. Add or remove a review gate HERE, once.
pub const REVIEW_GATES: [&str; 3] = ["code", "arch", "quality"];
