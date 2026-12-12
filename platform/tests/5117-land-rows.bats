#!/usr/bin/env bats
# @test-type: unit — the chorus-crawl-product-domains-silas row's store-write plan against a stub door and runner; no live service
# @domain: pipelines
# @card: #5117
# #5117 AC1: land-5117-rows (applied on Jeff's go) writes the runner task that writes silas's
# Domain rows as silas. Its input is a product NAME, never a path (NP4): the shape refuses
# anything but a name, and the row's arguments hold no other input.

setup() {
  ROOT="$(cd "$(dirname "$BATS_TEST_FILENAME")/../.." && pwd)"
  PLAN="$ROOT/platform/scripts/land-5117-rows"
  D="$BATS_TEST_TMPDIR/door"; mkdir -p "$D/skills/skills"
  PORT_FILE="$BATS_TEST_TMPDIR/port"
  python3 -c '
import http.server, functools, sys, time
h = functools.partial(http.server.SimpleHTTPRequestHandler, directory=sys.argv[1])
h.log_message = lambda *a: None
s = http.server.HTTPServer(("127.0.0.1", 0), h)
open(sys.argv[2], "w").write(str(s.server_address[1]))
s.timeout, end = 1, time.time() + 20
while time.time() < end: s.handle_request()
' "$D" "$PORT_FILE" >/dev/null 2>&1 3>&- &
  for _ in $(seq 1 50); do [ -s "$PORT_FILE" ] && break; perl -e 'select(undef,undef,undef,0.1)'; done
  printf '#!/usr/bin/env bash\necho "$*" >> %s/calls\necho "runner athena-add → 201"\n' "$BATS_TEST_TMPDIR" > "$BATS_TEST_TMPDIR/runner"
  chmod +x "$BATS_TEST_TMPDIR/runner"
  export OWL_URL="http://127.0.0.1:$(cat "$PORT_FILE")" CHORUS_RUNNER="$BATS_TEST_TMPDIR/runner"
}

@test "a dry run lists the row to add and writes nothing" {
  run "$PLAN"
  [ "$status" -eq 0 ]
  [[ "$output" == *"ADD    skills/skills/chorus-crawl-product-domains-silas"* ]] || return 1
  [[ "$output" == *"nothing written (dry run)"* ]] || return 1
  [ ! -f "$BATS_TEST_TMPDIR/calls" ]
}

@test "--apply adds it through the runner, owned by silas, run as its owner" {
  run "$PLAN" --apply
  [ "$status" -eq 0 ]
  grep -q '^call athena-add domain=skills class=skills ' "$BATS_TEST_TMPDIR/calls"
  grep -q '"runsAs": "owner-any-caller"' "$BATS_TEST_TMPDIR/calls"
  grep -q '"ownedBy": "principal-silas"' "$BATS_TEST_TMPDIR/calls"
  grep -q '"arguments": "--domains {product} --owner silas"' "$BATS_TEST_TMPDIR/calls"
}

@test "a row already right is SAME, and nothing is written" {
  python3 - "$PLAN" "$D/skills/skills/chorus-crawl-product-domains-silas" <<'PY'
import importlib.machinery, json, sys
m = importlib.machinery.SourceFileLoader("plan", sys.argv[1]).load_module()
json.dump({"data": m.SKILLS[0], "links": {}}, open(sys.argv[2], "w"))
PY
  run "$PLAN" --apply
  [ "$status" -eq 0 ]
  [[ "$output" == *"SAME   skills/skills/chorus-crawl-product-domains-silas"* ]] || return 1
  [ ! -f "$BATS_TEST_TMPDIR/calls" ]
}

@test "NEGATIVE PROOF: an unreadable door gives no plan and writes nothing" {
  OWL_URL="http://127.0.0.1:9" run "$PLAN" --apply
  [ "$status" -eq 2 ]
  [[ "$output" == *"door unreadable"* ]] || return 1
  [ ! -f "$BATS_TEST_TMPDIR/calls" ]
}

@test "NP4: the task's input is a product name only — the row takes one input and the shape pins it to a name" {
  python3 - "$PLAN" <<'PY'
import importlib.machinery, re, sys
m = importlib.machinery.SourceFileLoader("plan", sys.argv[1]).load_module()
args = m.SKILLS[0]["arguments"]
assert re.findall(r"\{(\w+)\}", args) == ["product"], args
assert m.SKILLS[0]["inputShape"] == "CrawlProductDomainsInput"
PY
  shape="$(riot --output=ntriples "$ROOT/roles/wren/ontology/tool-inputs-4515.ttl")"
  echo "$shape" | grep -q 'CrawlProductDomainsInput> <http://www.w3.org/ns/shacl#property>'
  echo "$shape" | grep -q '"\^\[a-z0-9\]\[a-z0-9-\]\*\$"'
  # and the proof can go red: a path is not a name the pattern takes
  python3 -c 'import re,sys; sys.exit(0 if not re.fullmatch(r"^[a-z0-9][a-z0-9-]*$", "/tmp/evil.ttl") else 1)'
}
