#!/usr/bin/env bats
# @test-type: unit — promtail coverage per product (fixture products) + werk-deploy open_logs tests
# @domain: logs
# @card: #5090
# #5090 AC3: every product's API log ships to Loki under a job named <product>-api, and the
# product-installer opens the account's logs so promtail can read them.
# NEGATIVE PROOF: a product with no job in the shipper config is reported by name; a closed
# log folder is caught (in product_logs_5090.rs).

ROOT="$(cd "$BATS_TEST_DIRNAME/../.." && pwd)"
CONFIG="$ROOT/platform/config/promtail/promtail-native.yaml"
LISTER="$ROOT/platform/scripts/crawl-products"

# the products (from their rows) with no `job: <product>-api` in a promtail config
missing_jobs() { # <config>
  local out name root missing=""
  out=$("$LISTER" --list) || { echo "product list unreadable"; return 2; }
  while IFS=$'\t' read -r name root; do
    [ -n "$name" ] || continue
    grep -qE "^[[:space:]]+job: ${name}-api[[:space:]]*$" "$1" || missing="$missing $name"
  done <<<"$out"
  [ -z "$missing" ] || { echo "no log job for:$missing"; return 1; }
}

fixture() {
  W="$(mktemp -d)"
  mkdir -p "$W/repos"
  for r in chorus cellar wine-diary; do git init -q "$W/repos/$r"; done
  export CHORUS_HOME="$W/repos/chorus" PRODUCT_REPOS_DIR="$W/repos"
}

@test "every product with a repo has a <product>-api log job (live Product rows)" {
  run missing_jobs "$CONFIG"
  echo "$output"
  [ "$status" -eq 0 ]
}

@test "the wine-diary job reads the account's API log as JSON" {
  grep -A12 'job_name: wine-diary-api' "$CONFIG" | grep -qE '__path__: .*/wine-diary/logs/api\.log$'
  grep -A16 'job_name: wine-diary-api' "$CONFIG" | grep -q -- '- json:'
}

@test "NEGATIVE PROOF: a product with no log job is reported by name" {
  fixture
  printf '{"data":[{"name":"wine-diary","inRepository":"repository-wine-diary"},{"name":"cellar","inRepository":"repository-cellar"}]}' > "$W/p.json"
  export CRAWL_PRODUCTS_JSON="$W/p.json"
  run missing_jobs "$CONFIG"
  [ "$status" -eq 1 ]
  [[ "$output" == "no log job for: cellar" ]] || return 1
  # and it goes green once cellar has one
  { cat "$CONFIG"; printf '  - job_name: cellar-api\n    static_configs:\n      - labels:\n          job: cellar-api\n'; } > "$W/c.yaml"
  run missing_jobs "$W/c.yaml"
  [ "$status" -eq 0 ]
  rm -rf "$W"
}

@test "NEGATIVE PROOF: an unreadable product list is not a pass" {
  fixture
  echo 'nope' > "$W/p.json"
  export CRAWL_PRODUCTS_JSON="$W/p.json"
  run missing_jobs "$CONFIG"
  [ "$status" -eq 2 ]
  rm -rf "$W"
}

@test "the installer opens the account's logs to the shipper, with its negative proofs" {
  cd "$ROOT"
  run env CARGO_BUILD_JOBS=2 nice -n 15 cargo test --offline -p werk-deploy --test product_logs_5090
  echo "$output"
  [ "$status" -eq 0 ]
  echo "$output" | grep -q "test result: ok. 3 passed"
}
