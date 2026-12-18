// #5129 — the review gate set: the SINGLE source of truth for both werk-demo (REQUIRED_GATES, the
// producer and land) and chorus-go (which validates a signed go's `waives` against it). Shared via
// `include!` so the two crates cannot diverge, with no cross-crate dependency (ADR-032). Add or
// remove a review gate HERE, once.
pub const REVIEW_GATES: [&str; 3] = ["code", "arch", "quality"];
