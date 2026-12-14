#!/usr/bin/env bats
# @test-type: e2e
# @domain: tests
# Covers: platform/scripts/aws-wine-diary-walk.sh
# #5115 AC5 "walk" — the on-demand, mostly-off browser walk. The headless check (WD_WALK_CHECK=1) starts
# the stopped box, reconfigures the issuer to a forwarded local port (CSS listens+advertises :3611),
# forwards the diary + sign-in, and asserts: the diary PAGE is served (text/html at /wine-diary/), the
# issuer answers, and the probe signs in (client_credentials against the box CSS :3611) and lists the
# REAL bottles — then the Ctrl-C/cleanup path reverts the box to :3011 and STOPS it (the negative proof).
# Runs the real box ONLY on the card's cicd (werk tree, as jeffbridwell, RUN_LIVE_AWS=1) and SKIPS on the
# nightly/canonical tree so no box spins. A skip is not a pass: the pass is "PROVE-WALK OK".
#
# NOT proven here (honest, Wren #5115): the browser login-FORM UX — page -> :3611 login form -> code ->
# :3610 -> bottles. The real-browser e2e lives in personal-site/e2e; Jeff's interactive walk (walk.sh with
# no WD_WALK_CHECK) exercises it. This check proves the API substance + the page is served + revert/stop,
# not the form. The interactive walk command Jeff runs is in the AC5 card text.
setup(){
  ROOT="$(cd "$(dirname "$BATS_TEST_FILENAME")/../.." && pwd)"
  WALK="$ROOT/platform/scripts/aws-wine-diary-walk.sh"
  case "$ROOT" in
    */chorus-werk/*) GATE="" ;;
    *) GATE="canonical tree ($ROOT) — the live walk check runs only on the card's cicd, not the nightly" ;;
  esac
}

@test "AC5 live: the on-demand walk serves the diary page, signs in, lists bottles, then reverts + stops" {
  [ -z "${GATE:-}" ] || skip "$GATE"
  [ "${RUN_LIVE_AWS:-}" = "1" ] || skip "RUN_LIVE_AWS unset — the live walk check runs only in the card's cicd"
  run env WD_WALK_CHECK=1 bash "$WALK"
  [ "$status" -eq 0 ] || { echo "$output"; return 1; }
  [[ "$output" == *"200 text/html"* ]] || { echo "$output"; return 1; }   # the diary PAGE, not the API JSON root
  [[ "$output" == *"signin=200"* ]] || { echo "$output"; return 1; }      # probe client_credentials sign-in
  [[ "$output" == *"post-cleanup box state=stop"* ]] || { echo "$output"; return 1; }  # reverted + stopping/stopped
  [[ "$output" == *"PROVE-WALK OK"* ]] || { echo "$output"; return 1; }
}

@test "AC5 NEGATIVE PROOF: walk refuses a taken local port BEFORE any AWS call (collision guard)" {
  # Occupy the default diary local port; walk must refuse at the port check (which runs first, before the
  # plugin check and before any aws call) so Jeff can never be shown the LIVE diary by a failed forward.
  python3 - "$BATS_TEST_TMPDIR/busy.flag" <<'PY' &
import socket, sys, time
s = socket.socket(); s.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1)
s.bind(("127.0.0.1", 3610)); s.listen(1)
open(sys.argv[1], "w").write("up"); time.sleep(25)
PY
  pyp=$!
  for _ in $(seq 1 20); do [ -f "$BATS_TEST_TMPDIR/busy.flag" ] && break; sleep 0.2; done
  run env WD_WALK_CHECK=1 bash "$WALK"
  kill "$pyp" 2>/dev/null || true
  [ "$status" -ne 0 ] || { echo "$output"; return 1; }
  [[ "$output" == *"local port 3610 is already in use"* ]] || { echo "$output"; return 1; }
  [[ "$output" != *"starting"* ]] || { echo "LEAK: walk reached box-start despite the taken port"; echo "$output"; return 1; }
}

@test "AC5 NEGATIVE PROOF: the live walk check SKIPs on the canonical tree (no box spins on the nightly)" {
  # On canonical (not a chorus-werk/ tree) the GATE is set, so the live test above skips — proven here by
  # asserting the same distinguisher the setup uses. A box must never spin on the nightly.
  case "$ROOT" in
    */chorus-werk/*) skip "this werk IS a card tree; the no-nightly-spin guard is asserted from canonical" ;;
    *) [ -n "$GATE" ] || return 1 ;;
  esac
}
