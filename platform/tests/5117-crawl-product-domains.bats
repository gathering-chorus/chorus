#!/usr/bin/env bats
# @test-type: unit — crawl-products loads a product's domain rows, against fixture repos and a stub door
# @domain: tests
# @card: #5117
# #5117 AC1: crawl-products loads a product's designing/data/domain-instances.ttl and is the
# one writer of that product's Domain rows: each row is written whole through the door
# (athena-set naming every served field, the ttl's value or null; athena-add for a new row)
# by the runner task chorus-crawl-product-domains-<owner>, which runs as the row's owner
# (Silas 12-11 20:17-20:21).
# NEGATIVE PROOFS: NP1 a gap removed from the ttl is nulled; NP2 a Domain the Product does
# not list is refused, nothing written; NP3 an owner with no task is refused by name, never
# written as kade; NP4 a path or an unknown product is refused, nothing written; NP5 a
# prefix the ttl does not declare: riot refuses, nothing written.

ROOT="$(cd "$BATS_TEST_DIRNAME/../.." && pwd)"
SCRIPT="$ROOT/platform/scripts/crawl-products"
C="https://jeffbridwell.com/chorus#"

setup() {
  W="$(mktemp -d)"
  mkdir -p "$W/repos/chorus/platform/scripts/lib" "$W/repos/wine-diary/designing/data"
  git init -q "$W/repos/chorus"; git init -q "$W/repos/wine-diary"
  cp "$ROOT/platform/scripts/lib/product-domain-plan.py" "$W/repos/chorus/platform/scripts/lib/"
  printf '#!/usr/bin/env bash\nexit 0\n' > "$W/run"
  # the task: records who it ran as, then runs crawl-products' own task mode
  printf '#!/usr/bin/env bash\necho "$1" >> %s/ran-as\nexec %s --domains "$2" --owner "$1"\n' "$W" "$SCRIPT" > "$W/task"
  # the door: Domain's served fields; rows that exist; every write kept
  cat > "$W/door" <<EOF
#!/usr/bin/env bash
case "\$1" in
  served) echo '["atStep","comment","definesVocabulary","dependsOn","foldNote","gapCard","hosts","inLayer","label","name","ownedBy","purpose","status"]' ;;
  exists) grep -qx "\$2" "$W/existing" 2>/dev/null ;;
  athena-set|athena-add) echo "\$1 \$2 \$3" >> "$W/writes" ;;
esac
EOF
  chmod +x "$W/run" "$W/task" "$W/door"
  echo chorus-crawl-product-domains-silas > "$W/tasks"
  echo wine-diary-a > "$W/existing"
  export CHORUS_HOME="$W/repos/chorus" PRODUCT_REPOS_DIR="$W/repos" CRAWL_PRODUCTS_RUN="$W/run" \
    CRAWL_PRODUCTS_TASK="$W/task" CRAWL_PRODUCTS_TASKS="$W/tasks" CRAWL_PRODUCTS_DOOR="$W/door"
  products wine-diary-a wine-diary-b
}
teardown() { rm -rf "$W"; }

products() {
  python3 -c 'import json,sys;print(json.dumps({"data":[{"name":"wine-diary","inRepository":"repository-wine-diary","hasDomain":sys.argv[1:]},{"name":"chorus","inRepository":"repository-chorus","hasDomain":[]}]}))' "$@" > "$W/products.json"
  export CRAWL_PRODUCTS_JSON="$W/products.json"
}

TTL() { echo "$W/repos/wine-diary/designing/data/domain-instances.ttl"; }

# ttl <owner> <domain>... — each depends on wine-diary-a and defines a wine-diary: class
ttl() {
  local owner="$1"; shift
  printf '@prefix chorus: <%s> .\n@prefix wd: <https://jeffbridwell.com/wine-diary#> .\n@prefix rdfs: <http://www.w3.org/2000/01/rdf-schema#> .\n' "$C" > "$(TTL)"
  for d in "$@"; do
    printf 'chorus:%s a chorus:Domain ; rdfs:label "%s" ; chorus:ownedBy chorus:principal-%s ;\n    chorus:status "building" ; chorus:gaps "none yet" ;\n    chorus:hosts chorus:service-wine-diary-api ;\n    chorus:dependsOn chorus:wine-diary-a ; chorus:definesVocabulary wd:Bottle .\n' "$d" "$d" "$owner" >> "$(TTL)"
  done
}

write_of() { grep " $1 " "$W/writes" | sed "s/^[a-z-]* $1 //"; }
field() { write_of "$1" | python3 -c 'import json,sys;print(json.dumps(json.loads(sys.stdin.read()).get(sys.argv[1],"ABSENT")))' "$2"; }

@test "each row is written through the door, as its owner, after the files crawl" {
  ttl silas wine-diary-a wine-diary-b
  run "$SCRIPT"
  [ "$status" -eq 0 ]
  [ "$(cat "$W/ran-as")" = silas ]
  grep -q '^athena-set wine-diary-a ' "$W/writes"   # it exists: changed
  grep -q '^athena-add wine-diary-b ' "$W/writes"   # it does not: added
  [[ "$output" == *"wine-diary — domain rows: 2 written"* ]] || return 1
  [[ "$output" == *"crawled=1 failed=0"* ]] || return 1
}

@test "dependsOn and definesVocabulary wait for the door fix: named, neither set nor nulled" {
  ttl silas wine-diary-a
  run "$SCRIPT"
  [ "$status" -eq 0 ]
  [[ "$output" == *"wine-diary-a skipped: dependsOn (waits for the door fix: it would be written wrong)"* ]] || return 1
  [[ "$output" == *"wine-diary-a skipped: definesVocabulary (waits for the door fix: it would be written wrong)"* ]] || return 1
  [ "$(field wine-diary-a dependsOn)" = '"ABSENT"' ]
  [ "$(field wine-diary-a definesVocabulary)" = '"ABSENT"' ]
  # what is written goes whole: an IRI as an absolute IRI, a literal as its text
  [ "$(field wine-diary-a hosts)" = "\"${C}service-wine-diary-api\"" ]
  [ "$(field wine-diary-a label)" = '"wine-diary-a"' ]
}

@test "gaps and status are skipped by name, never written (#5045)" {
  ttl silas wine-diary-a
  run "$SCRIPT"
  [ "$status" -eq 0 ]
  [[ "$output" == *"wine-diary-a skipped: gaps (off Domain since #5045)"* ]] || return 1
  [[ "$output" == *"wine-diary-a skipped: status (off Domain since #5045)"* ]] || return 1
  [ "$(field wine-diary-a gaps)" = '"ABSENT"' ]
  [ "$(field wine-diary-a status)" = '"ABSENT"' ]
}

@test "NP1: a gap removed from the ttl is written as null, so it leaves the store" {
  ttl silas wine-diary-a wine-diary-b
  run "$SCRIPT"
  [ "$(field wine-diary-a hosts)" != null ]
  # take hosts off wine-diary-a only: the product still uses hosts, so a's is nulled
  python3 - "$(TTL)" <<'PY'
import sys; p = sys.argv[1]; s = open(p).read()
open(p, "w").write(s.replace("    chorus:hosts chorus:service-wine-diary-api ;\n", "", 1))
PY
  rm -f "$W/writes"
  run "$SCRIPT"
  [ "$status" -eq 0 ]
  [ "$(field wine-diary-a hosts)" = null ]
  [ "$(field wine-diary-b hosts)" = "\"${C}service-wine-diary-api\"" ]
}

@test "NP: a field only Chorus sets (gapCard, foldNote) is never touched by the crawl" {
  ttl silas wine-diary-a
  run "$SCRIPT"
  [ "$status" -eq 0 ]
  [ "$(field wine-diary-a foldNote)" = '"ABSENT"' ]
  [ "$(field wine-diary-a gapCard)" = '"ABSENT"' ]
  # and the proof can go red: once the product's ttl uses foldNote, a row without it is nulled
  printf 'chorus:wine-diary-b a chorus:Domain ; rdfs:label "b" ; chorus:ownedBy chorus:principal-silas ; chorus:foldNote "Logs: none yet" .\n' >> "$(TTL)"
  rm -f "$W/writes"
  run "$SCRIPT"
  [ "$(field wine-diary-a foldNote)" = null ]
}

@test "NP: an IRI outside chorus: is skipped by name, whatever the field, never rewritten" {
  ttl silas wine-diary-a
  sed -i '' 's/chorus:hosts chorus:service-wine-diary-api/chorus:hosts wd:x/' "$(TTL)"
  run "$SCRIPT"
  [ "$status" -eq 0 ]
  [[ "$output" == *"wine-diary-a skipped: hosts https://jeffbridwell.com/wine-diary#x (an IRI outside chorus: waits for the door fix)"* ]] || return 1
  [ "$(field wine-diary-a hosts)" = '"ABSENT"' ]
}

@test "NP2: a Domain the Product does not list is refused, nothing written" {
  ttl silas wine-diary-a chorus-pulse
  run "$SCRIPT"
  [ "$status" -ne 0 ]
  [[ "$output" == *"wine-diary — domain rows REFUSED: chorus-pulse is not a domain of wine-diary"* ]] || return 1
  [ ! -f "$W/writes" ]
  products wine-diary-a chorus-pulse
  run "$SCRIPT"
  [ "$status" -eq 0 ]
  [ -f "$W/writes" ]
}

@test "NP3: an owner with no runner task is refused by name, never written as kade" {
  ttl wren wine-diary-a
  run "$SCRIPT"
  [ "$status" -ne 0 ]
  [[ "$output" == *"no runner task to write as the owner: chorus-crawl-product-domains-wren (never written as kade)"* ]] || return 1
  [ ! -f "$W/ran-as" ]; [ ! -f "$W/writes" ]
  echo chorus-crawl-product-domains-wren >> "$W/tasks"
  run "$SCRIPT"
  [ "$status" -eq 0 ]
  [ "$(cat "$W/ran-as")" = wren ]
}

@test "NP4: the task takes a product name only: a path or an unknown product is refused, nothing written" {
  ttl silas wine-diary-a
  run "$SCRIPT" --domains wine-diary --owner silas --ttl /tmp/evil.ttl
  [ "$status" -eq 3 ]
  run "$SCRIPT" --domains /tmp/evil.ttl --owner silas
  [ "$status" -eq 3 ]
  run "$SCRIPT" --domains stray --owner silas
  [ "$status" -eq 3 ]
  [[ "$output" == *"no Product row named stray"* ]] || return 1
  [ ! -f "$W/writes" ]
  # and the proof can go red: the product by name is written
  run "$SCRIPT" --domains wine-diary --owner silas
  [ "$status" -eq 0 ]
  [ -f "$W/writes" ]
}

@test "NP5: a prefix the ttl does not declare: riot refuses, nothing written" {
  ttl silas wine-diary-a
  sed -i '' 's/^@prefix wd: .*$//' "$(TTL)"
  run "$SCRIPT"
  [ "$status" -ne 0 ]
  [[ "$output" == *"domain rows REFUSED: riot cannot read the ttl"* ]] || return 1
  [ ! -f "$W/writes" ]
}

# #5117 reopen (12-12 15:30): the scheduled crawl runs with launchd's default PATH, which has no
# Homebrew riot, and every pass said "riot cannot read the ttl" about a ttl riot reads fine
@test "with launchd's default PATH (no riot on it), riot is found by its path and the rows are written" {
  ttl silas wine-diary-a wine-diary-b
  PATH=/usr/bin:/bin:/usr/sbin:/sbin run "$SCRIPT"
  [ "$status" -eq 0 ]
  [[ "$output" == *"wine-diary — domain rows: 2 written"* ]] || return 1
}

@test "NP: a riot that cannot be found is said so by name, never as 'riot cannot read the ttl'" {
  ttl silas wine-diary-a
  CRAWL_PRODUCTS_RIOT=/nonexistent/riot run "$SCRIPT"
  [ "$status" -ne 0 ]
  [[ "$output" == *"riot not found"* ]] || return 1
  [[ "$output" != *"riot cannot read"* ]] || return 1
  [ ! -f "$W/writes" ]
}

@test "the task writes only its own owner's rows" {
  ttl silas wine-diary-a
  printf 'chorus:wine-diary-b a chorus:Domain ; rdfs:label "b" ; chorus:ownedBy chorus:principal-wren .\n' >> "$(TTL)"
  run "$SCRIPT" --domains wine-diary --owner silas
  [ "$status" -eq 0 ]
  ! grep -q ' wine-diary-b ' "$W/writes" || return 1
}

@test "a row with no owner is refused by name" {
  ttl silas wine-diary-a
  sed -i '' 's/ chorus:ownedBy chorus:principal-silas ;//' "$(TTL)"
  run "$SCRIPT"
  [ "$status" -ne 0 ]
  [[ "$output" == *"wine-diary-a has no single owner (ownedBy)"* ]] || return 1
}

@test "a product with no domain-instances.ttl is said, nothing written, not a failure" {
  run "$SCRIPT"
  [ "$status" -eq 0 ]
  [[ "$output" == *"wine-diary — no designing/data/domain-instances.ttl, no domain rows"* ]] || return 1
  [ ! -f "$W/ran-as" ]
}

@test "a refused task fails the run, by owner" {
  ttl silas wine-diary-a
  printf '#!/usr/bin/env bash\nexit 1\n' > "$W/task"
  run "$SCRIPT"
  [ "$status" -ne 0 ]
  [[ "$output" == *"wine-diary — domain rows FAILED for owner silas"* ]] || return 1
}

@test "--list and --root write nothing" {
  ttl silas wine-diary-a
  run "$SCRIPT" --list
  [ "$status" -eq 0 ]
  run "$SCRIPT" --root wine-diary
  [ "$status" -eq 0 ]
  [ ! -f "$W/writes" ]
}
