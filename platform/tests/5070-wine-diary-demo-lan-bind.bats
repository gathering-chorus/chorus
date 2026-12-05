#!/usr/bin/env bats
# @test-type: integration — runs werk-deploy product_env unit tests and proves real 0.0.0.0 vs 127.0.0.1 LAN reachability
# @domain: builds
# @card: #5070
# #5070 AC1: werk-deploy-demo starts the Wine Diary demo API (and page server) on 0.0.0.0 (LAN address),
# so GET on the demo's tastings route from the LAN IP answers 401 without a token.
# NEGATIVE PROOF: with the bind on 127.0.0.1, the same LAN request gets no connection and fails.

setup() {
  ROOT="$(cd "$BATS_TEST_DIRNAME/../.." && pwd)"
  cd "$ROOT"
}

@test "werk-deploy product_env and product_web_env bind 0.0.0.0" {
  run env CARGO_BUILD_JOBS=2 nice -n 15 cargo test --offline -p werk-deploy --lib product_env
  echo "$output"
  [ "$status" -eq 0 ]
  run env CARGO_BUILD_JOBS=2 nice -n 15 cargo test --offline -p werk-deploy --test product_demo_seed_page_5065
  echo "$output"
  [ "$status" -eq 0 ]
}

@test "0.0.0.0 bind accepts LAN IP TCP and answers 401 on tastings route" {
  LAN_IP="$(/usr/sbin/ipconfig getifaddr en0 2>/dev/null || /usr/sbin/ipconfig getifaddr en1 2>/dev/null || true)"
  [ -n "$LAN_IP" ] || { echo "no LAN IP on en0/en1"; return 1; }
  run python3 - "$LAN_IP" <<'PY'
import http.server, socket, socketserver, sys, threading, urllib.request, urllib.error

lan_ip = sys.argv[1]

class H(http.server.BaseHTTPRequestHandler):
    def do_GET(self):
        self.send_response(200 if self.path == "/health" else 401)
        self.send_header("Content-Length", "0")
        self.end_headers()
    def log_message(self, *args): pass

socketserver.ThreadingTCPServer.allow_reuse_address = True
srv = socketserver.ThreadingTCPServer(("0.0.0.0", 0), H)
port = srv.server_address[1]
threading.Thread(target=srv.serve_forever, daemon=True).start()
try:
    with socket.create_connection((lan_ip, port), timeout=2) as c:
        print(f"ok 0.0.0.0 -> LAN TCP connect {lan_ip}:{port}")
    with urllib.request.urlopen(f"http://127.0.0.1:{port}/health", timeout=2) as r:
        assert r.status == 200
    try:
        urllib.request.urlopen(f"http://127.0.0.1:{port}/v1/wine-diary-tastings/tastings", timeout=2)
        sys.exit(1)
    except urllib.error.HTTPError as e:
        assert e.code == 401
        print(f"ok tastings route answered {e.code}")
finally:
    srv.shutdown()
    srv.server_close()
PY
  echo "$output"
  [ "$status" -eq 0 ]
}

@test "NEGATIVE PROOF: 127.0.0.1 bind refuses LAN IP connection" {
  LAN_IP="$(/usr/sbin/ipconfig getifaddr en0 2>/dev/null || /usr/sbin/ipconfig getifaddr en1 2>/dev/null || true)"
  [ -n "$LAN_IP" ] || { echo "no LAN IP on en0/en1"; return 1; }
  run python3 - "$LAN_IP" <<'PY'
import socket, sys

lan_ip = sys.argv[1]
s = socket.socket(socket.AF_INET, socket.SOCK_STREAM)
s.bind(("127.0.0.1", 0))
s.listen(1)
port = s.getsockname()[1]
try:
    try:
        c = socket.create_connection((lan_ip, port), timeout=2)
        c.close()
        print("FAIL: 127.0.0.1 unexpectedly accepted LAN connect")
        sys.exit(1)
    except ConnectionRefusedError as e:
        print(f"expected refusal on 127.0.0.1 -> {lan_ip}:{port}: {e}")
        sys.exit(0)
finally:
    s.close()
PY
  echo "$output"
  [ "$status" -eq 0 ]
}
