#!/usr/bin/env bats
# @test-type: contract — crawl-products against a stub door that applies the real door's create rules, reading each class's shape from the live door (read-only) and the mint table from athena-model's source
# @domain: tests
# @card: #5118
# Shared setup, named so a change to it runs this suite: platform/tests/5118-strict-door.py
# #5118: after #5119 landed, the live pass had every ADR, Page and Endpoint row refused again:
# the door's mint adds "repository-" and "code-kind-" itself and refuses a value that already
# carries them (double-prefix, 422). The planner now sends inRepository wine-diary and hasKind
# code. Every rule the door applies is in /tmp/5118-rules.md; the stub follows them, with the
# shape read from GET /v1/schema/<class> and the bare/prefixed grain from athena-model KINDS.
# NEGATIVE PROOFS: the old values are refused by name; an off-model key, a missing required
# field, an unknown or wrong-class target are each refused; a KINDS table read from a doctored
# source changes the mint (so it is read, not copied); an unreachable door fails loudly.

ROOT="$(cd "$BATS_TEST_DIRNAME/../.." && pwd)"
SCRIPT="$ROOT/platform/scripts/crawl-products"
STUB="$ROOT/platform/tests/5118-strict-door.py"
C="https://jeffbridwell.com/chorus#"

setup() {
  W="$(mktemp -d)"
  R="$W/repos/wine-diary"
  mkdir -p "$W/repos/chorus/platform/scripts/lib" "$R/docs/adr" "$R/web" "$R/api/surfaces" "$R/designing/data" "$W/door-state"
  git init -q "$W/repos/chorus"; git init -q "$R"
  cp "$ROOT/platform/scripts/lib/product-domain-plan.py" "$W/repos/chorus/platform/scripts/lib/"
  printf '@prefix chorus: <%s> .\n@prefix wd: <https://jeffbridwell.com/wine-diary#> .\nchorus:wine-diary-a a chorus:Domain ; chorus:ownedBy chorus:principal-silas ; chorus:definesVocabulary wd:Bottle .\nchorus:wine-diary-b a chorus:Domain ; chorus:ownedBy chorus:principal-silas .\n' "$C" \
    > "$R/designing/data/domain-instances.ttl"
  printf '# ADR-0001: one diary\n<!--\n# @domain: wine-diary-a wine-diary-b\n-->\n' > "$R/docs/adr/0001-one-diary.md"
  printf '<!doctype html>\n<!-- @domain: wine-diary-a -->\n<title>Wine Diary</title>\n' > "$R/web/index.html"
  printf '{"openapi": "3.1.0", "paths": {"/wd/bottles": {"get": {}}}}\n' > "$R/api/surfaces/Bottle.openapi.json"
  # the rows the store holds, with their classes: the edge targets (rule 12-13)
  echo '{"wine-diary-a":"Domain","wine-diary-b":"Domain","repository-wine-diary":"Repository","code-kind-code":"CodeKind","repository-not-a-repo":"Domain"}' > "$W/targets.json"
  printf '#!/usr/bin/env bash\nexec python3 %q "$@"\n' "$STUB" > "$W/door"; chmod +x "$W/door"
  python3 -c 'import json;print(json.dumps({"data":[{"name":"wine-diary","ownedBy":"principal-silas","inRepository":"https://jeffbridwell.com/chorus#repository-wine-diary","hasDomain":["wine-diary-a","wine-diary-b"]}]}))' > "$W/products.json"
  export CHORUS_HOME="$W/repos/chorus" PRODUCT_REPOS_DIR="$W/repos" CRAWL_PRODUCTS_DOOR="$W/door" CRAWL_PRODUCTS_JSON="$W/products.json"
  export STRICT_DOOR_DIR="$W/door-state" STRICT_DOOR_TARGETS="$W/targets.json"
}
teardown() { rm -rf "$W"; }

added() { [ -f "$W/door-state/writes" ] || { echo 0; return; }; grep -c "^$1 athena-add " "$W/door-state/writes" || true; }
add() { DOOR_CLASS="$1" run "$W/door" athena-add "$2" "$3"; }

@test "ADR, Page and Endpoint rows are taken by a door applying its create rules, with the names its mint takes" {
  run "$SCRIPT" --domains wine-diary --owner silas
  [ "$status" -eq 0 ]
  [[ "$output" != *"REFUSED"* ]] || return 1
  [ "$(added decisions/adrs)" -eq 1 ]
  [ "$(added code/pages)" -eq 1 ]
  [ "$(added code/endpoints)" -eq 1 ]
  grep -q '^code/endpoints athena-add wine-diary-ep-get-wd-bottles .*"hasKind": "code".*"inRepository": "wine-diary"' "$W/door-state/writes"
  grep -q '^decisions/adrs athena-add wine-diary-0001-one-diary .*"inRepository": "wine-diary"' "$W/door-state/writes"
}

@test "NP: the planner sending repository-wine-diary and code-kind-code again is refused by name (double-prefix), nothing added" {
  P="$W/repos/chorus/platform/scripts/lib/product-domain-plan.py"
  [ "$(grep -c '"inRepository": repo_edge(repo)' "$P")" -eq 3 ] || { echo "the inRepository lines moved: this proof proves nothing"; return 1; }
  sed -i '' -e 's|"inRepository": repo_edge(repo)|"inRepository": repo|' -e 's|^CODE_KIND = "code"|CODE_KIND = "code-kind-code"|' "$P"
  grep -q '^CODE_KIND = "code-kind-code"' "$P" || return 1
  run "$SCRIPT" --domains wine-diary --owner silas
  [ "$status" -ne 0 ]
  [[ "$output" == *"wine-diary-0001-one-diary: athena-add REFUSED"* ]] || return 1
  [[ "$output" == *"wine-diary-page-index: athena-add REFUSED"* ]] || return 1
  [[ "$output" == *"wine-diary-ep-get-wd-bottles: athena-add REFUSED"* ]] || return 1
  [[ "$output" == *"double-prefix"* ]] || return 1
  [ "$(added decisions/adrs)" -eq 0 ] && [ "$(added code/pages)" -eq 0 ] && [ "$(added code/endpoints)" -eq 0 ]
}

@test "NP (rule 3, from the door's schema): an off-model key is refused; a key the shape has but the 5117 set never sent is taken" {
  add code/pages p1 '{"route":"/","filePath":"web/a.html","hasKind":"code","bogusField":"x"}'
  [ "$status" -eq 1 ]
  [[ "$output" == *"off-model property 'bogusField' is not in the shape"* ]] || return 1
  add code/pages p1 '{"route":"/","filePath":"web/a.html","hasKind":"code","comment":"x"}'
  [ "$status" -eq 0 ]
}

@test "NP (rule 8, from the door's schema): a create missing a required field is refused by its name" {
  add code/pages p2 '{"filePath":"web/a.html","hasKind":"code"}'
  [ "$status" -eq 1 ]
  [[ "$output" == *"'route' is required by the shape"* ]] || return 1
  add code/pages p2 '{"filePath":"web/a.html","hasKind":"code","route":"/"}'
  [ "$status" -eq 0 ]
}

@test "NP (rules 12-13): an edge to a row the store does not hold, or of the wrong class, is refused" {
  add decisions/adrs a1 '{"label":"x","filePath":"docs/adr/0001-x.md","hasDomain":"wine-diary-zzz"}'
  [ "$status" -eq 1 ]
  [[ "$output" == *"unknown-target: hasDomain"*"wine-diary-zzz"* ]] || return 1
  add decisions/adrs a1 '{"label":"x","filePath":"docs/adr/0001-x.md","inRepository":"not-a-repo"}'
  [ "$status" -eq 1 ]
  [[ "$output" == *"shape-violation: inRepository"*"is not a Repository"* ]] || return 1
  add decisions/adrs a1 '{"label":"x","filePath":"docs/adr/0001-x.md","inRepository":"wine-diary","hasDomain":"wine-diary-a"}'
  [ "$status" -eq 0 ]
}

@test "NP (rules 9-10, KINDS read from source): flip Domain to prefixed in a copy and hasDomain mints domain-<name>" {
  cp "$ROOT/platform/services/athena-model/src/lib.rs" "$W/lib.rs"
  grep -q '("domain", "Domain", true)' "$W/lib.rs" || { echo "the Domain KINDS row moved: this proof proves nothing"; return 1; }
  sed -i '' 's/("domain", "Domain", true)/("domain", "Domain", false)/' "$W/lib.rs"
  STRICT_DOOR_KINDS_SRC="$W/lib.rs" add decisions/adrs a2 '{"label":"x","filePath":"docs/adr/0002-x.md","hasDomain":"wine-diary-a"}'
  [ "$status" -eq 1 ]
  [[ "$output" == *"unknown-target: hasDomain"*"domain-wine-diary-a"* ]] || return 1
  # a source with no KINDS table is a loud failure, not a pass
  echo '// nothing here' > "$W/empty.rs"
  STRICT_DOOR_KINDS_SRC="$W/empty.rs" add decisions/adrs a2 '{"label":"x","filePath":"docs/adr/0002-x.md","hasDomain":"wine-diary-a"}'
  [ "$status" -eq 3 ]
  [[ "$output" == *"no KINDS table"* ]] || return 1
  # and the control: the real source takes it
  add decisions/adrs a2 '{"label":"x","filePath":"docs/adr/0002-x.md","hasDomain":"wine-diary-a"}'
  [ "$status" -eq 0 ]
}

@test "NP: a repository name without the repository- prefix is refused by name, never chopped" {
  run python3 -c 'import importlib.util,sys;s=importlib.util.spec_from_file_location("p",sys.argv[1]);m=importlib.util.module_from_spec(s);s.loader.exec_module(m);print(m.repo_edge(sys.argv[2]))' "$ROOT/platform/scripts/lib/product-domain-plan.py" wine-diary
  [ "$status" -ne 0 ]
  [[ "$output" == *"'wine-diary' is not a repository-<name> row name"* ]] || return 1
  run python3 -c 'import importlib.util,sys;s=importlib.util.spec_from_file_location("p",sys.argv[1]);m=importlib.util.module_from_spec(s);s.loader.exec_module(m);print(m.repo_edge(sys.argv[2]))' "$ROOT/platform/scripts/lib/product-domain-plan.py" repository-wine-diary
  [ "$status" -eq 0 ] && [ "$output" = wine-diary ]
}

@test "NP: with the door unreachable the stub fails loudly and the crawl writes nothing" {
  OWLAPI=http://127.0.0.1:9 add code/pages p3 '{"route":"/","filePath":"web/a.html","hasKind":"code"}'
  [ "$status" -eq 3 ]
  [[ "$output" == *"strict door: cannot read http://127.0.0.1:9/v1/schema/page"* ]] || return 1
  OWLAPI=http://127.0.0.1:9 run "$SCRIPT" --domains wine-diary --owner silas
  [ "$status" -ne 0 ]
  [ "$(added code/pages)" -eq 0 ]
}
