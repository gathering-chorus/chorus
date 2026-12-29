#!/usr/bin/env bats
# @test-type: unit — a stub door and a stub nudge stand in for the store and the delivery; no live service
# @domain: pipelines
# Covers: platform/scripts/product-nightly-finished
# #5189 (code review C1): a product's own nightly has no card, so its finish wake goes to the
# product's owner. NEGATIVE PROOFS: a failure always wakes with the run's words; a pass goes out
# quietly (the run-finished-pass row); an owner the door cannot read fails loud, never a silent finish;
# a call that is not dagu's exit handler sends nothing.
setup() {
  ROOT="$(cd "$(dirname "$BATS_TEST_FILENAME")/../.." && pwd)"
  SCRIPT="$ROOT/platform/scripts/product-nightly-finished"
  D="$BATS_TEST_TMPDIR/door"; mkdir -p "$D/products/products"
  printf '{"data": {}, "links": {"ownedBy": "chorus:principal-silas"}}' > "$D/products/products/wine-diary"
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
  SERVER_PID=$!
  for _ in $(seq 1 50); do [ -s "$PORT_FILE" ] && break; perl -e 'select(undef,undef,undef,0.1)'; done
  printf '#!/usr/bin/env bash\necho "to=$1 alert=${OPS_ALERT:-} msg=$2" >> %s/sent\n' "$BATS_TEST_TMPDIR" > "$BATS_TEST_TMPDIR/nudge"
  printf '#!/usr/bin/env bash\necho "failed at skill-werk-test-run: 2 suites red"\n' > "$BATS_TEST_TMPDIR/why"
  printf '#!/usr/bin/env bash\necho "$*" >> %s/spine\n' "$BATS_TEST_TMPDIR" > "$BATS_TEST_TMPDIR/log"
  chmod +x "$BATS_TEST_TMPDIR/nudge" "$BATS_TEST_TMPDIR/why" "$BATS_TEST_TMPDIR/log"
  export OWL_URL="http://127.0.0.1:$(cat "$PORT_FILE")" PRODUCT_NIGHTLY_NUDGE="$BATS_TEST_TMPDIR/nudge" \
    PRODUCT_NIGHTLY_WHY="$BATS_TEST_TMPDIR/why" PRODUCT_NIGHTLY_LOG="$BATS_TEST_TMPDIR/log" DAG_RUN_STEP_NAME=onExit
}

teardown() {
  kill "$SERVER_PID" 2>/dev/null || true
}

@test "a failed product nightly wakes the product's owner with the run's own words" {
  DAG_RUN_STATUS=failed run "$SCRIPT" wine-diary wine-diary-nightly r1
  [ "$status" -eq 0 ]
  grep -q '^to=silas alert= msg=wine-diary nightly failed' "$BATS_TEST_TMPDIR/sent"
  grep -q '2 suites red · dagu r1' "$BATS_TEST_TMPDIR/sent"
}

@test "a pass is recorded quietly under the run-finished-pass row" {
  DAG_RUN_STATUS=succeeded run "$SCRIPT" wine-diary wine-diary-nightly r2
  [ "$status" -eq 0 ]
  grep -q '^to=silas alert=run-finished-pass msg=wine-diary nightly passed · dagu r2$' "$BATS_TEST_TMPDIR/sent"
}

@test "an owner the door cannot read is loud and on the spine, and never turns the run's result" {
  DAG_RUN_STATUS=succeeded run "$SCRIPT" atlas atlas-nightly r3
  [ "$status" -eq 0 ]
  [[ "$output" == *"names no owner the door can read, so nobody was told"* ]] || return 1
  grep -q '^run.wake.failed system product=atlas dag=atlas-nightly to=none status=succeeded run=r3 ' "$BATS_TEST_TMPDIR/spine"
  [ ! -f "$BATS_TEST_TMPDIR/sent" ]
}

@test "a wake the nudge refuses is loud and on the spine, and never turns the run's result" {
  printf '#!/usr/bin/env bash\necho "refused: word cap" >&2; exit 1\n' > "$BATS_TEST_TMPDIR/nudge"
  DAG_RUN_STATUS=succeeded run "$SCRIPT" wine-diary wine-diary-nightly r5
  [ "$status" -eq 0 ]
  [[ "$output" == *"the wake to silas did not go out: refused: word cap"* ]] || return 1
  grep -q 'to=silas status=succeeded run=r5 reason=refused: word cap' "$BATS_TEST_TMPDIR/spine"
}

@test "a status other than passed or failed is said as it is" {
  DAG_RUN_STATUS=cancelled run "$SCRIPT" wine-diary wine-diary-nightly r6
  [ "$status" -eq 0 ]
  grep -q '^to=silas alert= msg=wine-diary nightly cancelled · dagu r6$' "$BATS_TEST_TMPDIR/sent"
}

@test "a call that is not dagu's exit handler sends nothing" {
  DAG_RUN_STEP_NAME=skill-x DAG_RUN_STATUS=failed run "$SCRIPT" wine-diary wine-diary-nightly r4
  [ "$status" -eq 2 ]
  [ ! -f "$BATS_TEST_TMPDIR/sent" ]
}
