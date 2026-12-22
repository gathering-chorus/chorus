// @test-type: unit
// @domain: security
// @card: #5153
//! #5153 AC2 (Jeff 12-22 07:04 "i dont want to go thru 6 pages to access buttons they are at top";
//! 07:21 "same ux issues as go page"): on /go each ask shows Go and Decline right under its title and
//! run line, above any red review; on the Wine Diary operations page Start and Stop come right under
//! the heading, above the version table and the checks. Read from the pages the server ships
//! (include_str! in serve.rs reads the same files). NEGATIVE PROOF: the pre-#5153 order of each page
//! (buttons after the reviews, buttons after the tables) fails the same check.

const PAGE: &str = include_str!("../src/page.html");
const OPS: &str = include_str!("../src/ops.html");

/// The order /go appends an ask's parts in: the buttons row must come before the red reviews.
fn go_buttons_first(page: &str) -> Result<(), String> {
    let line = page.lines().find(|l| l.contains("card.append(t, m, act"))
        .ok_or("the ask's card.append line is gone (the check must fail loud, never pass vacuously)")?;
    // only the card's own argument list: the same line also says row.append(yes, no) before it
    let args = &line[line.find("card.append(").unwrap()..];
    let args = &args[..args.find(')').ok_or("card.append( is not closed")?];
    let row = args.find(", row").ok_or("no buttons row in the card")?;
    let reds = args.find("...reds").ok_or("no red reviews in the card")?;
    if row < reds { Ok(()) } else { Err(format!("buttons come after the reviews: {}", line.trim())) }
}

/// On the operations page, the Start button must sit above the version table and the checks.
fn ops_buttons_first(ops: &str) -> Result<(), String> {
    let main = &ops[ops.find("<main>").ok_or("no <main>")?..ops.find("</main>").ok_or("no </main>")?];
    let up = main.find("id=\"up\"").ok_or("no Start button")?;
    let table = main.find("<table>").ok_or("no version table")?;
    let rows = main.find("id=\"rows\"").ok_or("no checks table")?;
    let verdict = main.find("id=\"verdict\"").ok_or("no verdict")?;
    if up < table && up < rows && up < verdict { Ok(()) } else { Err("Start and Stop are below the tables".into()) }
}

#[test]
fn go_page_puts_go_and_decline_above_the_reviews() {
    go_buttons_first(PAGE).unwrap();
}

#[test]
fn ops_page_puts_start_and_stop_above_the_tables() {
    ops_buttons_first(OPS).unwrap();
}

#[test]
fn negative_proof_the_old_go_order_fails() {
    let old = PAGE.replace("card.append(t, m, act, row, note, ...reds)", "card.append(t, m, act, ...reds, row, note)");
    assert_ne!(old, PAGE, "the mutant was not made: the page's append line changed shape");
    assert!(go_buttons_first(&old).is_err(), "buttons after the reviews must fail the check");
}

#[test]
fn negative_proof_the_old_ops_order_fails() {
    // move the buttons card back to the end of <main>, as it was before #5153
    let start = OPS.find("<!-- #5153 AC2").expect("the buttons card marker is gone");
    let card_end = OPS[start..].find("</div>\n  </div>\n").expect("buttons card end") + start + "</div>\n  </div>\n".len();
    let card = &OPS[start..card_end];
    let without = format!("{}{}", &OPS[..start], &OPS[card_end..]);
    let old = without.replace("</main>", &format!("{card}</main>"));
    assert!(ops_buttons_first(&old).is_err(), "Start and Stop below the tables must fail the check");
}

#[test]
fn negative_proof_a_missing_append_line_fails_loud() {
    assert!(go_buttons_first("<html></html>").is_err());
}
