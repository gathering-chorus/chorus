#!/usr/bin/env bats
# @test-type: unit — crawl-products writes a product's Endpoint rows, against a fixture repo and a stub door
# @domain: tests
# @card: #5117
# #5117 AC3 (API Contract): the product owner's task writes one Endpoint row per path x method
# in api/surfaces/<Class>.openapi.json, hasDomain the product domain whose ttl definesVocabulary
# names the class (Silas 12-11 21:26), id <product>-ep-<method>-<path slug> (21:28).
# NEGATIVE PROOFS: a surface whose class no product domain defines is refused by name; reordering
# two paths changes no row; a removed path's row is deleted, scoped by repo.

ROOT="$(cd "$BATS_TEST_DIRNAME/../.." && pwd)"
SCRIPT="$ROOT/platform/scripts/crawl-products"
C="https://jeffbridwell.com/chorus#"

setup() {
  W="$(mktemp -d)"
  mkdir -p "$W/repos/chorus/platform/scripts/lib" "$W/repos/wine-diary/api/surfaces" "$W/repos/wine-diary/designing/data"
  git init -q "$W/repos/chorus"; git init -q "$W/repos/wine-diary"
  cp "$ROOT/platform/scripts/lib/product-domain-plan.py" "$W/repos/chorus/platform/scripts/lib/"
  printf '@prefix chorus: <%s> .\n@prefix wd: <https://jeffbridwell.com/wine-diary#> .\nchorus:wine-diary-a a chorus:Domain ; chorus:ownedBy chorus:principal-silas ; chorus:definesVocabulary wd:Bottle .\n' "$C" \
    > "$W/repos/wine-diary/designing/data/domain-instances.ttl"
  echo '[{"name":"wine-diary-ep-get-gone","filePath":"api/surfaces/Bottle.openapi.json","inRepository":"chorus:repository-wine-diary"},{"name":"get-1762cdee","filePath":"directing/x.ts","inRepository":"repository-chorus"}]' > "$W/endpoints"
  cat > "$W/door" <<EOF
#!/usr/bin/env bash
case "\$1" in
  served) echo '["label","name"]' ;;
  list) case "\$DOOR_CLASS" in code/endpoints) cat "$W/endpoints" ;; *) echo '[]' ;; esac ;;
  exists) false ;;
  athena-set|athena-add|athena-delete) echo "\$DOOR_CLASS \$1 \$2 \$3" >> "$W/writes" ;;
esac
EOF
  chmod +x "$W/door"
  python3 -c 'import json;print(json.dumps({"data":[{"name":"wine-diary","ownedBy":"principal-silas","inRepository":"https://jeffbridwell.com/chorus#repository-wine-diary","hasDomain":["wine-diary-a"]}]}))' > "$W/products.json"
  export CHORUS_HOME="$W/repos/chorus" PRODUCT_REPOS_DIR="$W/repos" CRAWL_PRODUCTS_DOOR="$W/door" CRAWL_PRODUCTS_JSON="$W/products.json"
  surface Bottle '"/wd/bottles": {"get": {}, "post": {}}, "/wd/bottles/{name}": {"get": {}}'
}
teardown() { rm -rf "$W"; }

surface() { printf '{"openapi": "3.1.0", "paths": {%s}}\n' "$2" > "$W/repos/wine-diary/api/surfaces/$1.openapi.json"; }
eps() { grep '^code/endpoints athena-add' "$W/writes" | awk '{print $3}' | sort; }
field() { grep "^code/endpoints athena-add $1 " "$W/writes" | sed "s/^code\/endpoints athena-add $1 //" | python3 -c 'import json,sys;print(json.dumps(json.loads(sys.stdin.read()).get(sys.argv[1],"ABSENT")))' "$2"; }

@test "an Endpoint row per path x method, on the domain that defines the class" {
  run "$SCRIPT" --domains wine-diary --owner silas
  [ "$status" -eq 0 ]
  [ "$(eps | tr '\n' ' ')" = "wine-diary-ep-get-wd-bottles wine-diary-ep-get-wd-bottles-name wine-diary-ep-post-wd-bottles " ]
  [ "$(field wine-diary-ep-post-wd-bottles httpMethod)" = '"POST"' ]
  [ "$(field wine-diary-ep-post-wd-bottles routePath)" = '"/wd/bottles"' ]
  # edges are local names: the door's create refuses a full IRI (#5119)
  [ "$(field wine-diary-ep-post-wd-bottles hasDomain)" = '"wine-diary-a"' ]
  # and the name the mint takes: it adds repository- and code-kind- itself (#5118)
  [ "$(field wine-diary-ep-post-wd-bottles inRepository)" = '"wine-diary"' ]
  [ "$(field wine-diary-ep-post-wd-bottles hasKind)" = '"code"' ]
}

@test "NP: reordering two paths changes no row" {
  run "$SCRIPT" --domains wine-diary --owner silas
  first=$(eps); mv "$W/writes" "$W/writes.1"
  surface Bottle '"/wd/bottles/{name}": {"get": {}}, "/wd/bottles": {"post": {}, "get": {}}'
  run "$SCRIPT" --domains wine-diary --owner silas
  [ "$status" -eq 0 ]
  [ "$(eps)" = "$first" ]
  [ "$(grep -c athena-delete "$W/writes")" = "$(grep -c athena-delete "$W/writes.1")" ]
}

@test "NP: a surface whose class no product domain defines is refused by name, no endpoints written" {
  surface Stray '"/wd/stray": {"get": {}}'
  run "$SCRIPT" --domains wine-diary --owner silas
  [ "$status" -ne 0 ]
  [[ "$output" == *"endpoint rows REFUSED: api/surfaces/Stray.openapi.json: class Stray is in no wine-diary domain"* ]] || return 1
  ! grep -q '^code/endpoints' "$W/writes" 2>/dev/null || return 1
  # and the proof can go red: remove the stray surface and the rest is written
  rm "$W/repos/wine-diary/api/surfaces/Stray.openapi.json"
  run "$SCRIPT" --domains wine-diary --owner silas
  [ "$status" -eq 0 ]
  grep -q '^code/endpoints athena-add' "$W/writes"
}

@test "NP: a removed path's row is deleted; Chorus's endpoints are never touched" {
  run "$SCRIPT" --domains wine-diary --owner silas
  grep -q '^code/endpoints athena-delete wine-diary-ep-get-gone' "$W/writes"
  ! grep -q 'get-1762cdee' "$W/writes" || return 1
}

@test "NP: two paths in one surface that slug alike are refused, naming both" {
  surface Bottle '"/wd/a_b": {"get": {}}, "/wd/a-b": {"get": {}}'
  run "$SCRIPT" --domains wine-diary --owner silas
  [ "$status" -ne 0 ]
  [[ "$output" == *"GET /wd/a_b (api/surfaces/Bottle.openapi.json): its id wine-diary-ep-get-wd-a-b is taken by GET /wd/a-b in api/surfaces/Bottle.openapi.json"* ]] || return 1
  # and the proof can go red: distinct slugs are written
  surface Bottle '"/wd/a_b": {"get": {}}, "/wd/c": {"get": {}}'
  run "$SCRIPT" --domains wine-diary --owner silas
  [ "$status" -eq 0 ]
}

@test "NP: with no riot the endpoint rows are refused by name, never written with an empty class map" {
  CRAWL_PRODUCTS_RIOT=/nonexistent/riot run "$SCRIPT" --domains wine-diary --owner silas
  [ "$status" -ne 0 ]
  [[ "$output" == *"endpoint rows REFUSED: riot not found"* ]] || return 1
  ! grep -q '^code/endpoints athena-add' "$W/writes" 2>/dev/null || return 1
  # and the proof can go red: with riot found, the same run writes the endpoint rows
  run "$SCRIPT" --domains wine-diary --owner silas
  [ "$status" -eq 0 ]
  grep -q '^code/endpoints athena-add' "$W/writes"
}
