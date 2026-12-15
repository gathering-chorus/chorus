#!/usr/bin/env bats
# @test-type: e2e
# @domain: tests
# Covers: platform/scripts/aws-wine-diary-walk.sh
# #5115 AC5 "walk" — the on-demand, mostly-off browser walk. The box is deployed at a FIXED non-colliding
# base (CSS/issuer :13611, diary :3510) by box-deploy, so walk never reconfigures. The headless check
# (WD_WALK_CHECK=1 + RUN_LIVE_AWS=1) starts the stopped box and verifies ON THE BOX (via SSM, like AC2
# prove-live — no port-forward, no plugin): the diary PAGE is served (text/html at /wine-diary/), the
# issuer answers, and the probe signs in (client_credentials against the box CSS :13611) and lists the
# REAL bottles; then it stops the box and proves it stopped. Live ONLY on the card's cicd (RUN_LIVE_AWS=1),
# SKIPs otherwise so no box spins on the nightly. A skip is not a pass: the pass is "PROVE-WALK OK".
#
# NOT proven here (honest, Wren #5115): the browser login-FORM UX (page -> :13611 form -> code -> diary).
# The real-browser e2e lives in personal-site/e2e; Jeff's interactive walk (walk.sh, no WD_WALK_CHECK)
# exercises it. The pass/fail is the PURE `walk.sh verdict` function, mutation-tested below; the leak fix
# (`walk.sh __teardown`) and the port guard each get a real negative proof.
setup(){
  ROOT="$(cd "$(dirname "$BATS_TEST_FILENAME")/../.." && pwd)"
  WALK="$ROOT/platform/scripts/aws-wine-diary-walk.sh"
  case "$ROOT" in
    */chorus-werk/*) GATE="" ;;
    *) GATE="canonical tree ($ROOT) — the live walk check runs only on the card's cicd, not the nightly" ;;
  esac
}
free_port(){ (exec 9<>"/dev/tcp/127.0.0.1/$1") 2>/dev/null && { exec 9>&-; return 1; }; return 0; }  # fd 9: bats reserves fd 3

@test "AC5 live: the on-demand walk serves the diary page, signs in, lists the bottles, then stops" {
  [ -z "${GATE:-}" ] || skip "$GATE"                 # werk tree only; canonical/nightly skips (no box spins)
  run env WD_WALK_CHECK=1 RUN_LIVE_AWS=1 bash "$WALK" # bats opts into live, like prove-live passes --live
  [ "$status" -eq 0 ] || { echo "$output"; return 1; }
  [[ "$output" == *"200 text/html"* ]] || { echo "$output"; return 1; }   # the diary PAGE, not the API JSON root
  [[ "$output" == *"mainjs=200"* ]] || { echo "$output"; return 1; }      # the SPA bundle serves (404 => title-only)
  [[ "$output" == *"csp=OK"* ]] || { echo "$output"; return 1; }          # served CSP keeps 'sha256- + connect-src issuer
  [[ "$output" == *"signin=200"* ]] || { echo "$output"; return 1; }      # probe client_credentials sign-in
  [[ "$output" == *"post-stop box state=stop"* ]] || { echo "$output"; return 1; }
  [[ "$output" == *"PROVE-WALK OK"* ]] || { echo "$output"; return 1; }
}

@test "AC5 NEGATIVE PROOF: no RUN_LIVE_AWS opt-in => SKIP, never a box spin (nightly safety)" {
  run env -u RUN_LIVE_AWS WD_WALK_CHECK=1 bash "$WALK"
  [ "$status" -eq 0 ] || { echo "$output"; return 1; }
  [[ "$output" == *"SKIP (RUN_LIVE_AWS unset"* ]] || { echo "$output"; return 1; }
  [[ "$output" != *"SSM online"* ]] || { echo "LEAK: reached AWS with no opt-in"; echo "$output"; return 1; }
}

@test "AC5 NEGATIVE PROOF: interactive walk refuses a taken local port BEFORE any AWS call" {
  port=13610   # the default diary local port the interactive walk forwards to
  python3 - "$BATS_TEST_TMPDIR/busy.flag" <<PY &
import socket, sys, time
s = socket.socket(); s.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1)
s.bind(("127.0.0.1", $port)); s.listen(1); open(sys.argv[1], "w").write("up"); time.sleep(25)
PY
  pyp=$!
  for _ in $(seq 1 25); do [ -f "$BATS_TEST_TMPDIR/busy.flag" ] && break; sleep 0.2; done
  run bash "$WALK"          # interactive mode; port guard runs first, before plugin/AWS
  kill "$pyp" 2>/dev/null || true
  [ "$status" -ne 0 ] || { echo "$output"; return 1; }
  [[ "$output" == *"local port 13610 is already in use"* ]] || { echo "$output"; return 1; }
  [[ "$output" != *"SSM online"* ]] || { echo "LEAK: reached AWS despite the taken port"; echo "$output"; return 1; }
}

@test "AC5 NEGATIVE PROOF: teardown_forward frees the port by reaping the child (the leak fix)" {
  port=14655
  free_port "$port" || skip "test port $port busy"
  # a parent (like the aws CLI) whose CHILD (like the session-manager plugin) holds the port
  bash -c "python3 -m http.server $port --bind 127.0.0.1 >/dev/null 2>&1 & wait" & parent=$!
  held=""; for _ in $(seq 1 25); do free_port "$port" || { held=1; break; }; sleep 0.2; done
  [ -n "$held" ] || { kill "$parent" 2>/dev/null; echo "setup: port never held"; return 1; }
  bash "$WALK" __teardown "$parent"       # kill a bare pid leaks the child; teardown reaps the group
  sleep 1
  if free_port "$port"; then echo "freed"; else kill "$parent" 2>/dev/null; pkill -P "$parent" 2>/dev/null; echo "LEAK: port still held after teardown"; return 1; fi
}

# --- the pure verdict, mutation-proofed: one good input passes, each single-field violation turns red ---
@test "AC5 verdict: all-good inputs pass (OK)" {
  run bash "$WALK" verdict "200 text/html; charset=utf-8" "200" "signin=200 bottles=9" "stopped"  "200"  "OK"
  [ "$status" -eq 0 ] && [ "$output" = "OK" ] || { echo "$output"; return 1; }
}
@test "AC5 verdict NEGATIVE PROOF: a non-HTML page (API JSON) fails" {
  run bash "$WALK" verdict "200 application/json" "200" "signin=200 bottles=9" "stopped"  "200"  "OK"
  [ "$status" -ne 0 ] && [[ "$output" == *"want 200 text/html"* ]] || { echo "$output"; return 1; }
}
@test "AC5 verdict NEGATIVE PROOF: an issuer that does not answer 200 fails" {
  run bash "$WALK" verdict "200 text/html" "500" "signin=200 bottles=9" "stopped"  "200"  "OK"
  [ "$status" -ne 0 ] && [[ "$output" == *"issuer"* ]] || { echo "$output"; return 1; }
}
@test "AC5 verdict NEGATIVE PROOF: a sign-in that is not 200 fails" {
  run bash "$WALK" verdict "200 text/html" "200" "signin=401 bottles=0" "stopped"  "200"  "OK"
  [ "$status" -ne 0 ] && [[ "$output" == *"sign-in not 200"* ]] || { echo "$output"; return 1; }
}
@test "AC5 verdict NEGATIVE PROOF: a box left running after stop fails (the stop NP)" {
  run bash "$WALK" verdict "200 text/html" "200" "signin=200 bottles=9" "running"  "200"  "OK"
  [ "$status" -ne 0 ] && [[ "$output" == *"not stopping/stopped"* ]] || { echo "$output"; return 1; }
}
@test "AC5 verdict NEGATIVE PROOF: a 404 main.js fails even when the page 200s (the title-only bug)" {
  run bash "$WALK" verdict "200 text/html" "200" "signin=200 bottles=9" "stopped"  "404"  "OK"
  [ "$status" -ne 0 ] && [[ "$output" == *"main.js"* ]] || { echo "$output"; return 1; }
}
@test "AC5 verdict NEGATIVE PROOF: a 0 bottle count fails even with sign-in 200 (broken data-copy/grant)" {
  run bash "$WALK" verdict "200 text/html" "200" "signin=200 bottles=0" "stopped"  "200"  "OK"
  [ "$status" -ne 0 ] && [[ "$output" == *"bottles="* ]] || { echo "$output"; return 1; }
}
@test "AC5 verdict NEGATIVE PROOF: a BAD served CSP fails (the systemd-unquoting mutant)" {
  run bash "$WALK" verdict "200 text/html" "200" "signin=200 bottles=9" "stopped"  "200"  "BAD"
  [ "$status" -ne 0 ] && [[ "$output" == *"CSP"* ]] || { echo "$output"; return 1; }
}

# a served CSP header carrying BOTH required directives (the quoted script hash + connect-src issuer)
GOOD_CSP="content-security-policy: default-src 'self'; script-src 'self' 'sha256-NkSN/d2KtN3a/SEnPcIqIblJGPaqA10HmE8O+bR4R5k='; connect-src 'self' http://127.0.0.1:13611; object-src 'none'"
b64(){ printf '%s' "$1" | base64 | tr -d '\n'; }

# --- the CSP verdict, mutation-proofed LOCALLY so the "drop either grep" mutant (gate-quality #5115)
#     is caught hermetically, not only by a live AWS run ---
@test "AC5 csp-verdict: a header with BOTH the script hash and connect-src issuer is OK" {
  run bash "$WALK" csp-verdict "$GOOD_CSP"
  [ "$status" -eq 0 ] && [ "$output" = "OK" ] || { echo "$output"; return 1; }
}
@test "AC5 csp-verdict NEGATIVE PROOF: a header MISSING the script hash is BAD (systemd stripped the quotes)" {
  run bash "$WALK" csp-verdict "content-security-policy: default-src 'self'; connect-src 'self' http://127.0.0.1:13611"
  [ "$status" -eq 0 ] && [ "$output" = "BAD" ] || { echo "$output"; return 1; }
}
@test "AC5 csp-verdict NEGATIVE PROOF: a header MISSING connect-src issuer is BAD (browser sign-in blocked)" {
  run bash "$WALK" csp-verdict "content-security-policy: default-src 'self'; script-src 'self' 'sha256-NkSN/d2KtN3a/SEnPcIqIblJGPaqA10HmE8O+bR4R5k='"
  [ "$status" -eq 0 ] && [ "$output" = "BAD" ] || { echo "$output"; return 1; }
}

# --- the parse glue, proofed against the EXACT run-39 shape: the thin on-box line must be caught here ---
@test "AC5 GLUE: the real on-box output line parses through to a passing verdict" {
  run bash "$WALK" check-output "page=[200 text/html; charset=utf-8] mainjs=200 cspb64=$(b64 "$GOOD_CSP") iss=200 signin=200 bottles=9" "stopped"
  [ "$status" -eq 0 ] && [ "$output" = "OK" ] || { echo "$output"; return 1; }
}
@test "AC5 GLUE NEGATIVE PROOF: an output line with signin but no bottles= fails (the run-39 bug)" {
  run bash "$WALK" check-output "page=[200 text/html] mainjs=200 cspb64=$(b64 "$GOOD_CSP") iss=200 signin=200" "stopped"
  [ "$status" -ne 0 ] && [[ "$output" == *"bottles="* ]] || { echo "$output"; return 1; }
}
@test "AC5 GLUE NEGATIVE PROOF: an output line whose CSP header is stripped fails at the CSP gate" {
  run bash "$WALK" check-output "page=[200 text/html] mainjs=200 cspb64=$(b64 "content-security-policy: default-src 'self'") iss=200 signin=200 bottles=9" "stopped"
  [ "$status" -ne 0 ] && [[ "$output" == *"CSP"* ]] || { echo "$output"; return 1; }
}
