// @domain: domains
//! athena-gen (#4490):
//!   athena-gen model    --root <repo> --product <name>              prints the product's slice of the model
//!   athena-gen generate --root <repo> (--domain|--product) <name> --out <dir> [--verifier <chorus-oidc dir>] [--drop <route>]…
//!                                                                    writes the product's API crate
//!   athena-gen generate --card <n> [--out <dir>] [--verifier <dir>]  #4515: every product the card's model
//!                                                                    change touches, from the card's werk,
//!                                                                    each to <out>/<product>/api
//!                                                                    (default <werk>/directing/products)
//!   athena-gen model    --card <n>                                   #4515: which products the card touches
//!   athena-gen tool-inputs --root <repo> --out <file>                writes the tool runner's input table (#4513)
//!   athena-gen runtimes --root <repo> --out <file>                   writes the agent runtime table (#4444)
//!   athena-gen select   --root <repo>                                #5065 AC7: runs the SELECT on stdin over the
//!                                                                    repo's model files, prints SPARQL-JSON

use std::path::{Path, PathBuf};

/// #4742 — every `--drop <route>` given: routes a regeneration may remove.
fn drops(args: &[String]) -> Vec<String> {
    args.windows(2).filter(|w| w[0] == "--drop").map(|w| w[1].clone()).collect()
}

fn arg(args: &[String], flag: &str) -> Option<String> {
    args.iter().position(|a| a == flag).and_then(|i| args.get(i + 1).cloned())
}

fn die(msg: impl std::fmt::Display) -> ! {
    eprintln!("athena-gen: {msg}");
    std::process::exit(1);
}

/// Load the whole model of a tree. A model file that does not parse would
/// silently drop classes or fields from the generated API (Kade's review, #4490
/// run 1): refuse instead, naming each file.
fn load_model(root: &Path) -> oxigraph::store::Store {
    let files = athena_gen::model::model_files(root);
    let (store, skipped) = athena_gen::model::load(&files).unwrap_or_else(|e| die(e));
    if !skipped.is_empty() {
        die(format!("{} model file(s) do not parse; nothing generated:\n  {}", skipped.len(), skipped.join("\n  ")));
    }
    store
}

/// The unit a crate is generated for (#4995): one domain, or a product composing domains.
#[derive(Clone, Copy)]
enum Unit { Domain, Product }

fn unit_model(store: &oxigraph::store::Store, unit: Unit, name: &str) -> athena_gen::model::Product {
    match unit {
        Unit::Domain => athena_gen::model::domain(store, name),
        Unit::Product => athena_gen::model::product(store, name),
    }
    .unwrap_or_else(|e| die(e))
}

/// Write one unit's API crate into `out`.
fn generate(store: &oxigraph::store::Store, root: &Path, unit: Unit, product: &str, out: &Path, verifier: Option<&String>, drops: &[String]) {
    let p = unit_model(store, unit, product);
    // #4742 gap 8 (#4708) — a route the crate serves today leaves only when it is named
    if let Ok(old) = std::fs::read_to_string(out.join("src/model.rs")) {
        if old.contains("ClassDef {") && athena_gen::emit::old_routes(&old, product).is_empty() {
            die(format!("{product}: cannot read the routes the crate serves today from {}; the route-drop guard would be blind", out.join("src/model.rs").display()));
        }
        let dropped: Vec<String> = athena_gen::emit::dropped_routes(&old, &p).into_iter().filter(|r| !drops.contains(r)).collect();
        if !dropped.is_empty() {
            die(format!("{product}: the model no longer serves {dropped:?}; if that is meant, name each with --drop <route>"));
        }
    }
    let mv = athena_gen::model::model_version(store).unwrap_or_else(|e| die(e));
    let settings = athena_gen::model::settings(store, product).unwrap_or_else(|e| die(e));
    let missing = athena_gen::model::missing_settings(&settings);
    if !missing.is_empty() {
        die(format!("{product} declares no setting for {missing:?}: add a Property row (c:{product} c:hasProperty …) for each"));
    }
    // #4519 — a product repo outside Chorus names the verifier checkout with --verifier
    let oidc = match verifier {
        Some(v) => athena_gen::emit::verifier_path(&PathBuf::from(v), out),
        None => athena_gen::emit::oidc_path(root, out),
    }
    .unwrap_or_else(|e| die(e));
    // #4744 — every operation's handler is in the repo, or nothing is generated
    let handlers: Vec<(String, String)> = p.operations.iter()
        .map(|o| athena_gen::emit::handler_path(root, out, o).map(|h| (o.name.replace('-', "_"), h)))
        .collect::<Result<_, _>>()
        .unwrap_or_else(|e| die(e));
    let mut files = athena_gen::emit::crate_files_ops(&p, &mv, &settings, &oidc, &handlers);
    // #5079 AC3 — a product with a people file loads it at start; one without generates as before
    if let Ok(trig) = std::fs::read_to_string(root.join("designing/data/people.trig")) {
        athena_gen::emit::add_people(&mut files, &p, &trig).unwrap_or_else(|e| die(e));
    }
    for (path, text) in files {
        let f = out.join(&path);
        if let Some(dir) = f.parent() {
            std::fs::create_dir_all(dir).unwrap_or_else(|e| die(e));
        }
        std::fs::write(&f, text).unwrap_or_else(|e| die(e));
        println!("wrote {}", f.display());
    }
    // #4995 (AC5) — the MCP binding, OpenAPI document and page for each class it serves
    for (path, text) in athena_gen::surfaces::files(&p, &settings) {
        let f = out.join(&path);
        if let Some(dir) = f.parent() {
            std::fs::create_dir_all(dir).unwrap_or_else(|e| die(e));
        }
        std::fs::write(&f, text).unwrap_or_else(|e| die(e));
        println!("wrote {}", f.display());
    }
    // #5042 AC1 — the launch wrapper beside the crate, from the unit's rows
    let name = format!("{}-api", p.name);
    let service_files = [(out.join(format!("{name}-launch.sh")), athena_gen::surfaces::launcher_sh(&p, &settings))];
    for (f, text) in service_files {
        if let Some(dir) = f.parent() {
            std::fs::create_dir_all(dir).unwrap_or_else(|e| die(e));
        }
        std::fs::write(&f, text).unwrap_or_else(|e| die(e));
        // a launcher is executable; one that already is keeps its mode (another account may own it)
        if f.extension().is_some_and(|e| e == "sh") {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&f).map(|m| m.permissions().mode()).unwrap_or(0);
            if mode & 0o111 != 0o111 {
                std::fs::set_permissions(&f, std::fs::Permissions::from_mode(0o755)).unwrap_or_else(|e| die(e));
            }
        }
        println!("wrote {}", f.display());
    }
}

/// #4547 — the touched products the generator builds: those that declare their own
/// settings. The rest are served by the v1 door and are named, never generated.
fn generated_products<'a>(store: &oxigraph::store::Store, touched: impl Iterator<Item = &'a String>, card: &str) -> Vec<String> {
    let mut built = Vec::new();
    for p in touched {
        let declared = athena_gen::model::settings(store, p).unwrap_or_else(|e| die(e));
        if athena_gen::model::runs_own_server(&declared) {
            built.push(p.clone());
        } else {
            println!("card #{card}: {p} declares no settings — served by the v1 door, nothing to generate");
        }
    }
    built
}

/// #4515 — the card's model change → the products it touches. Refuses (exit 1,
/// named) on a card with no werk or no model change, on a touched class no
/// product serves, and on a change that touches no product at all.
fn card_mode(cmd: &str, card_id: &str, args: &[String]) {
    use athena_gen::card::{card_scope, changed_since_main, only_changed, product_out, products_for, touched, via_shared_shapes};
    let card = card_scope::resolve(card_id).unwrap_or_else(|e| die(e));
    let ttl: Vec<PathBuf> = card.ttl().iter().map(|r| PathBuf::from(card.abs(r))).collect();
    println!("card #{}: {} model file(s) in {}", card.card, ttl.len(), card.werk);
    let t = touched(&ttl).unwrap_or_else(|e| die(format!("card #{}: {e}", card.card)));
    // #4547 reopen 1 — only what the card changed, not every class in a file it touched
    let changed = changed_since_main(&card.werk, &card.ttl()).unwrap_or_else(|e| die(format!("card #{}: {e}", card.card)));
    let before = t.classes.len();
    let t = only_changed(t, &changed);
    if before > t.classes.len() {
        println!("card #{}: {} class(es) unchanged from main — not this card's", card.card, before - t.classes.len());
    }
    let root = PathBuf::from(&card.werk);
    let store = load_model(&root);
    let (mut products, unserved) = products_for(&store, &t).unwrap_or_else(|e| die(e));
    // #4590 — a changed shared shape reaches the classes whose shapes name it
    let reached = via_shared_shapes(&store, &changed).unwrap_or_else(|e| die(e));
    if !reached.is_empty() {
        println!("card #{}: {} class(es) reached through a changed shared shape", card.card, reached.len());
        let via = athena_gen::card::Touched { classes: reached, ..Default::default() };
        let (more, _) = products_for(&store, &via).unwrap_or_else(|e| die(e));
        for (p, classes) in more {
            let e = products.entry(p).or_default();
            for c in classes {
                if !e.contains(&c) {
                    e.push(c);
                }
            }
        }
    }
    for (p, classes) in &products {
        if classes.is_empty() {
            println!("card #{}: {p} (its own rows changed)", card.card);
        } else {
            println!("card #{}: {p} <- {}", card.card, classes.join(", "));
        }
    }
    if !unserved.is_empty() {
        die(format!(
            "card #{}: {} class(es) the card touches are in no product's domain — nothing would generate them: {}",
            card.card,
            unserved.len(),
            unserved.join(", ")
        ));
    }
    // #4691 — instance rows of existing classes, and no class or shape change:
    // nothing to generate, and the seed step deploys the rows (Wren 08:36)
    if products.is_empty() && t.classes.is_empty() && t.targets.is_empty() && !t.instances.is_empty() {
        let names: Vec<String> = t.instances.iter().map(|s| athena_gen::card::card_scope::local_name(s)).collect();
        println!("card #{}: {} instance row(s) only, nothing to generate; the seed step deploys them: {}", card.card, names.len(), names.join(", "));
        return;
    }
    // #5047 — the retirement ledger is the card's only model source: rows leave, nothing
    // is generated, and the deploy step runs the lines the card added
    if products.is_empty() && athena_gen::card::retirement_only(&card.sources) {
        println!("card #{}: retirement lines only, nothing to generate; the deploy step retires the rows", card.card);
        return;
    }
    if products.is_empty() {
        die(format!("card #{}: the card's model change touches no product — nothing to generate", card.card));
    }
    // #4547 — a product that declares no settings is served by the v1 door (athena-make),
    // not generated. A card changing its model skips it here; naming it with --product
    // still refuses (#4519: never read as Chorus by default).
    let built = generated_products(&store, products.keys(), &card.card);
    if cmd == "model" {
        return;
    }
    if built.is_empty() {
        println!("card #{}: every touched product is served by the v1 door — nothing to generate", card.card);
        return;
    }
    let out_base = arg(args, "--out").map(PathBuf::from).unwrap_or_else(|| root.join("directing/products"));
    let verifier = arg(args, "--verifier");
    for p in &built {
        generate(&store, &root, Unit::Product, p, &product_out(&out_base, p), verifier.as_ref(), &drops(args));
    }
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let cmd = args.get(1).cloned().unwrap_or_default();
    let root = PathBuf::from(arg(&args, "--root").unwrap_or_else(|| ".".into()));
    if cmd == "tool-inputs" {
        let out = PathBuf::from(arg(&args, "--out").unwrap_or_else(|| die("tool-inputs needs --out <file>")));
        let store = load_model(&root);
        let inputs = athena_gen::model::tool_inputs(&store).unwrap_or_else(|e| die(e));
        std::fs::write(&out, athena_gen::emit::tool_inputs_json(&inputs)).unwrap_or_else(|e| die(e));
        println!("wrote {} ({} tool input shape(s))", out.display(), inputs.len());
        return;
    }
    if cmd == "runtimes" {
        let out = PathBuf::from(arg(&args, "--out").unwrap_or_else(|| die("runtimes needs --out <file>")));
        let (store, skipped) = athena_gen::model::load(&athena_gen::model::model_files(&root)).unwrap_or_else(|e| die(e));
        if !skipped.is_empty() {
            die(format!("{} model file(s) do not parse; nothing generated:\n  {}", skipped.len(), skipped.join("\n  ")));
        }
        let t = athena_gen::model::agent_runtimes(&store).unwrap_or_else(|e| die(e));
        std::fs::write(&out, athena_gen::emit::agent_runtimes_json(&t)).unwrap_or_else(|e| die(e));
        println!("wrote {} ({} runtime(s), {} principal(s) assigned)", out.display(), t.runtimes.len(), t.runs_on.len());
        return;
    }
    // #5065 AC7 — the Class Atlas reads a product's own model (its repo's files), never
    // Chorus's graph: the one model reader, asked any SELECT. No model files is refused by
    // name (exit 1), never an empty answer.
    if cmd == "select" {
        let files = athena_gen::model::model_files(&root);
        if files.is_empty() {
            die(format!("no model files under {} (designing/ontology, designing/data, roles/*/ontology)", root.display()));
        }
        let mut q = String::new();
        std::io::Read::read_to_string(&mut std::io::stdin(), &mut q).unwrap_or_else(|e| die(e));
        let store = load_model(&root);
        println!("{}", athena_gen::model::select_json(&store, &q).unwrap_or_else(|e| die(e)));
        return;
    }
    if let Some(c) = athena_gen::card::card_scope::card_arg(&args) {
        let c = c.unwrap_or_else(|e| die(e));
        if !matches!(cmd.as_str(), "model" | "generate") {
            die(format!("--card works with model | generate, not '{cmd}'"));
        }
        if args.iter().any(|a| a == "--product" || a == "--root") {
            die("--card names the product(s) and the tree itself: drop --product / --root");
        }
        card_mode(&cmd, &c, &args);
        return;
    }
    // #4995 — the unit is one domain (--domain) or a product composing domains (--product)
    let (unit, product) = match (arg(&args, "--domain"), arg(&args, "--product")) {
        (Some(_), Some(_)) => die("name one unit: --domain <name> or --product <name>, not both"),
        (Some(d), None) => (Unit::Domain, d),
        (None, Some(p)) => (Unit::Product, p),
        (None, None) => {
            eprintln!("usage: athena-gen model|generate --root <repo> (--domain <name> | --product <name>) [--out <dir>] | --card <n> [--out <dir>]");
            std::process::exit(2);
        }
    };
    let store = load_model(&root);
    match cmd.as_str() {
        "model" => println!("{:#?}", unit_model(&store, unit, &product)),
        "generate" => {
            // #4995 — a domain lands where the model's one template row says; --out overrides
            let out = match (arg(&args, "--out"), unit) {
                (Some(o), _) => PathBuf::from(o),
                (None, Unit::Domain) => root.join(athena_gen::model::domain_out(&store, &product).unwrap_or_else(|e| die(e))),
                (None, Unit::Product) => die("generate --product needs --out <dir>"),
            };
            generate(&store, &root, unit, &product, &out, arg(&args, "--verifier").as_ref(), &drops(&args));
        }
        other => die(format!("unknown command '{other}' (model | generate)")),
    }
}
