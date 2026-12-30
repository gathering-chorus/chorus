// @test-type: integration — the restart a product deploy runs must RELOAD the daemon, not kickstart
// @domain: builds
// @card: #5193
//! #5193 — a product's LaunchDaemon carries a macOS-inferred launch constraint solidified around
//! the binary it first launched. A `kickstart` restart reuses it, so a new release (a new cdhash)
//! is refused at launch and rolled back (#5068, #5190). A full `bootout` + `bootstrap` re-records
//! the constraint around the new binary, so it launches — proven live on Library 2026-12-30.
//! The deploy's restart must therefore RELOAD, not kickstart. NEGATIVE PROOF: the old kickstart
//! restart is shown to NOT reload, so it would be refused by this check.

use werk_deploy::product_release::{reload_script, reloads_the_daemon};

#[test]
fn reload_re_records_the_constraint_where_a_kickstart_does_not() {
    let label = "com.wine-diary.api";
    let plist = "/Library/LaunchDaemons/com.wine-diary.api.plist";

    // the restart the deploy installs reloads the daemon: bootout THEN bootstrap, this daemon only
    let reload = reload_script(label, plist);
    assert!(reload.contains(&format!("bootout system/{label}")), "reload boots the daemon out");
    assert!(reload.contains(&format!("bootstrap system {plist}")), "reload bootstraps it back from its plist");
    assert!(!reload.contains("kickstart"), "a reload is not a kickstart");
    // scoped to THIS daemon only (the narrow sudoers grant): no chorus daemon appears
    assert!(!reload.contains("system/com.chorus."), "the reload touches no chorus daemon");
    assert!(reloads_the_daemon(&reload, label), "the installed reload script re-records the constraint");

    // NEGATIVE PROOF: the restart products shipped with before #5193 — a plain kickstart — does NOT
    // reload, so macOS keeps the old constraint and the new release is refused. The check catches it.
    let old_kickstart = format!("/usr/bin/sudo -n /bin/launchctl kickstart -k system/{label}");
    assert!(!reloads_the_daemon(&old_kickstart, label), "a kickstart-only restart must fail the reload check");

    // and a reload for a DIFFERENT daemon does not count as reloading this one
    let other = reload_script("com.other.api", "/Library/LaunchDaemons/com.other.api.plist");
    assert!(!reloads_the_daemon(&other, label), "a reload of another daemon does not satisfy this label");
}
