// @domain: domains
// @test-type: unit — emit::routes / old_routes / dropped_routes over a product that serves a redeem op.
// @card: #5134
//! #5134 reopen (R2) — the regen route-drop guard recognises redeem routes. `old_routes` reads every
//! domain+segment line of the committed model.rs, RedeemOpDef lines included, so it sees the redeem route;
//! before this, `routes()` omitted redeem ops, so an UNCHANGED redeem looked dropped and forced `--drop` on
//! the live invite route (the 12-08 false flag). Now `routes()` chains the redeem ops, so the two agree.
mod redeem_common; // reuse its known-good product+redeem model (product "wine")

use athena_gen::emit::{dropped_routes, old_routes, routes};
use athena_gen::model::{load, product, Product};

fn wine() -> Product {
    let d = std::env::temp_dir().join(format!("r2-5134-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    let f = d.join("model.ttl");
    std::fs::write(&f, redeem_common::MODEL).unwrap();
    let (store, _skipped) = load(&[f]).unwrap();
    product(&store, "wine").unwrap()
}

/// an old model.rs whose only readable line is the product's redeem op as a RedeemOpDef (domain+segment).
fn old_model_rs(p: &Product) -> String {
    let o = &p.redeem_ops[0];
    format!("pub const REDEEM_OPS: &[RedeemOpDef] = &[\n    RedeemOpDef {{ domain: \"{}\", segment: \"{}\" }},\n];\n", o.domain, o.segment)
}

#[test]
fn ac_r2_an_unchanged_redeem_route_is_not_flagged_as_dropped() {
    let p = wine();
    let seg = p.redeem_ops[0].segment.clone();
    // the redeem route IS one of the served routes now
    assert!(routes(&p).iter().any(|r| r.ends_with(&format!("/{seg}"))), "routes() serves the redeem route");
    // and an old model.rs serving that same redeem route is not reported dropped on an unchanged regen
    let dropped = dropped_routes(&old_model_rs(&p), &p);
    assert!(!dropped.iter().any(|r| r.ends_with(&format!("/{seg}"))), "unchanged redeem flagged as dropped: {dropped:?}");
}

/// NEGATIVE PROOF: `old_routes` DOES read the redeem route (so the guard can see it), and a `now` set that
/// omits the redeem route — the pre-fix `routes()` — false-drops it. This is the exact 12-08 regression.
#[test]
fn ac_r2_negative_proof_a_routes_without_redeem_false_drops_it() {
    let p = wine();
    let seg = p.redeem_ops[0].segment.clone();
    let old = old_model_rs(&p);
    assert!(old_routes(&old, &p.name).iter().any(|r| r.ends_with(&format!("/{seg}"))), "old_routes reads the redeem route");
    let now_without: Vec<String> = routes(&p).into_iter().filter(|r| !r.ends_with(&format!("/{seg}"))).collect();
    let false_dropped: Vec<String> = old_routes(&old, &p.name).into_iter().filter(|r| !now_without.contains(r)).collect();
    assert!(false_dropped.iter().any(|r| r.ends_with(&format!("/{seg}"))), "without recognising redeem, the route false-drops");
}
