// @domain: services — picked by its owner, Kade, from the crawler's candidates (#4538)
//! #4405 reopen 4 — a sensor pass as a record (Jeff, 2026-10-12: "make sure
//! our runner is properly aligned integrated and visible as a sensor"). Each
//! pass already prints one tally line; this reads it back into the counts a
//! SensorRun row carries, so a reader can tell a sensor that looked an hour
//! ago and changed nothing from one that has not looked in a week.

/// The passes the herald core has, by Sensor name. `files` is the default pass
/// (no subcommand).
pub const SENSORS: [&str; 10] = ["files", "code", "services", "stores", "infra", "messages", "events", "spine", "sync", "card-flow"];

/// What each sensor is, as its Sensor row states it. The rows live in the
/// store (#4432: rows are not replayed from files); a sensor writes its own
/// row the first time it runs, as its owner, so the owner is the row's owner.
pub struct SensorDef {
    pub name: &'static str,
    pub reads: &'static str,
    pub writes: &'static [&'static str],
    pub takes_target: bool,
    pub window_minutes: u32,
}

pub const SENSOR_DEFS: [SensorDef; 10] = [
    SensorDef { name: "files", reads: "git ls-files since the last watermark: files, tests, pages, endpoints, logs", writes: &["CodeFile", "Test", "Page", "Endpoint", "LogSource"], takes_target: false, window_minutes: 1440 },
    SensorDef { name: "code", reads: "Cargo.toml, package.json and Python build files in the target repository", writes: &["CodeUnit", "Repository"], takes_target: true, window_minutes: 1440 },
    SensorDef { name: "services", reads: "launchctl, ps and lsof on Library; ssh to Bedroom; deploy events on the spine", writes: &["ServiceInstance", "ScheduledJob"], takes_target: false, window_minutes: 60 },
    SensorDef { name: "stores", reads: "the store map, Fuseki datasets and the SQLite files under ~/.chorus", writes: &["PersistenceStore"], takes_target: false, window_minutes: 60 },
    SensorDef { name: "infra", reads: "df, scutil, sysctl and sw_vers on Library and Bedroom", writes: &["Machine", "Disk"], takes_target: false, window_minutes: 60 },
    // #4634 — measuring-only sensors: they write SensorReadings, no rows of their own kind
    SensorDef { name: "messages", reads: "pulse's messages.db, read-only: nudges, alerts, Jeff's input and deliveries per Boston day", writes: &[], takes_target: false, window_minutes: 1440 },
    SensorDef { name: "spine", reads: "the spine's last-write time: hours since chorus.log was written, every 10 minutes", writes: &[], takes_target: false, window_minutes: 10 },
    SensorDef { name: "events", reads: "the spine (chorus.log and its archive): events and each role's commands per Boston day", writes: &[], takes_target: false, window_minutes: 1440 },
    // #4647 — measuring-only: the crawler's read-only check, per crawled class, as readings
    SensorDef { name: "sync", reads: "the crawler's read-only check: git against the graph for every crawled class", writes: &[], takes_target: false, window_minutes: 1440 },
    // #5132 AC4 — card-pipeline drift: a bypass is pulls (card.item.moved to=WIP) with zero card-pipeline runs
    SensorDef { name: "card-flow", reads: "the spine over 24h: card.item.moved to=WIP (pulls, board-independent of card.yaml) vs pipeline.run.started pipeline=card (card-pipeline runs); red when pulls>0 and runs==0", writes: &[], takes_target: false, window_minutes: 1440 },
];

/// A Sensor row's fields, without its name. `sensorWrites` repeats, one per kind.
pub fn sensor_fields(name: &str) -> Option<Vec<(String, String)>> {
    let d = SENSOR_DEFS.iter().find(|d| d.name == name)?;
    let mut f = vec![
        ("label".to_string(), d.name.to_string()),
        ("sensorPass".to_string(), d.name.to_string()),
        ("sensorReads".to_string(), d.reads.to_string()),
        ("takesTarget".to_string(), d.takes_target.to_string()),
        ("sensorWindowMinutes".to_string(), d.window_minutes.to_string()),
    ];
    f.extend(d.writes.iter().map(|k| ("sensorWrites".to_string(), k.to_string())));
    Some(f)
}

/// What one pass planned, from its tally line. None means the line was not
/// there: the pass died before it counted, which is a red, never a zero.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct Counts {
    pub create: u64,
    pub update: u64,
    pub delete: u64,
    pub unchanged: u64,
}

fn number_after(line: &str, word: &str) -> Option<u64> {
    let at = line.find(&format!("{word} "))? + word.len() + 1;
    let digits: String = line[at..].chars().take_while(|c| c.is_ascii_digit()).collect();
    digits.parse().ok()
}

/// The tally line each pass prints, read back. The passes word it slightly
/// differently (services says `retire`, stores says `absent`, infra deletes
/// nothing); all of them say `create` and `unchanged`.
pub fn tally(sensor: &str, output: &str) -> Option<Counts> {
    let prefix = format!("{sensor}: ");
    let line = output.lines().rev().find(|l| {
        let l = l.trim_start();
        l.starts_with(&prefix) && l.contains("create ") && l.contains("unchanged ")
    })?;
    Some(Counts {
        create: number_after(line, "create")?,
        update: number_after(line, "update").unwrap_or(0),
        delete: number_after(line, "delete").or_else(|| number_after(line, "retire")).or_else(|| number_after(line, "absent")).unwrap_or(0),
        unchanged: number_after(line, "unchanged")?,
    })
}

/// A run's name: lowercase, because the door slugs names and one capital
/// letter made a row the door created unreadable by the name it was sent as.
/// No kind prefix: the door adds `sensor-run-` itself and refuses a name that
/// already carries it (422 double-prefix, measured on prod after the land).
pub fn run_name(sensor: &str, iso_utc: &str) -> String {
    let stamp: String = iso_utc.chars().filter(|c| c.is_ascii_alphanumeric()).collect::<String>().to_lowercase();
    format!("{sensor}-{stamp}")
}

/// A run name handed in from outside: this sensor's, lowercase letters,
/// digits and single dashes, so the door stores it under the same name.
pub fn is_run_name(name: &str, sensor: &str) -> bool {
    name.starts_with(&format!("{sensor}-"))
        && !name.starts_with("sensor-")
        && name.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
        && !name.contains("--")
        && !name.ends_with('-')
}

/// The fields of a SensorRun row. Edges are written as the target's door
/// name; the door adds the kind prefix (`sensor-`, `principal-`) and refuses
/// one already there (services.rs REF_PREFIXES). A run that has not ended has no end and
/// no counts; a red run keeps whatever it did count.
pub fn run_fields(sensor: &str, target: &str, started: &str, ended: Option<&str>, outcome: &str, counts: Option<Counts>, requested_by: Option<&str>) -> Vec<(String, String)> {
    let mut f = vec![
        ("runOfSensor".to_string(), sensor.to_string()),
        ("runTarget".to_string(), target.to_string()),
        ("startedAt".to_string(), started.to_string()),
        ("sensorOutcome".to_string(), outcome.to_string()),
    ];
    if let Some(e) = ended {
        f.push(("sensorEndedAt".to_string(), e.to_string()));
    }
    if let Some(c) = counts {
        f.push(("plannedCreate".to_string(), c.create.to_string()));
        f.push(("plannedUpdate".to_string(), c.update.to_string()));
        f.push(("plannedDelete".to_string(), c.delete.to_string()));
        f.push(("plannedUnchanged".to_string(), c.unchanged.to_string()));
    }
    if let Some(r) = requested_by {
        f.push(("requestedBy".to_string(), r.to_string()));
    }
    f
}

/// Green only when the pass exited 0 AND counted. An exit 0 with no tally
/// line is a pass that did not do what it says, and reads red.
/// Exit 3 is a pass that could not read what it measures (#4634): the run
/// says unmeasured, never green and never a 0.
pub const UNMEASURED_EXIT: i32 = 3;

/// #4666 — the spine event a sensor run ends with: `sensor.run.ended`, the
/// sensor, the run and its outcome. A Grafana rule fires on any outcome that
/// is not green and nudges the Sensor's owner (the trigger and values only).
/// Dry runs write nothing, so they emit nothing.
pub fn run_event_args(sensor: &str, run: &str, outcome: &str, owner: Option<&str>, dry_run: bool) -> Option<Vec<String>> {
    (!dry_run).then(|| {
        let mut ev = vec![
            "sensor.run.ended".to_string(),
            "system".to_string(),
            format!("sensor={sensor}"),
            format!("run={run}"),
            format!("outcome={outcome}"),
        ];
        // #4091 AC8 — the Grafana rule routes by this; no owner, no field (unrouted)
        ev.extend(owner.map(|o| format!("owner={o}")));
        ev
    })
}

/// #4714 — why a run is not green, for its `sensor.run.ended` event. The
/// pass prints its reasons as `... UNMEASURED — <why>` lines; 10-22 and 10-23
/// the sync runs went unmeasured and the event said nothing, so the alert fired
/// for 29h with no cause. Green has no reason. Not green always has one: with no
/// reason line printed, the pass's last line stands in, never an empty field.
pub fn run_reason(result: &str, text: &str) -> Option<String> {
    if result == "green" {
        return None;
    }
    let lines: Vec<&str> = text.lines().map(str::trim).filter(|l| l.contains("UNMEASURED —") || l.starts_with("unmeasured this pass:")).collect();
    let why = if lines.is_empty() {
        text.lines().map(str::trim).filter(|l| !l.is_empty()).last().unwrap_or("the pass printed nothing").to_string()
    } else {
        lines.join("; ")
    };
    Some(why.chars().take(400).collect())
}

/// #4091 AC8 — who a run's event routes to: the Sensor row's owner, bare
/// (`chorus:principal-silas` → `silas`). With no row yet the first run creates
/// it as the role that ran it, so that role is the owner. An empty owner is no one.
pub fn event_owner(row: Option<&str>, caller: &str) -> Option<String> {
    match row {
        Some(body) => owned_by(body).map(|o| bare(&o)),
        None => Some(caller.to_string()),
    }
    .filter(|o| !o.is_empty())
}

/// #4666 — a pass that wrote what it could but could not measure part of its
/// job (10-20 04:45: messages-kept, the reader died) is not green: it exits
/// unmeasured and names what. A failed write keeps its own exit.
pub fn pass_exit(write_exit: i32, unmeasured: &[String]) -> i32 {
    if write_exit == 0 && !unmeasured.is_empty() {
        println!("unmeasured this pass: {}", unmeasured.join(", "));
        UNMEASURED_EXIT
    } else {
        write_exit
    }
}

pub fn outcome(exit: i32, counts: Option<Counts>) -> &'static str {
    if exit == UNMEASURED_EXIT {
        "unmeasured"
    } else if exit == 0 && counts.is_some() {
        "green"
    } else {
        "red"
    }
}

/// #5132 AC4 — the card-flow drift sensor's two INDEPENDENT signals, counted from spine JSON lines already
/// filtered to the window. The spine is JSON and the board writes each field at TOP LEVEL (verified on the
/// real spine, Loki 12-23), so the match is on the json `event` field, NEVER a substring. PULLS = an `event`
/// of `card.item.moved` whose `to` field is `WIP` (the board's own move, cards sdk.ts — it fires for ANY pull
/// path, so it is independent of card.yaml). CARD_RUNS = an `event` of `pipeline.run.started` whose `pipeline`
/// field is `card` (only card.yaml routes emit that one; every other run names a different pipeline). Matching
/// the `event` field is what makes RED reachable: a nudge that merely QUOTES these names in its content has an
/// `event` of `nudge.emitted` and must not count, or the sensor is hollow (#3734).
pub fn card_flow_counts<'a>(lines: impl Iterator<Item = &'a str>) -> (u64, u64) {
    use crate::readings::json_str;
    let (mut pulls, mut runs) = (0u64, 0u64);
    for l in lines {
        match json_str(l, "event") {
            Some("card.item.moved") if json_str(l, "to") == Some("WIP") => pulls += 1,
            Some("pipeline.run.started") if json_str(l, "pipeline") == Some("card") => runs += 1,
            _ => {}
        }
    }
    (pulls, runs)
}

/// The three states a drift read tells apart: a bypass (cards reached WIP but the card pipeline ran zero
/// times) reds; pulls WITH runs is green; a quiet window (no pulls) is green, never a false red. The red is
/// reachable ONLY because the two signals are independent sources — see card_flow_counts.
pub fn card_flow_outcome(pulls: u64, card_runs: u64) -> &'static str {
    if pulls > 0 && card_runs == 0 {
        "red"
    } else {
        "green"
    }
}

/// #4568 — a sensor writes its owner's rows, and the door lets only a row's
/// owner update it, so a pass run as anyone else is refused row by row (or
/// takes rows it should not). The run goes ahead only as the Sensor row's
/// owner. `row` is the door's answer for the Sensor row: None when it has no
/// row yet (its first run creates it). A row with no owner refuses (Wren 10-19).
pub fn owner_may_run(sensor: &str, caller: &str, row: Option<&str>) -> Result<(), String> {
    let Some(body) = row else { return Ok(()) };
    match owned_by(body).map(|o| bare(&o)).filter(|o| !o.is_empty()) {
        None => Err(format!("the {sensor} Sensor row has no owner, so nobody may run it — nothing ran")),
        Some(o) if o != bare(caller) => {
            Err(format!("{sensor} is {o}'s sensor: it writes {o}'s rows, so it runs as {o}, not {} — nothing ran", bare(caller)))
        }
        Some(_) => Ok(()),
    }
}

/// `chorus:principal-silas` → `silas`.
fn bare(s: &str) -> String {
    s.rsplit([':', '#']).next().unwrap_or(s).trim_start_matches("principal-").to_string()
}

/// The `ownedBy` link out of a door GET of one row.
pub fn owned_by(body: &str) -> Option<String> {
    let at = body.find("\"ownedBy\"")? + "\"ownedBy\"".len();
    let rest = body[at..].trim_start().strip_prefix(':')?.trim_start().strip_prefix('"')?;
    rest.find('"').map(|end| rest[..end].to_string())
}

#[cfg(test)]
mod owner_4568 {
    use super::*;

    #[test]
    fn the_owner_is_read_from_the_rows_links() {
        let body = r#"{ "data": { "sensorPass": "files" }, "links": { "creator": "chorus:principal-kade", "ownedBy": "chorus:principal-kade", "type": "chorus:Sensor" } }"#;
        assert_eq!(owned_by(body).as_deref(), Some("chorus:principal-kade"));
        assert_eq!(owned_by(r#"{ "links": {} }"#), None);
    }

    // the files row as the door served it 2026-10-19: the owner is in links, not data
    const FILES: &str = r#"{ "kind": "Sensor", "data": { "sensorPass": "files", "takesTarget": "false" }, "links": { "creator": "chorus:principal-kade", "ownedBy": "chorus:principal-kade", "type": "chorus:Sensor" } }"#;

    #[test]
    fn the_owner_runs_its_sensor_and_a_new_sensor_runs() {
        assert!(owner_may_run("files", "kade", Some(FILES)).is_ok());
        assert!(owner_may_run("files", "kade", None).is_ok(), "no row yet: the first run creates it");
    }

    /// NEGATIVE PROOF — 10-17..10-19: the files sensor run as silas would update kade's rows
    #[test]
    fn anyone_else_is_refused_by_name() {
        let e = owner_may_run("files", "silas", Some(FILES)).unwrap_err();
        assert!(e.contains("files is kade's sensor") && e.contains("not silas"), "{e}");
        assert!(owner_may_run("files", "jeff", Some(FILES)).is_err());
    }

    /// NEGATIVE PROOF (Wren 10-19) — a row with no owner refuses, never runs
    #[test]
    fn a_row_with_no_owner_refuses() {
        let unowned = r#"{ "data": { "sensorPass": "files" }, "links": { "type": "chorus:Sensor" } }"#;
        let e = owner_may_run("files", "kade", Some(unowned)).unwrap_err();
        assert!(e.contains("has no owner"), "{e}");
        assert!(owner_may_run("files", "kade", Some(r#"{ "links": { "ownedBy": "" } }"#)).is_err());
    }
}

#[cfg(test)]
mod tests_4405 {
    use super::*;

    #[test]
    fn the_spine_run_is_counted_only_from_a_tally_line_headed_spine() {
        let head = crate::readings::reading_sensor("events", true);
        let line = format!("{head}: create 0 · update 0 · unchanged 1\n");
        assert!(tally("spine", &line).is_some(), "the spine check's own line counts its run");
        assert!(tally("spine", "events: create 0 · update 0 · unchanged 1\n").is_none(), "a line headed events leaves the spine run uncounted");
    }

    #[test]
    fn every_pass_tally_line_reads_back() {
        let c = tally("code", "code:   x → y\ncode: create 0 · update 0 · delete 0 · unchanged 50\ncode: dry-run").unwrap();
        assert_eq!(c, Counts { create: 0, update: 0, delete: 0, unchanged: 50 });
        let s = tally("services", "services: 75 rows observed · create 1 · update 2 · retire 3 · unchanged 69 · old #3870 rows still in the graph 0").unwrap();
        assert_eq!(s, Counts { create: 1, update: 2, delete: 3, unchanged: 69 });
        let st = tally("stores", "stores: 12 rows observed · create 0 · update 1 (absent 2) · unchanged 9").unwrap();
        assert_eq!(st, Counts { create: 0, update: 1, delete: 2, unchanged: 9 });
        let i = tally("infra", "infra: create 0 · update 2 · unchanged 31").unwrap();
        assert_eq!(i, Counts { create: 0, update: 2, delete: 0, unchanged: 31 });
    }

    /// #4568 — the files pass now prints its tally; it was 31 red, 0 green
    #[test]
    fn a_files_pass_with_its_tally_is_green_and_without_it_red() {
        let out = "chorus-crawl: posted=0 replaced=0 unchanged=0 deleted=0 skipped=0\nfiles: create 0 · update 0 · delete 0 · unchanged 0\n";
        assert_eq!(outcome(0, tally("files", out)), "green");
        // NEGATIVE PROOF: the pass's output before #4568, with no tally line
        assert_eq!(outcome(0, tally("files", "chorus-crawl: posted=0 replaced=0 unchanged=0 deleted=0 skipped=0\n")), "red");
    }

    #[test]
    fn negative_proof_a_pass_that_never_counted_is_red_not_zero() {
        assert_eq!(tally("code", "chorus-crawl code: no identity token\n"), None);
        // another sensor's line is not this one's
        assert_eq!(tally("infra", "code: create 0 · update 0 · delete 0 · unchanged 50"), None);
        assert_eq!(outcome(0, None), "red");
        assert_eq!(outcome(1, Some(Counts::default())), "red");
        assert_eq!(outcome(0, Some(Counts::default())), "green");
    }

    #[test]
    fn a_run_name_survives_the_doors_slug() {
        let n = run_name("code", "2026-10-12T21:30:05Z");
        assert_eq!(n, "code-20261012t213005z");
        assert!(!n.starts_with("sensor-run-"), "the door adds the kind prefix and refuses a second one");
        assert_eq!(n, n.to_lowercase());
        assert!(!n.contains("--"));
    }

    #[test]
    fn negative_proof_a_handed_in_run_name_must_be_this_sensors_and_slug_safe() {
        assert!(is_run_name("code-20261012t213005z", "code"));
        assert!(!is_run_name("infra-20261012t213005z", "code"), "another sensor's run");
        assert!(!is_run_name("code-2026T21", "code"), "a capital is stored under another name");
        assert!(!is_run_name("code--x", "code"));
        assert!(!is_run_name("code-x y", "code"));
        // NEGATIVE PROOF (reopen 5): the old prefixed name is the one the door refused
        assert!(!is_run_name("sensor-run-code-20261012t213005z", "code"), "a kind-prefixed name is a 422 at the door");
    }

    /// #4634 — the runner refuses any sensor its input shape doesn't list, so the
    /// sensors the 10-17 rename left calling a dead tool were joined by new
    /// sensors the runner would refuse. The model's list and this one must match.
    #[test]
    fn the_runner_input_shape_lists_exactly_these_sensors() {
        // runtime manifest dir, never env!(): a binary built in one werk must not read another's file (#4030)
        let dir = std::env::var("CARGO_MANIFEST_DIR").expect("cargo sets CARGO_MANIFEST_DIR");
        let ttl = std::fs::read_to_string(format!("{dir}/../../../roles/wren/ontology/skills-4467.ttl")).expect("skills model readable");
        let block = &ttl[ttl.find("chorus:HeraldRunInput").expect("HeraldRunInput present")..];
        let line = block.lines().find(|l| l.contains("sh:name \"sensor\"")).expect("sensor property present");
        let inside = &line[line.find("sh:in (").expect("an sh:in list") + 7..line.find(')').unwrap()];
        let mut listed: Vec<&str> = inside.split('"').filter(|s| !s.trim().is_empty()).collect();
        let mut ours: Vec<&str> = SENSORS.to_vec();
        listed.sort();
        ours.sort();
        assert_eq!(listed, ours, "the runner would refuse a sensor crawl offers, or offer one crawl lacks");
    }

    /// #4634 reopen 1 — the runner does not read the model at call time: it
    /// compiles athena-gen's tool_inputs.json in. The model listed the new
    /// sensors but the compiled table did not, so every scheduled run was
    /// refused (measured on prod 2026-10-19 14:07). The compiled list must match too.
    #[test]
    fn the_runner_compiled_input_table_lists_exactly_these_sensors() {
        let dir = std::env::var("CARGO_MANIFEST_DIR").expect("cargo sets CARGO_MANIFEST_DIR");
        let json = std::fs::read_to_string(format!("{dir}/../chorus-runner/src/tool_inputs.json")).expect("runner input table readable");
        let block = &json[json.find("\"HeraldRunInput\"").expect("HeraldRunInput in the runner table")..];
        let sensor = &block[block.find("\"sensor\"").expect("sensor property present")..];
        let list = &sensor[sensor.find("\"enum\"").expect("an enum")..];
        let inside = &list[list.find('[').unwrap() + 1..list.find(']').unwrap()];
        let mut listed: Vec<&str> = inside.split('"').map(str::trim).filter(|s| !s.is_empty() && *s != ",").collect();
        let mut ours: Vec<&str> = SENSORS.to_vec();
        listed.sort();
        ours.sort();
        assert_eq!(listed, ours, "the compiled runner refuses a sensor the LaunchAgents call: regenerate with athena-gen tool-inputs");
    }

    #[test]
    fn a_pass_that_cannot_read_its_store_is_unmeasured_not_green_or_red() {
        assert_eq!(outcome(UNMEASURED_EXIT, None), "unmeasured");
        let c = Counts { create: 1, update: 0, delete: 0, unchanged: 0 };
        assert_eq!(outcome(0, Some(c)), "green");
        assert_eq!(outcome(1, Some(c)), "red");
    }

    #[test]
    fn every_sensor_has_one_row_definition() {
        for s in SENSORS {
            let f = sensor_fields(s).unwrap_or_else(|| panic!("{s} has no Sensor row"));
            // #4634 — measuring sensors write readings only; every other sensor writes rows
            let measuring = matches!(s, "messages" | "events" | "spine" | "sync" | "card-flow");
            assert_eq!(f.iter().any(|(k, _)| k == "sensorWrites"), !measuring, "{s}: sensorWrites must be {}", if measuring { "absent" } else { "present" });
            assert!(f.iter().any(|(k, v)| k == "sensorReads" && !v.is_empty()), "{s} says nothing about what it reads");
        }
        assert_eq!(SENSOR_DEFS.len(), SENSORS.len());
        // NEGATIVE PROOF: a name that is not a sensor has no row
        assert!(sensor_fields("weather").is_none());
        assert_eq!(sensor_fields("code").unwrap().iter().filter(|(k, _)| k == "sensorWrites").count(), 2);
    }

    #[test]
    fn a_running_row_has_no_end_and_no_counts() {
        let f = run_fields("infra", "library", "2026-10-12T21:30:05Z", None, "running", None, Some("silas"));
        assert!(!f.iter().any(|(k, _)| k == "sensorEndedAt" || k.starts_with("planned")), "{f:?}");
        assert!(f.contains(&("runOfSensor".into(), "infra".into())));
        assert!(f.contains(&("requestedBy".into(), "silas".into())));
        assert!(!f.iter().any(|(_, v)| v.starts_with("sensor-") || v.starts_with("principal-")), "the door refuses a prefixed edge: {f:?}");
        let done = run_fields("infra", "library", "s", Some("e"), "green", Some(Counts { update: 2, unchanged: 31, ..Default::default() }), None);
        assert!(done.contains(&("plannedUpdate".into(), "2".into())));
        assert!(done.contains(&("sensorEndedAt".into(), "e".into())));
    }
}
