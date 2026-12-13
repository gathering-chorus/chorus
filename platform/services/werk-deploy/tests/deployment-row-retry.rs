// @test-type: integration — a stand-in door that scripts startup failures, serves GET-by-name
// (200/404, as the live :3360 does) and honors ?deployedUnit, and records every POST body; the
// live door is never touched. Delays are injected as a zero-duration backoff so the suite runs
// with no real sleep (#5102, Kade navigating).
// @domain: builds
// @card: #5102
//! #5102 ac-5101-manifest — on a land, werk-deploy posts the Deployment row with bounded retry
//! while the door (athena-make :3360) is still starting, so EXACTLY ONE row lands per deployed
//! unit per land. The 11-18 / 12-08 loss was a single `curl -m5` POST against a door mid-restart
//! (refused -> row dropped, only a spine warning). The dupe hazard Kade named: :3360's 502 is the
//! app's OWN answer and can fire after the write commits, so a retry that re-mints the row name
//! would create a SECOND row — the caller mints the name ONCE and a 409-after-a-transient is read
//! as "landed" only when GET /v1/cicd/deployments/<name> confirms it (200). The list endpoint is
//! paged (100/page, >200 rows live), so confirm and previous-link BOTH use by-name / ?deployedUnit,
//! never a page-1 scan.

use std::io::{Read, Write};
use std::net::TcpListener;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use werk_deploy::{
    door_has_deployment_named, latest_deployment_for_binary, mint_dep_id, post_manifest_retrying,
    wait_for_door_ready, Manifest,
};

/// How the stand-in door answers a POST /v1/cicd/deployments.
#[derive(Clone, Copy)]
enum Mode {
    /// 503 for the first `fail_first` POSTs, then 201 and store the row. (door still starting)
    FlakyThen201 { fail_first: usize },
    /// always 503, never ready. (door down for the whole window)
    Always503,
    /// always 422 validation rejection. (a real reject, not a transient)
    Always422,
    /// store the row then 502 the first time a name is seen; 409 if it is already stored. Models a
    /// DAL write that commits but answers late. GET-by-name reflects the store. (the dupe hazard)
    StoreThen502,
    /// 502 the first POST (store NOTHING), then 409 — but GET-by-name always 404. Models a door
    /// that answers 409 for a row that is not actually ours. (confirm-step negative proof)
    Transient502Then409NoStore,
}

struct Door {
    url: String,
    posts: Arc<Mutex<Vec<String>>>,  // every name a POST carried, in order
    stored: Arc<Mutex<Vec<String>>>, // names the door committed (its row store + by-name source)
    post_count: Arc<AtomicUsize>,
}

fn field(body: &str, key: &str) -> String {
    let needle = format!("\"{key}\":\"");
    match body.find(&needle) {
        Some(i) => body[i + needle.len()..].split('"').next().unwrap_or("").to_string(),
        None => String::new(),
    }
}

/// name out of "GET /v1/cicd/deployments/<name> HTTP/1.1" (empty for the bare list path).
fn get_name(req: &str) -> String {
    let path = req.split_whitespace().nth(1).unwrap_or("");
    let path = path.split('?').next().unwrap_or("");
    path.strip_prefix("/v1/cicd/deployments/").unwrap_or("").to_string()
}

fn start_door(mode: Mode) -> Door {
    let l = TcpListener::bind("127.0.0.1:0").expect("bind stub door");
    let url = format!("http://{}", l.local_addr().unwrap());
    let posts = Arc::new(Mutex::new(Vec::<String>::new()));
    let stored = Arc::new(Mutex::new(Vec::<String>::new()));
    let post_count = Arc::new(AtomicUsize::new(0));
    let (p, s, pc) = (posts.clone(), stored.clone(), post_count.clone());

    std::thread::spawn(move || {
        for stream in l.incoming() {
            let mut c = match stream {
                Ok(c) => c,
                Err(_) => continue,
            };
            let mut buf = [0u8; 65536];
            let n = c.read(&mut buf).unwrap_or(0);
            let req = String::from_utf8_lossy(&buf[..n]).into_owned();
            let body = req.split("\r\n\r\n").nth(1).unwrap_or("");

            let (code, resp_body) = if req.starts_with("POST") {
                let idx = pc.fetch_add(1, Ordering::SeqCst); // 0-based attempt index
                let name = field(body, "name");
                p.lock().unwrap().push(name.clone());
                match mode {
                    Mode::FlakyThen201 { fail_first } => {
                        if idx < fail_first {
                            (503u16, "{\"error\":\"starting\"}".to_string())
                        } else {
                            s.lock().unwrap().push(name);
                            (201u16, "{\"status\":\"created\"}".to_string())
                        }
                    }
                    Mode::Always503 => (503u16, "{\"error\":\"starting\"}".to_string()),
                    Mode::Always422 => (422u16, "{\"error\":\"validation\"}".to_string()),
                    Mode::StoreThen502 => {
                        let mut store = s.lock().unwrap();
                        if store.iter().any(|x| x == &name) {
                            (409u16, "{\"error\":\"conflict\"}".to_string())
                        } else {
                            store.push(name); // commits the row...
                            (502u16, "{\"error\":\"late\"}".to_string()) // ...then answers late
                        }
                    }
                    Mode::Transient502Then409NoStore => {
                        if idx == 0 {
                            (502u16, "{\"error\":\"late\"}".to_string())
                        } else {
                            (409u16, "{\"error\":\"conflict\"}".to_string())
                        }
                    }
                }
            } else {
                // GET: by-name (200 if stored else 404) for "/v1/cicd/deployments/<name>",
                // else the bare list path answers 200 (used by wait_for_door_ready).
                let name = get_name(&req);
                if name.is_empty() {
                    (200u16, "{\"data\":[]}".to_string())
                } else if s.lock().unwrap().iter().any(|x| x == &name) {
                    (200u16, format!("{{\"name\":\"{name}\"}}"))
                } else {
                    (404u16, "{\"error\":\"not found\"}".to_string())
                }
            };
            let _ = write!(
                c,
                "HTTP/1.1 {code} X\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                resp_body.len(),
                resp_body
            );
        }
    });

    Door { url, posts, stored, post_count }
}

fn make_manifest(name: &str) -> Manifest<'_> {
    Manifest {
        name,
        card: 5102,
        commit: "commit123",
        bin: "testbin",
        cdhash: "cdhash123",
        sha256: "sha256abc",
        role: "silas",
        machine: "library",
        previous: None,
        rollback_of: None,
    }
}

/// zero-duration backoff: six attempts, no real sleep (Kade: delays injectable).
fn zero_backoff() -> Vec<Duration> {
    vec![Duration::ZERO; 5]
}

#[test]
fn door_starting_yields_exactly_one_row() {
    let d = start_door(Mode::FlakyThen201 { fail_first: 2 });
    let name = mint_dep_id(5102, "testbin");
    let res = post_manifest_retrying(&d.url, None, &make_manifest(&name), &zero_backoff());
    assert!(res.is_ok(), "retry through a starting door must succeed: {res:?}");
    let posts = d.posts.lock().unwrap();
    assert_eq!(posts.len(), 3, "2 refusals + 1 success = 3 POSTs: {posts:?}");
    assert!(posts.iter().all(|nm| nm == &name), "every attempt reuses the one minted name: {posts:?}");
    assert_eq!(d.stored.lock().unwrap().len(), 1, "exactly one row committed");
}

#[test]
fn door_never_ready_fails_loud() {
    let d = start_door(Mode::Always503);
    let name = mint_dep_id(5102, "testbin");
    let res = post_manifest_retrying(&d.url, None, &make_manifest(&name), &zero_backoff());
    assert!(res.is_err(), "a door that never answers must fail loudly, not drop silently: {res:?}");
    assert_eq!(d.post_count.load(Ordering::SeqCst), 6, "5 backoff gaps => 6 bounded attempts");
}

#[test]
fn validation_is_not_retried() {
    // two-states: a 4xx reject is NOT the "door starting" state — it must fail on the first
    // attempt, never retried, so the gate can tell a rejected payload from a cold door.
    let d = start_door(Mode::Always422);
    let name = mint_dep_id(5102, "testbin");
    let res = post_manifest_retrying(&d.url, None, &make_manifest(&name), &zero_backoff());
    assert!(res.is_err(), "422 must be an error");
    assert_eq!(d.post_count.load(Ordering::SeqCst), 1, "validation reject is not retried");
}

#[test]
fn late_error_then_409_is_idempotent_one_row() {
    // the row commits but the door answers 502; the retry re-POSTs the SAME name, gets 409,
    // confirms by GET-by-name (200), and returns Ok — one row, no duplicate.
    let d = start_door(Mode::StoreThen502);
    let name = mint_dep_id(5102, "testbin");
    let res = post_manifest_retrying(&d.url, None, &make_manifest(&name), &zero_backoff());
    assert!(res.is_ok(), "409-after-a-transient on our own (by-name-confirmed) name is 'landed': {res:?}");
    assert_eq!(d.stored.lock().unwrap().len(), 1, "exactly one row despite the late 502");
    let posts = d.posts.lock().unwrap();
    assert!(posts.iter().all(|nm| nm == &name), "the name is identical across attempts: {posts:?}");
}

#[test]
fn conflict_on_first_attempt_is_a_real_conflict() {
    // The "409 on attempt 1 = Err" rule lives in post_manifest_retrying, so test THROUGH it (not
    // post_manifest_once). A name already on the door, hit on the very first attempt with no prior
    // transient, is someone else's row under our name -> Err, never silently treated as landed.
    let d = start_door(Mode::StoreThen502);
    let name = mint_dep_id(5102, "testbin");
    d.stored.lock().unwrap().push(name.clone()); // pre-existing row with our name
    let res = post_manifest_retrying(&d.url, None, &make_manifest(&name), &zero_backoff());
    assert!(res.is_err(), "409 with no prior transient must be Err: {res:?}");
    assert_eq!(d.post_count.load(Ordering::SeqCst), 1, "a real conflict is not retried");
}

#[test]
fn negative_proof_409_without_a_confirmed_row_is_not_landed() {
    // NEGATIVE PROOF (#3734) for the confirm step. retrying sees 502 (attempt 0, had_transient=true)
    // then 409 (attempt 1), and GET-by-name is 404 — the 409 is NOT our landed row, so retrying must
    // Err. Delete the `&& door_has_deployment_named(..)` guard and attempt 1's 409 is taken as
    // landed -> Ok -> this goes red, so the guard is load-bearing. (No post_manifest_once call here:
    // it would eat the stub's only 502, leaving retrying's first attempt a 409 that Errs via the
    // real-conflict branch regardless of the guard — a hollow NP. Kade 06:20.)
    let d = start_door(Mode::Transient502Then409NoStore);
    let name = mint_dep_id(5102, "testbin");
    let res = post_manifest_retrying(&d.url, None, &make_manifest(&name), &zero_backoff());
    assert!(res.is_err(), "409 that GET-by-name cannot confirm (404) is not landed: {res:?}");
    assert!(d.stored.lock().unwrap().is_empty(), "nothing was ever stored");
}

#[test]
fn door_has_deployment_named_is_by_name_200_404() {
    let d = start_door(Mode::StoreThen502);
    assert!(!door_has_deployment_named(&d.url, "dep-nope"), "absent name -> GET 404 -> false");
    d.stored.lock().unwrap().push("dep-5102-testbin-42".to_string());
    assert!(door_has_deployment_named(&d.url, "dep-5102-testbin-42"), "stored name -> GET 200 -> true");
}

#[test]
fn door_wait_true_when_door_answers() {
    let d = start_door(Mode::FlakyThen201 { fail_first: 0 }); // bare list GET always 200
    assert!(wait_for_door_ready(&d.url, &[Duration::ZERO, Duration::ZERO]), "a GET-answering door is ready");
}

#[test]
fn door_wait_is_bounded_and_returns_false() {
    // Its own small bound (Kade: the door-wait can never add a second 31s window). A door that
    // never serves a ready GET must return false quickly, never hang.
    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}", l.local_addr().unwrap());
    std::thread::spawn(move || {
        for stream in l.incoming() {
            if let Ok(mut c) = stream {
                let mut b = [0u8; 4096];
                let _ = c.read(&mut b);
                let body = "{\"error\":\"starting\"}";
                let _ = write!(c, "HTTP/1.1 503 X\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}", body.len(), body);
            }
        }
    });
    let start = Instant::now();
    let ready = wait_for_door_ready(&url, &[Duration::ZERO, Duration::ZERO, Duration::ZERO]);
    assert!(!ready, "a door that only 503s its GET is never ready");
    assert!(start.elapsed() < Duration::from_secs(20), "the wait is bounded, it does not hang");
}

#[test]
fn negative_proof_latest_uses_server_filter_not_page1() {
    // NEGATIVE PROOF (#3734) for latest_deployment_for_binary's page-1 bug. The door honors
    // ?deployedUnit (live: athena-make 10, wine-diary-api 32, bogus 0). The unit's row is served
    // ONLY on the filtered query; an unfiltered page-1 scan returns 100 OTHER-unit rows and a next
    // link, never our row. So dropping `?deployedUnit=` from the URL makes this return None -> red.
    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}", l.local_addr().unwrap());
    std::thread::spawn(move || {
        for stream in l.incoming() {
            if let Ok(mut c) = stream {
                let mut b = [0u8; 8192];
                let n = c.read(&mut b).unwrap_or(0);
                let req = String::from_utf8_lossy(&b[..n]);
                let path = req.split_whitespace().nth(1).unwrap_or("");
                let body = if path.contains("deployedUnit=wine-diary-api") {
                    r#"{"data":[{"name":"dep-5102-wine-diary-api-200","deployedUnit":"wine-diary-api","deployedAt":"2026-12-13T06:00:00Z"}]}"#.to_string()
                } else {
                    // unfiltered page 1: 100 OTHER-unit rows + a next link, none ours
                    let rows: Vec<String> = (0..100)
                        .map(|i| format!("{{\"name\":\"dep-4085-other-{i}\",\"deployedUnit\":\"other\",\"deployedAt\":\"2026-11-09T10:00:00Z\"}}"))
                        .collect();
                    format!("{{\"data\":[{}],\"links\":{{\"next\":\"/v1/cicd/deployments?cursor=100&limit=100\"}}}}", rows.join(","))
                };
                let _ = write!(c, "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}", body.len(), body);
            }
        }
    });
    let latest = latest_deployment_for_binary(&url, "wine-diary-api");
    assert_eq!(latest, Some("dep-5102-wine-diary-api-200".to_string()),
        "the unit's row is found via ?deployedUnit, not a page-1 scan");
}
