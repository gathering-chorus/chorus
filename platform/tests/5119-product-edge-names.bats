#!/usr/bin/env bats
# @test-type: unit — crawl-products writes ADR, Page and Endpoint rows a strict stub door takes, against a fixture repo
# @domain: tests
# @card: #5119
# #5119: after #5117 landed, the first live pass had all 110 ADR, Page and Endpoint rows refused by
# the door (422 "invalid local name 'https://jeffbridwell.com/chorus#wine-diary-…' for edge
# 'hasDomain'"). The planner sent edges as full IRIs; the door's create takes local names only
# (athena-make is_safe_local: [A-Za-z0-9_-], at most 128). The 5117 tests passed because their stub
# door took anything. This stub refuses an edge the way the real door does.
# NEGATIVE PROOF: the planner made to send full IRIs again is refused by this stub, by name.

ROOT="$(cd "$BATS_TEST_DIRNAME/../.." && pwd)"
SCRIPT="$ROOT/platform/scripts/crawl-products"
C="https://jeffbridwell.com/chorus#"

setup() {
  W="$(mktemp -d)"
  R="$W/repos/wine-diary"
  mkdir -p "$W/repos/chorus/platform/scripts/lib" "$R/docs/adr" "$R/web" "$R/api/surfaces" "$R/designing/data"
  git init -q "$W/repos/chorus"; git init -q "$R"
  cp "$ROOT/platform/scripts/lib/product-domain-plan.py" "$W/repos/chorus/platform/scripts/lib/"
  printf '@prefix chorus: <%s> .\n@prefix wd: <https://jeffbridwell.com/wine-diary#> .\nchorus:wine-diary-a a chorus:Domain ; chorus:ownedBy chorus:principal-silas ; chorus:definesVocabulary wd:Bottle .\nchorus:wine-diary-b a chorus:Domain ; chorus:ownedBy chorus:principal-silas .\n' "$C" \
    > "$R/designing/data/domain-instances.ttl"
  printf '# ADR-0001: one diary\n<!--\n# @domain: wine-diary-a wine-diary-b\n-->\n' > "$R/docs/adr/0001-one-diary.md"
  printf '<!doctype html>\n<!-- @domain: wine-diary-a -->\n<title>Wine Diary</title>\n' > "$R/web/index.html"
  printf '{"openapi": "3.1.0", "paths": {"/wd/bottles": {"get": {}}}}\n' > "$R/api/surfaces/Bottle.openapi.json"
  # The door's create: an edge value that is not a local name is refused, 422, as athena-make does.
  cat > "$W/door" <<EOF
#!/usr/bin/env bash
case "\$1" in
  served) echo '["label","name"]' ;;
  list) echo '[]' ;;
  exists) false ;;
  athena-add|athena-set)
    bad=\$(python3 -c '
import json, re, sys
f = json.loads(sys.argv[1])
for k in ("hasDomain", "hasKind", "inRepository"):
    for v in (f.get(k) if isinstance(f.get(k), list) else [f.get(k)]):
        if v is not None and not re.fullmatch(r"[A-Za-z0-9_-]{1,128}", v):
            print("invalid local name %r for edge %r" % (v, k)); sys.exit(0)' "\$3")
    if [ -n "\$bad" ]; then echo "{ \"error\": \"validation\", \"message\": \"\$bad\" }"; exit 1; fi
    echo "\$DOOR_CLASS \$1 \$2 \$3" >> "$W/writes" ;;
  athena-delete) echo "\$DOOR_CLASS \$1 \$2" >> "$W/writes" ;;
esac
EOF
  chmod +x "$W/door"
  python3 -c 'import json;print(json.dumps({"data":[{"name":"wine-diary","ownedBy":"principal-silas","inRepository":"https://jeffbridwell.com/chorus#repository-wine-diary","hasDomain":["wine-diary-a","wine-diary-b"]}]}))' > "$W/products.json"
  export CHORUS_HOME="$W/repos/chorus" PRODUCT_REPOS_DIR="$W/repos" CRAWL_PRODUCTS_DOOR="$W/door" CRAWL_PRODUCTS_JSON="$W/products.json"
}
teardown() { rm -rf "$W"; }

added() { [ -f "$W/writes" ] || { echo 0; return; }; grep -c "^$1 athena-add " "$W/writes" || true; }

@test "ADR, Page and Endpoint rows are taken by a door that refuses full IRIs on edges" {
  run "$SCRIPT" --domains wine-diary --owner silas
  [ "$status" -eq 0 ]
  [[ "$output" != *"REFUSED"* ]] || return 1
  [ "$(added decisions/adrs)" -eq 1 ]
  [ "$(added code/pages)" -eq 1 ]
  [ "$(added code/endpoints)" -eq 1 ]
  grep -q '^decisions/adrs athena-add wine-diary-0001-one-diary .*"hasDomain": \["wine-diary-a", "wine-diary-b"\]' "$W/writes"
  grep -q '^code/endpoints athena-add wine-diary-ep-get-wd-bottles .*"hasDomain": "wine-diary-a"' "$W/writes"
}

@test "NP: the stub door itself refuses a full IRI on an edge, and takes a local name" {
  run "$W/door" athena-add x "{\"hasDomain\": \"${C}wine-diary-a\"}"
  [ "$status" -eq 1 ]
  [[ "$output" == *"invalid local name '${C}wine-diary-a' for edge 'hasDomain'"* ]] || return 1
  run "$W/door" athena-add x '{"hasDomain": "wine-diary-a"}'
  [ "$status" -eq 0 ]
}

@test "NP: a planner that sends full IRIs again is refused by name, and nothing is added" {
  P="$W/repos/chorus/platform/scripts/lib/product-domain-plan.py"
  # put back the old shape: inRepository as NS + repo, on all three kinds of row
  [ "$(grep -c '"inRepository": repo_edge(repo)' "$P")" -eq 3 ] || { echo "the inRepository lines moved: this proof proves nothing"; return 1; }
  sed -i '' 's|"inRepository": repo_edge(repo)|"inRepository": NS + repo|' "$P"
  [ "$(grep -c '"inRepository": NS + repo' "$P")" -eq 3 ] || return 1
  run "$SCRIPT" --domains wine-diary --owner silas
  [ "$status" -ne 0 ]
  [[ "$output" == *"wine-diary-0001-one-diary: athena-add REFUSED"* ]] || return 1
  [[ "$output" == *"wine-diary-page-index: athena-add REFUSED"* ]] || return 1
  [[ "$output" == *"wine-diary-ep-get-wd-bottles: athena-add REFUSED"* ]] || return 1
  [ "$(added decisions/adrs)" -eq 0 ]
  [ "$(added code/pages)" -eq 0 ]
  [ "$(added code/endpoints)" -eq 0 ]
}
