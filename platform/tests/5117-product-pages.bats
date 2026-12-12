#!/usr/bin/env bats
# @test-type: unit — crawl-products writes a product's Page rows, against a fixture repo and a stub door
# @domain: tests
# @card: #5117
# #5117 AC2 (UI Pages): the product owner's task writes one Page row per web/*.html, id
# <product>-page-<stem>, route from the path, inRepository the product's repo, hasDomain every
# domain its @domain line names; no line, no domain (never guessed). Same rules as ADRs
# (Silas 12-11 20:42). NEGATIVE PROOFS: a page naming a domain outside the product is refused;
# a deleted page's row is deleted, scoped by repo; Chorus's pages are never touched.

ROOT="$(cd "$BATS_TEST_DIRNAME/../.." && pwd)"
SCRIPT="$ROOT/platform/scripts/crawl-products"
C="https://jeffbridwell.com/chorus#"

setup() {
  W="$(mktemp -d)"
  mkdir -p "$W/repos/chorus/platform/scripts/lib" "$W/repos/wine-diary/web"
  git init -q "$W/repos/chorus"; git init -q "$W/repos/wine-diary"
  cp "$ROOT/platform/scripts/lib/product-domain-plan.py" "$W/repos/chorus/platform/scripts/lib/"
  echo '[{"name":"athena-x-html","filePath":"platform/api/public/athena/x.html","inRepository":"repository-chorus"},{"name":"wine-diary-page-old","filePath":"web/old.html","inRepository":"chorus:repository-wine-diary"}]' > "$W/pages"
  echo '[]' > "$W/adrs"
  cat > "$W/door" <<EOF
#!/usr/bin/env bash
case "\$1" in
  list) case "\$DOOR_CLASS" in code/pages) cat "$W/pages" ;; *) cat "$W/adrs" ;; esac ;;
  exists) false ;;
  athena-set|athena-add|athena-delete) echo "\$DOOR_CLASS \$1 \$2 \$3" >> "$W/writes" ;;
esac
EOF
  chmod +x "$W/door"
  python3 -c 'import json;print(json.dumps({"data":[{"name":"wine-diary","ownedBy":"principal-silas","inRepository":"https://jeffbridwell.com/chorus#repository-wine-diary","hasDomain":["wine-diary-a","wine-diary-b"]}]}))' > "$W/products.json"
  export CHORUS_HOME="$W/repos/chorus" PRODUCT_REPOS_DIR="$W/repos" CRAWL_PRODUCTS_DOOR="$W/door" CRAWL_PRODUCTS_JSON="$W/products.json"
  page index ""
}
teardown() { rm -rf "$W"; }

# page <stem> <@domain words or empty>
page() {
  { printf '<!doctype html>\n'; [ -n "$2" ] && printf '<!-- @domain: %s -->\n' "$2"; printf '<title>Wine Diary</title>\n'; } > "$W/repos/wine-diary/web/$1.html"
}
field() { grep "^code/pages athena-add $1 " "$W/writes" | sed "s/^code\/pages athena-add $1 //" | python3 -c 'import json,sys;print(json.dumps(json.loads(sys.stdin.read()).get(sys.argv[1],"ABSENT")))' "$2"; }

@test "web/index.html is a Page row: id, route /, title, repo, no domain until it names one" {
  run "$SCRIPT" --domains wine-diary --owner silas
  [ "$status" -eq 0 ]
  [ "$(field wine-diary-page-index route)" = '"/"' ]
  [ "$(field wine-diary-page-index label)" = '"Wine Diary"' ]
  [ "$(field wine-diary-page-index filePath)" = '"web/index.html"' ]
  [ "$(field wine-diary-page-index inRepository)" = '"wine-diary"' ]   # local name (#5119), mint adds repository- (#5118)
  [ "$(field wine-diary-page-index hasKind)" = '"code"' ]              # mint adds code-kind- (#5118)
  [ "$(field wine-diary-page-index hasDomain)" = null ]   # no line: no domain (null), never guessed
}

@test "a page's @domain line gives every domain it names" {
  page index "wine-diary-a wine-diary-b"
  run "$SCRIPT" --domains wine-diary --owner silas
  [ "$status" -eq 0 ]
  [ "$(field wine-diary-page-index hasDomain)" = '["wine-diary-a", "wine-diary-b"]' ]
}

@test "NP: a page naming a domain outside the product is refused, nothing written for pages" {
  page index "wine-diary-a search"
  run "$SCRIPT" --domains wine-diary --owner silas
  [ "$status" -ne 0 ]
  [[ "$output" == *"page rows REFUSED: web/index.html names search, not a domain of wine-diary"* ]] || return 1
  ! grep -q '^code/pages' "$W/writes" 2>/dev/null || return 1
  # and the proof can go red: the product's own domain only, and it is written
  page index "wine-diary-a"
  run "$SCRIPT" --domains wine-diary --owner silas
  [ "$status" -eq 0 ]
  grep -q '^code/pages athena-add wine-diary-page-index' "$W/writes"
}

@test "NP: a deleted page's row is deleted; Chorus's pages are never touched" {
  run "$SCRIPT" --domains wine-diary --owner silas
  grep -q '^code/pages athena-delete wine-diary-page-old' "$W/writes"
  ! grep -q 'athena-x-html' "$W/writes" || return 1
}
