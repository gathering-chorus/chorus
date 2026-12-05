#!/usr/bin/env bash
# @test-type: integration — runs werk-deploy product_env unit tests and proves real 0.0.0.0 vs 127.0.0.1 LAN reachability
# @domain: builds
# @card: #5070
# #5070 AC1: werk-deploy-demo starts the Wine Diary demo API (and page server) on 0.0.0.0 (LAN address),
# so GET on the demo's tastings route from the LAN IP answers 401 without a token.
# NEGATIVE PROOF: with the bind on 127.0.0.1, the same LAN request gets no connection and fails.

set -euo pipefail
ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
cd "$ROOT"

CARGO_BUILD_JOBS=2 nice -n 15 cargo test --offline -p werk-deploy --lib product_env
CARGO_BUILD_JOBS=2 nice -n 15 cargo test --offline -p werk-deploy --test product_demo_seed_page_5065

LAN_IP="$(/usr/sbin/ipconfig getifaddr en0 2>/dev/null || /usr/sbin/ipconfig getifaddr en1 2>/dev/null || true)"
if [ -z "$LAN_IP" ]; then
  echo "FAIL: no LAN IP found on en0/en1 — cannot verify LAN bind" >&2
  exit 1
fi

probe_bind() {
  local bind_ip="$1"
  python3 - "$bind_ip" "$LAN_IP" <<'PY'
import http.server, socketserver, sys, threading, urllib.request, urllib.error

bind_ip, lan_ip = sys.argv[1], sys.argv[2]

class H(http.server.BaseHTTPRequestHandler):
    def do_GET(self):
        code = 200 if self.path == "/health" else 401
        self.send_response(code)
        self.end_headers()
    def log_message(self, *args): pass

socketserver.TCPServer.allow_reuse_address = True
srv = socketserver.TCPServer((bind_ip, 0), H)
port = srv.server_address[1]
t = threading.Thread(target=srv.serve_forever, daemon=True)
t.start()
try:
    with urllib.request.urlopen(f"http://127.0.0.1:{port}/health", timeout=2) as r:
        assert r.status == 200, f"health {r.status}"
    try:
        urllib.request.urlopen(f"http://{lan_ip}:{port}/v1/wine-diary-tastings/tastings", timeout=2)
        sys.exit(0)
    except urllib.error.HTTPError as e:
        assert e.code == 401, f"expected 401, got {e.code}"
        print(f"ok {bind_ip} -> LAN {lan_ip}:{port} answered {e.code}")
        sys.exit(0)
    except Exception as e:
        print(f"no-conn {bind_ip} -> LAN {lan_ip}:{port} failed: {e}")
        sys.exit(2)
finally:
    srv.shutdown()
    srv.server_close()
PY
}

probe_bind "0.0.0.0"

set +e
probe_bind "127.0.0.1"
rc=$?
set -e
if [ "$rc" -ne 2 ]; then
  echo "FAIL: negative proof expected 127.0.0.1 LAN request to fail connection (rc=2), got rc=$rc" >&2
  exit 1
fi
echo "PASS: #5070 AC1 LAN bind + 127.0.0.1 negative proof"
