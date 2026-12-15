# @domain: tests
# #5126 (reopen of #4536) — the shared fixture the card's three AC checks use.
# A loopback tests-registry stub holding ONE registered test, a git werk with a
# base commit, and one full card run (scope..verdict) against the stub. The three
# .bats files that load this each prove one AC against it, so each AC has its own
# distinct check (werk-demo ac_check_problems). Same shared-reader-across-AC-checks
# pattern as lib/card-run-4965.bash.

# Resolve the built binary or skip (a werk with no build cannot drive it).
cov5126_need_bin() {
  COV_ROOT="$(cd "$(dirname "$BATS_TEST_FILENAME")/../.." && pwd)"
  COV_BIN="${WERK_TEST_BIN:-$COV_ROOT/target/$(id -un)/release/werk-test}"
  [ -x "$COV_BIN" ] || skip "werk-test not built at $COV_BIN"
}

# A loopback tests-registry: ONE registered test (registered.bats::r1, covers
# tests), the domain "tests" listed, and no foreign repositories (so every
# registry row is Chorus's). Card-added bats are deliberately NOT here.
cov5126_start_stub() {
  T="$BATS_TEST_TMPDIR"
  printf '#!/bin/bash\necho "  PID  PPID ELAPSED COMMAND"\n' > "$T/ps-none"; chmod +x "$T/ps-none"
  export WERK_TEST_PS="$T/ps-none"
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
  COV_STUB_PID=$!
  for _ in $(seq 1 50); do [ -s "$T/port" ] && break; sleep 0.1; done
  COV_PORT=$(cat "$T/port")
  [ -n "$COV_PORT" ] || skip "stub registry did not come up"
}

cov5126_stop() { [ -n "${COV_STUB_PID:-}" ] && kill "$COV_STUB_PID" 2>/dev/null || true; }

# A git werk with a base commit: a registered test (registered.bats, covers
# tests, naming other.sh) and the two scripts. The caller mutates for the card diff.
cov5126_base_werk() {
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

# One full card run (scope..verdict in one process) against the stub. CHORUS_HOME
# is unset and WERK_TEST_KIND=chorus declares the werk Chorus (the fixture seam the
# runner documents); the registry read still answers, so plan_source is "model".
# Call it as `run cov5126_run_card "$W"` so $output/$status are set.
cov5126_run_card() {
  local w="$1"
  # stub werk-demo on PATH so the nested run's record_demo_verdict writes no demo
  # badge against the real card 5126 — a test fixture must not mutate real card state.
  mkdir -p "$T/bin"; printf '#!/bin/bash\nexit 0\n' > "$T/bin/werk-demo"; chmod +x "$T/bin/werk-demo"
  env -u CHORUS_HOME PATH="$T/bin:$PATH" \
    WERK_TEST_TREE="$w" CHORUS_ROOT="$w" WERK_TEST_KIND=chorus \
    CHORUS_TRACE_ID=034CardOwnCov5126pf WERK_TEST_RUNS="$T/runs" \
    OWL_API_TESTS="http://127.0.0.1:$COV_PORT/tests?limit=10000" \
    ATHENA_MAKE_URL="http://127.0.0.1:$COV_PORT" \
    WERK_TEST_API="http://127.0.0.1:$COV_PORT" OWLAPI="http://127.0.0.1:$COV_PORT" \
    WERK_TEST_LEGS_NOOP=1 WERK_TEST_LOAD_MAX_PER_CORE=99 \
    CHORUS_LOG_BIN=/nonexistent FUSEKI_QUERY=http://127.0.0.1:9/query OPS_NUDGE=/bin/true \
    "$COV_BIN" 5126 kade
}
