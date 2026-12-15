#!/usr/bin/env bats
# @test-type: integration — drives the built werk-test binary against a stub tests
#   registry on loopback; no live service, no live log. (#5126, reopen of #4536)
# @domain: tests — the product domain this suite guards (#4334)
#
# #5126 — a card's own new test counts toward its run's coverage when it RAN and
# exercised a changed unit. Before this, step_report's join_cases joined executed
# cases only against the CANONICAL registry, so a card that added the only test of
# its diff scored `zero-coverage` and could never self-prove (#5125 run 5: 0 of 4).
# These proofs drive a real card run (scope=diff) end to end: the registry is a
# loopback stub holding ONE registered test; the card-added bats are not in it.

setup() {
  ROOT="$(cd "$(dirname "$BATS_TEST_FILENAME")/../.." && pwd)"
  BIN="${WERK_TEST_BIN:-$ROOT/target/$(id -un)/release/werk-test}"
  [ -x "$BIN" ] || skip "werk-test not built at $BIN"
  T="$BATS_TEST_TMPDIR"
  # #3528 — bring your own (empty) process table so a real nightly box does not refuse these runs
  printf '#!/bin/bash\necho "  PID  PPID ELAPSED COMMAND"\n' > "$T/ps-none"; chmod +x "$T/ps-none"
  export WERK_TEST_PS="$T/ps-none"
  # The stub registry: ONE registered test (registered.bats::r1, covers tests),
  # the domain "tests" listed, and no foreign repositories (so every registry row
  # is Chorus's). A card-added bats is deliberately NOT here — that is the point.
  python3 - "$T" <<'EOS' &
import sys, json, http.server, socketserver
T = sys.argv[1]
TESTS = {"data": [{"filePath": "platform/tests/registered.bats", "testName": "r1",
                   "covers": "tests", "name": "test-registered-r1"}], "links": {}}
class H(http.server.BaseHTTPRequestHandler):
    def do_GET(s):
        p = s.path
        if p.startswith("/tests"):
            body = TESTS
        elif p.startswith("/v1/domains/domains") or p.startswith("/domains"):
            body = {"data": [{"name": "tests", "ownedBy": "role-kade"}], "links": {}}
        else:  # /code/repositories, /code/files, anything else: empty
            body = {"data": [], "links": {}}
        b = json.dumps(body).encode()
        s.send_response(200); s.send_header("Content-Length", str(len(b))); s.end_headers(); s.wfile.write(b)
    def log_message(s, *a): pass
srv = socketserver.TCPServer(("127.0.0.1", 0), H)
open(T + "/port", "w").write(str(srv.server_address[1]))
srv.serve_forever()
EOS
  STUB_PID=$!
  for _ in $(seq 1 50); do [ -s "$T/port" ] && break; sleep 0.1; done
  PORT=$(cat "$T/port")
  [ -n "$PORT" ] || skip "stub registry did not come up"
}

teardown() { [ -n "${STUB_PID:-}" ] && kill "$STUB_PID" 2>/dev/null || true; }

# A git werk with a base commit: a registered test (registered.bats, covers tests,
# naming other.sh) and the two scripts. The caller's mutator makes the card's diff.
base_werk() {
  local w="$1"
  mkdir -p "$w/platform/tests" "$w/platform/scripts"
  git -C "$w" init -q
  git -C "$w" config user.email t@t
  git -C "$w" config user.name t
  cat > "$w/platform/tests/registered.bats" <<'B'
#!/usr/bin/env bats
# @domain: tests
# exercises platform/scripts/other.sh
@test "r1" { run true; [ "$status" -eq 0 ]; }
B
  printf '#!/bin/bash\necho other v1\n' > "$w/platform/scripts/other.sh"
  printf '#!/bin/bash\necho foo v1\n' > "$w/platform/scripts/foo.sh"
  git -C "$w" add -A
  git -C "$w" commit -qm base
}

# Run one full card run (scope..verdict in one process) against the stub. CHORUS_HOME
# is unset and WERK_TEST_KIND=chorus declares the werk Chorus (the fixture seam the
# runner documents); the registry read still answers, so plan_source is "model".
run_card() {
  local w="$1"
  run env -u CHORUS_HOME \
    WERK_TEST_TREE="$w" CHORUS_ROOT="$w" WERK_TEST_KIND=chorus \
    CHORUS_TRACE_ID=034CardOwnCov5126pf WERK_TEST_RUNS="$T/runs" \
    OWL_API_TESTS="http://127.0.0.1:$PORT/tests?limit=10000" \
    ATHENA_MAKE_URL="http://127.0.0.1:$PORT" \
    WERK_TEST_API="http://127.0.0.1:$PORT" OWLAPI="http://127.0.0.1:$PORT" \
    WERK_TEST_LEGS_NOOP=1 WERK_TEST_LOAD_MAX_PER_CORE=99 \
    CHORUS_LOG_BIN=/nonexistent FUSEKI_QUERY=http://127.0.0.1:9/query OPS_NUDGE=/bin/true \
    "$BIN" 5126 kade
}

@test "AC1: a card-added .bats that ran and exercised the card's diff counts as coverage" {
  W="$T/ac1"
  base_werk "$W"
  printf '#!/bin/bash\necho foo v2 CHANGED\n' > "$W/platform/scripts/foo.sh"
  cat > "$W/platform/tests/5126-x.bats" <<'B'
#!/usr/bin/env bats
# @domain: tests
# exercises platform/scripts/foo.sh
@test "x5126" { run true; [ "$status" -eq 0 ]; }
B
  git -C "$W" add -A && git -C "$W" commit -qm card
  run_card "$W"
  echo "$output"
  # the card changed foo.sh; only the card-added 5126-x.bats exercises it, so with
  # the old rule (registry-only join) this scored zero-coverage. Now: covered.
  [[ "$output" == *"card-coverage: covered"* ]] || return 1
  [[ "$output" == *"+1 card-added case(s) counted toward coverage"* ]] || return 1
}

@test "AC2 (negative proof): a card-added test that exercised no changed unit still scores zero-coverage" {
  W="$T/ac2"
  base_werk "$W"
  # the card adds ONLY a test, and it names nothing else in the diff: it runs, but
  # exercises no changed unit, so it must NOT count — the gate still goes zero.
  cat > "$W/platform/tests/5126-none.bats" <<'B'
#!/usr/bin/env bats
# @domain: tests
@test "n5126" { run true; [ "$status" -eq 0 ]; }
B
  git -C "$W" add -A && git -C "$W" commit -qm card
  run_card "$W"
  echo "$output"
  [[ "$output" == *"card-coverage: zero-coverage"* ]] || return 1
  # the card-added line is printed only when a card test counted; here none did
  [[ "$output" != *"card-added case(s) counted"* ]] || return 1
}

@test "AC3: a test already in the registry scores exactly as before (card-added adds nothing)" {
  W="$T/ac3"
  base_werk "$W"
  # the card changes the file the REGISTERED test exercises; that test runs and is
  # counted by join_cases as it always was, and the new path adds no card-added case.
  printf '#!/bin/bash\necho other v2 CHANGED\n' > "$W/platform/scripts/other.sh"
  git -C "$W" add -A && git -C "$W" commit -qm card
  run_card "$W"
  echo "$output"
  [[ "$output" == *"card-coverage: covered (1 registered case(s) covering this diff ran)"* ]] || return 1
  # the registered test is counted as always; the card adds no card-added line
  [[ "$output" != *"card-added case(s) counted"* ]] || return 1
}
