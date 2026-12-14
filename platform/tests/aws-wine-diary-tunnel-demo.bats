#!/usr/bin/env bats
# @test-type: e2e
# @domain: tests
# Covers: platform/scripts/aws-wine-diary-walk.sh
# #5115 AC5 "walk" — the on-demand, mostly-off browser walk. The headless check (WD_WALK_CHECK=1 +
# RUN_LIVE_AWS=1) starts the stopped box, reconfigures the issuer to a forwarded local port (CSS
# listens+advertises :3611), forwards the diary + sign-in, and asserts: the diary PAGE is served
# (text/html at /wine-diary/), the issuer answers, the probe signs in (client_credentials against the
# box CSS :3611) and lists the REAL bottles — then the Ctrl-C/cleanup path reverts the box to :3011 and
# STOPS it. Runs the real box ONLY on the card's cicd (werk tree, RUN_LIVE_AWS=1) and SKIPS otherwise,
# so no box spins on the nightly. A skip is not a pass: the pass is "PROVE-WALK OK".
#
# NOT proven here (honest, Wren #5115): the browser login-FORM UX. The real-browser e2e lives in
# personal-site/e2e; Jeff's interactive walk (walk.sh, no WD_WALK_CHECK) exercises it. This proves the
# API substance + the page is served + revert/stop. The pass/fail logic is the PURE `walk.sh verdict`
# function, mutation-tested hermetically below so a change to any assertion turns a test red (#3734).
setup(){
  ROOT="$(cd "$(dirname "$BATS_TEST_FILENAME")/../.." && pwd)"
  WALK="$ROOT/platform/scripts/aws-wine-diary-walk.sh"
  case "$ROOT" in
    */chorus-werk/*) GATE="" ;;
    *) GATE="canonical tree ($ROOT) — the live walk check runs only on the card's cicd, not the nightly" ;;
  esac
}

@test "AC5 live: the on-demand walk serves the diary page, signs in, lists bottles, then reverts + stops" {
  [ -z "${GATE:-}" ] || skip "$GATE"   # werk tree only; canonical/nightly skips so no box spins
  # the bats OPTS INTO live here (like prove-live.bats passes --live) — nothing in the pipeline sets
  # RUN_LIVE_AWS, so AC5 must set it itself to run LIVE in the card's cicd rather than skip. High,
  # reliably-free local ports so a transient occupant of the low defaults (e.g. a lingering forward)
  # can't make the collision guard refuse — the walk is fully parameterized on these.
  run env WD_WALK_CHECK=1 RUN_LIVE_AWS=1 WD_LOCAL_DIARY=53610 WD_LOCAL_ISSUER=53611 WD_LOCAL_CRED=58799 bash "$WALK"
  [ "$status" -eq 0 ] || { echo "$output"; return 1; }
  [[ "$output" == *"200 text/html"* ]] || { echo "$output"; return 1; }   # the diary PAGE, not the API JSON root
  [[ "$output" == *"signin=200"* ]] || { echo "$output"; return 1; }      # probe client_credentials sign-in
  [[ "$output" == *"post-cleanup box state=stop"* ]] || { echo "$output"; return 1; }  # reverted + stopping/stopped
  [[ "$output" == *"PROVE-WALK OK"* ]] || { echo "$output"; return 1; }
}

@test "AC5 NEGATIVE PROOF: walk refuses a taken local port BEFORE any AWS call (collision guard)" {
  # Occupy the default diary local port; walk must refuse at the port check (which runs first, before the
  # RUN_LIVE_AWS gate and any aws call) so Jeff can never be shown the LIVE diary by a failed forward.
  python3 - "$BATS_TEST_TMPDIR/busy.flag" <<'PY' &
import socket, sys, time
s = socket.socket(); s.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1)
s.bind(("127.0.0.1", 3610)); s.listen(1); open(sys.argv[1], "w").write("up"); time.sleep(25)
PY
  pyp=$!
  for _ in $(seq 1 20); do [ -f "$BATS_TEST_TMPDIR/busy.flag" ] && break; sleep 0.2; done
  run env WD_WALK_CHECK=1 bash "$WALK"
  kill "$pyp" 2>/dev/null || true
  [ "$status" -ne 0 ] || { echo "$output"; return 1; }
  [[ "$output" == *"local port 3610 is already in use"* ]] || { echo "$output"; return 1; }
  [[ "$output" != *"starting"* ]] || { echo "LEAK: walk reached box-start despite the taken port"; echo "$output"; return 1; }
}

@test "AC5 NEGATIVE PROOF: no RUN_LIVE_AWS opt-in => SKIP, never a box spin (nightly safety)" {
  # Free ports, WD_WALK_CHECK=1, RUN_LIVE_AWS unset: walk must SKIP before any AWS call. A mutant that
  # drops the opt-in guard would reach box-start ("starting") or an aws error — caught here.
  # high, almost-certainly-free ports so this hermetic test reaches the opt-in SKIP regardless of what is
  # transiently bound on the default ports (the collision guard is proven separately in the test above).
  run env -u RUN_LIVE_AWS WD_WALK_CHECK=1 WD_LOCAL_DIARY=53610 WD_LOCAL_ISSUER=53611 WD_LOCAL_CRED=58799 bash "$WALK"
  [ "$status" -eq 0 ] || { echo "$output"; return 1; }
  [[ "$output" == *"SKIP (RUN_LIVE_AWS unset"* ]] || { echo "$output"; return 1; }
  [[ "$output" != *"starting"* ]] || { echo "LEAK: walk reached box-start with no opt-in"; echo "$output"; return 1; }
}

# --- the pure verdict, mutation-proofed: one good input passes, each single-field violation turns red ---
@test "AC5 verdict: all-good inputs pass (OK)" {
  run bash "$WALK" verdict "200 text/html; charset=utf-8" "200" "signin=200 bottles=9" "stopped"
  [ "$status" -eq 0 ] && [ "$output" = "OK" ] || { echo "$output"; return 1; }
}
@test "AC5 verdict NEGATIVE PROOF: a non-HTML page (API JSON) fails" {
  run bash "$WALK" verdict "200 application/json" "200" "signin=200 bottles=9" "stopped"
  [ "$status" -ne 0 ] && [[ "$output" == *"want 200 text/html"* ]] || { echo "$output"; return 1; }
}
@test "AC5 verdict NEGATIVE PROOF: an issuer that does not answer 200 fails" {
  run bash "$WALK" verdict "200 text/html" "500" "signin=200 bottles=9" "stopped"
  [ "$status" -ne 0 ] && [[ "$output" == *"issuer"* ]] || { echo "$output"; return 1; }
}
@test "AC5 verdict NEGATIVE PROOF: a sign-in that is not 200 fails" {
  run bash "$WALK" verdict "200 text/html" "200" "signin=401 bottles=0" "stopped"
  [ "$status" -ne 0 ] && [[ "$output" == *"sign-in not 200"* ]] || { echo "$output"; return 1; }
}
@test "AC5 verdict NEGATIVE PROOF: a box left running after cleanup fails (the revert/stop NP)" {
  run bash "$WALK" verdict "200 text/html" "200" "signin=200 bottles=9" "running"
  [ "$status" -ne 0 ] && [[ "$output" == *"not stopping/stopped"* ]] || { echo "$output"; return 1; }
}
