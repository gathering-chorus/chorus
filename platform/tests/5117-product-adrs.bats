#!/usr/bin/env bats
# @test-type: unit — crawl-products writes a product's ADR rows, against a fixture repo and a stub door
# @domain: tests
# @card: #5117
# #5117 AC2 (Decisions): the product owner's task writes one ADR row per docs/adr/NNNN-*.md,
# id <product>-<stem>, hasDomain EVERY domain its @domain line names, inRepository the
# product's repo (Silas 12-11 20:31, 20:35). Only that product's rows are replaced.
# NEGATIVE PROOFS: '@domain: a b' gives both, not the first word only; a deleted .md removes
# its row; Chorus's own ADRs are never touched; a product with no repository is refused;
# another owner's task writes no ADRs; a named domain the Product does not list is skipped.

ROOT="$(cd "$BATS_TEST_DIRNAME/../.." && pwd)"
SCRIPT="$ROOT/platform/scripts/crawl-products"
C="https://jeffbridwell.com/chorus#"

setup() {
  W="$(mktemp -d)"
  mkdir -p "$W/repos/chorus/platform/scripts/lib" "$W/repos/wine-diary/docs/adr"
  git init -q "$W/repos/chorus"; git init -q "$W/repos/wine-diary"
  cp "$ROOT/platform/scripts/lib/product-domain-plan.py" "$W/repos/chorus/platform/scripts/lib/"
  # the door: ADR rows listed from a file; every write kept, with the class it went to
  echo '[{"name":"adr-041","filePath":"roles/silas/adr/ADR-041-x.md"},{"name":"wine-diary-0009-gone","filePath":"docs/adr/0009-gone.md","inRepository":"chorus:repository-wine-diary"}]' > "$W/adrs"
  cat > "$W/door" <<EOF
#!/usr/bin/env bash
case "\$1" in
  served) echo '["label","name"]' ;;
  list) cat "$W/adrs" ;;
  exists) false ;;
  athena-set|athena-add|athena-delete) echo "\$DOOR_CLASS \$1 \$2 \$3" >> "$W/writes" ;;
esac
EOF
  chmod +x "$W/door"
  export CHORUS_HOME="$W/repos/chorus" PRODUCT_REPOS_DIR="$W/repos" CRAWL_PRODUCTS_DOOR="$W/door"
  products
  adr 0001-one-diary "wine-diary-a"
}
teardown() { rm -rf "$W"; }

# products [inRepository] — wine-diary, owned by silas, two domains
products() {
  python3 -c 'import json,sys;print(json.dumps({"data":[{"name":"wine-diary","ownedBy":"principal-silas","inRepository":sys.argv[1],"hasDomain":["wine-diary-a","wine-diary-b"]}]}))' "${1-https://jeffbridwell.com/chorus#repository-wine-diary}" > "$W/products.json"
  export CRAWL_PRODUCTS_JSON="$W/products.json"
}
adr() { printf '# ADR-%s: a decision\n<!--\n# @domain: %s\n-->\n\nStatus: Accepted\n' "${1%%-*}" "$2" > "$W/repos/wine-diary/docs/adr/$1.md"; }
write_of() { grep " $1 " "$W/writes" | grep "^decisions/adrs athena-add" | sed "s/^.* $1 //"; }
field() { write_of "$1" | python3 -c 'import json,sys;print(json.dumps(json.loads(sys.stdin.read()).get(sys.argv[1],"ABSENT")))' "$2"; }

@test "each docs/adr file is an ADR row: id <product>-<stem>, its title, its path, its repo, its domain" {
  run "$SCRIPT" --domains wine-diary --owner silas
  [ "$status" -eq 0 ]
  [ "$(field wine-diary-0001-one-diary label)" = '"ADR-0001: a decision"' ]
  [ "$(field wine-diary-0001-one-diary filePath)" = '"docs/adr/0001-one-diary.md"' ]
  # edges are local names: the door's create refuses a full IRI (#5119)
  [ "$(field wine-diary-0001-one-diary inRepository)" = '"wine-diary"' ]   # the mint adds repository- (#5118)
  [ "$(field wine-diary-0001-one-diary hasDomain)" = '"wine-diary-a"' ]
}

@test "NP: '@domain: a b' gives both domains, not the first word only" {
  adr 0002-shared "wine-diary-a wine-diary-b"
  run "$SCRIPT" --domains wine-diary --owner silas
  [ "$(field wine-diary-0002-shared hasDomain)" = '["wine-diary-a", "wine-diary-b"]' ]
  # and the proof can go red: the first-word reader (declared_domain's rule) would give one
  first=$(sed -n 's/^# @domain: \([a-z0-9-]*\).*/\1/p' "$W/repos/wine-diary/docs/adr/0002-shared.md")
  [ "$first" = wine-diary-a ]
}

@test "NP: a deleted .md removes its row; Chorus's own ADRs are never touched" {
  run "$SCRIPT" --domains wine-diary --owner silas
  [ "$status" -eq 0 ]
  grep -q '^decisions/adrs athena-delete wine-diary-0009-gone' "$W/writes"
  ! grep -q 'adr-041' "$W/writes" || return 1
  [[ "$output" == *"wine-diary-0009-gone deleted: its file is gone"* ]] || return 1
  # and the proof can go red: put the file back, and its row stays
  adr 0009-gone "wine-diary-a"; rm -f "$W/writes"
  run "$SCRIPT" --domains wine-diary --owner silas
  ! grep -q 'athena-delete' "$W/writes" || return 1
}

@test "NP: a product with no repository is refused, no ADR planned" {
  # crawl-products never reaches a product with no repo (it is not crawled at all), so the
  # planner's own refusal is proved directly: no row may carry a docs/adr path without its repo
  P="$ROOT/platform/scripts/lib/product-domain-plan.py"
  run python3 "$P" adrs wine-diary "$W" "$W/repos/wine-diary"
  [ "$status" -eq 0 ]
  products ""; cp "$W/products.json" "$W/p2"; mkdir -p "$W/d2"; cp "$W/p2" "$W/d2/products.json"
  run python3 "$P" adrs wine-diary "$W/d2" "$W/repos/wine-diary"
  [ "$status" -eq 2 ]
  [[ "$output" == *"wine-diary names no repository (inRepository)"* ]] || return 1
  [[ "$output" != *"docs/adr/"* ]] || return 1
}

@test "NP: another owner's task writes no ADRs (they are the Product owner's)" {
  run "$SCRIPT" --domains wine-diary --owner wren
  [ "$status" -eq 0 ]
  [[ "$output" == *"ADR rows are silas's (the Product's owner), not written as wren"* ]] || return 1
  ! grep -q '^decisions/adrs' "$W/writes" 2>/dev/null || return 1
}

@test "a named domain the Product does not list is skipped by name" {
  adr 0003-stray "wine-diary-a chorus-pulse"
  run "$SCRIPT" --domains wine-diary --owner silas
  [ "$status" -eq 0 ]
  [[ "$output" == *"wine-diary-0003-stray skipped: hasDomain chorus-pulse (not a domain of wine-diary)"* ]] || return 1
  [ "$(field wine-diary-0003-stray hasDomain)" = '"wine-diary-a"' ]
}

@test "a file that is not NNNN-name.md is not an ADR" {
  printf '# notes\n' > "$W/repos/wine-diary/docs/adr/README.md"
  run "$SCRIPT" --domains wine-diary --owner silas
  ! grep -q 'README' "$W/writes" || return 1
}

@test "NP (the shape): an ADR under docs/adr with no inRepository is refused; Chorus's own need none" {
  command -v shacl >/dev/null || { echo "shacl (Jena) is not on PATH — this check cannot run, so it fails"; return 1; }
  cat > "$W/d.ttl" <<TTL
@prefix chorus: <${C}> .
@prefix rdfs: <http://www.w3.org/2000/01/rdf-schema#> .
chorus:principal-silas a chorus:Principal .
chorus:repository-wine-diary a chorus:Repository .
chorus:wine-diary-a a chorus:Domain .
chorus:wine-diary-0001-x a chorus:ADR ; rdfs:label "x" ; chorus:ownedBy chorus:principal-silas ; chorus:filePath "docs/adr/0001-x.md" ; chorus:hasDomain chorus:wine-diary-a .
chorus:wine-diary-0002-y a chorus:ADR ; rdfs:label "y" ; chorus:ownedBy chorus:principal-silas ; chorus:filePath "docs/adr/0002-y.md" ; chorus:inRepository chorus:repository-wine-diary .
chorus:adr-041 a chorus:ADR ; rdfs:label "z" ; chorus:ownedBy chorus:principal-silas ; chorus:filePath "roles/silas/adr/ADR-041-z.md" .
TTL
  run shacl validate --shapes "$ROOT/roles/silas/ontology/session-model-4302.ttl" --data "$W/d.ttl"
  [ "$(grep -c 'sh:focusNode' <<<"$output")" -eq 1 ]
  grep -q 'sh:focusNode *chorus:wine-diary-0001-x' <<<"$output"
  grep -q 'names that repo (chorus:inRepository)' <<<"$output"
}

@test "NP: a product named 'wine' never deletes wine-diary's ADR rows (the repo must match too)" {
  # 'wine' with its own repo; wine-diary-0009-gone matches the 'wine-' prefix and a docs/adr path
  mkdir -p "$W/repos/wine/docs/adr"; git init -q "$W/repos/wine"
  python3 -c 'import json;print(json.dumps({"data":[{"name":"wine","ownedBy":"principal-silas","inRepository":"https://jeffbridwell.com/chorus#repository-wine","hasDomain":[]}]}))' > "$W/products.json"
  run "$SCRIPT" --domains wine --owner silas
  [ "$status" -eq 0 ]
  ! grep -q 'athena-delete wine-diary-0009-gone' "$W/writes" 2>/dev/null || return 1
  # and the proof can go red: the same row in wine's repo is wine's, and goes
  sed -i '' 's/repository-wine-diary/repository-wine/' "$W/adrs"
  run "$SCRIPT" --domains wine --owner silas
  grep -q 'athena-delete wine-diary-0009-gone' "$W/writes"
}
