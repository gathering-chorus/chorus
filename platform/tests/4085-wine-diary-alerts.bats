#!/usr/bin/env bats
# @test-type: unit — runs a throwaway Loki (its own temp dir and ports), pushes made-up diary lines, evaluates each row-made rule's exact LogQL; never the team's Loki
# @domain: alerts
# @card: #4085
# Checks platform/scripts/land-4085-rows, platform/scripts/monitor-alert and
# designing/domains/monitors/wine-diary-*-4085.json.
#
# #4085 AC8 — the diary's six alerts, made by the #4970 pattern and routed to kade:
# wine-diary-<d>-errors fires on a level=error line on that domain's routes in 15m;
# wine-diary-crash fires on a panic, or on more than one API start in 15m.
# NEGATIVE PROOF: a real level=error line fires its rule (only its domain's), and a quiet
# log (info lines on every domain, one start) fires none. A panic is the hook's own JSON
# line, event api.panic (wine-diary main.rs:599; Silas 12-12 08:00). The fixture lines carry the
# diary's real shape (job=wine-diary-api, event label, level and route in the JSON body;
# Silas 12-12 07:58).

# the same Loki build the team's Loki runs: found from that process, or LOKI_BIN, or PATH
LOKI_BIN="${LOKI_BIN:-$(ps -axo comm= | grep -E '/loki$' | head -1)}"
LOKI_BIN="${LOKI_BIN:-$(command -v loki)}"

setup_file() {
  ROOT="$(cd "$BATS_TEST_DIRNAME/../.." && pwd)"
  export ROOT T="$(mktemp -d)"
  [ -x "$LOKI_BIN" ] || { echo "no loki binary at $LOKI_BIN" >&2; return 1; }
  export PORT=$(( 41000 + $$ % 1000 )) GPORT=$(( 42000 + $$ % 1000 ))
  cat > "$T/loki.yaml" <<YAML
auth_enabled: false
server: { http_listen_port: $PORT, grpc_listen_port: $GPORT, log_level: error }
common:
  instance_addr: 127.0.0.1
  path_prefix: $T/data
  storage: { filesystem: { chunks_directory: $T/data/chunks, rules_directory: $T/data/rules } }
  replication_factor: 1
  ring: { kvstore: { store: inmemory } }
schema_config:
  configs: [ { from: 2020-10-24, store: boltdb-shipper, object_store: filesystem, schema: v11, index: { prefix: index_, period: 24h } } ]
limits_config: { reject_old_samples: false }
ingester: { max_chunk_age: 8784h }
YAML
  "$LOKI_BIN" -config.file="$T/loki.yaml" > "$T/loki.log" 2>&1 &
  echo $! > "$T/pid"
  for _ in $(seq 1 60); do curl -sf "http://127.0.0.1:$PORT/ready" >/dev/null 2>&1 && break; sleep 0.5; done
  curl -sf "http://127.0.0.1:$PORT/ready" >/dev/null || { cat "$T/loki.log" >&2; return 1; }
  export T0=$(( $(date +%s) - 3 * 3600 ))
  line() { printf '"{\\"event\\":\\"%s\\",\\"level\\":\\"%s\\",\\"route\\":\\"%s\\",\\"service\\":\\"wine-diary-api\\"}"' "$1" "$2" "$3"; }
  push() { curl -sf -H 'Content-Type: application/json' "http://127.0.0.1:$PORT/loki/api/v1/push" --data-binary "$1" >/dev/null; }
  # a quiet hour: info lines on every domain and one start, from T0-3600 to T0-1800
  vals=""
  for d in access bottles purchases tastings wines; do
    vals="$vals[\"$((T0 - 3000))000000000\",$(line api.request info /wine-diary/wine-diary-$d/rows)],"
  done
  push "{\"streams\":[{\"stream\":{\"job\":\"wine-diary-api\",\"event\":\"api.request\"},\"values\":[${vals%,}]},
    {\"stream\":{\"job\":\"wine-diary-api\",\"event\":\"api.started\"},\"values\":[[\"$((T0 - 3300))000000000\",$(line api.started info -)]]}]}" || return 1
  # T0: one error on a bottles route; T0+3600: two starts 5 minutes apart; T0+7200: a panic
  push "{\"streams\":[{\"stream\":{\"job\":\"wine-diary-api\",\"event\":\"api.request\"},\"values\":[[\"$((T0))000000000\",$(line api.request error /wine-diary/wine-diary-bottles/rows/x)]]},
    {\"stream\":{\"job\":\"wine-diary-api\",\"event\":\"api.started\"},\"values\":[[\"$((T0 + 3600))000000000\",$(line api.started info -)],[\"$((T0 + 3900))000000000\",$(line api.started info -)]]},
    {\"stream\":{\"job\":\"wine-diary-api\",\"event\":\"api.panic\"},\"values\":[[\"$((T0 + 7200))000000000\",$(line api.panic error -)]]}]}" || return 1
  sleep 2
}
teardown_file() { [ -f "$T/pid" ] && kill "$(cat "$T/pid")" 2>/dev/null; rm -rf "$T"; }

# the made rule's query for monitor $1 (sensor $3), evaluated by Loki at unix second $2
q() {
  local M="$ROOT/designing/domains/monitors" expr
  expr=$("$ROOT/platform/scripts/monitor-alert" build "$M/$1-monitor-4085.json" "$M/$3-sensor-4085.json" | python3 -c 'import json,sys;print(json.load(sys.stdin)["metricQuery"])')
  curl -sf -G "http://127.0.0.1:$PORT/loki/api/v1/query" --data-urlencode "query=$expr" --data-urlencode "time=$2" \
    | python3 -c 'import json,sys;[print(r["value"][1]) for r in json.load(sys.stdin)["data"]["result"]]'
}
errors() { q "wine-diary-$1-errors" "$2" "wine-diary-$1-errors"; }
crash() { q wine-diary-crash "$1" wine-diary-crash; }

@test "NEGATIVE PROOF: a quiet log (info on every domain, one start) fires none of the six" {
  for d in access bottles purchases tastings wines; do
    run errors "$d" $(( T0 - 2900 ))
    test "$status" -eq 0                 # the query answered (an empty answer proves only then)
    test -z "$output"
  done
  run crash $(( T0 - 2900 ))
  test "$status" -eq 0                 # the query answered (an empty answer proves only then)
  test -z "$output"
}

@test "a real level=error line on a bottles route fires bottles' rule, and only bottles'" {
  run errors bottles $(( T0 + 60 ))
  test "$status" -eq 0                 # the query answered (an empty answer proves only then)
  test "$output" = "1"
  for d in access purchases tastings wines; do
    run errors "$d" $(( T0 + 60 ))
    test "$status" -eq 0                 # the query answered (an empty answer proves only then)
    test -z "$output"
  done
}

@test "the error clears 15 minutes on" {
  run errors bottles $(( T0 + 16 * 60 ))
  test "$status" -eq 0                 # the query answered (an empty answer proves only then)
  test -z "$output"
}

@test "crash: two starts in 15 minutes fire; a panic fires; quiet after" {
  run crash $(( T0 + 3960 ))
  test "$status" -eq 0                 # the query answered (an empty answer proves only then)
  test "$output" = "2"
  run crash $(( T0 + 7260 ))
  test "$status" -eq 0                 # the query answered (an empty answer proves only then)
  test "$output" = "2"
  run crash $(( T0 + 9000 ))
  test "$status" -eq 0                 # the query answered (an empty answer proves only then)
  test -z "$output"
}

@test "the six Alert rows route to kade, each on its own domain, the crash on all five" {
  run python3 -c '
import importlib.machinery,importlib.util,json,os,sys
p=os.path.join(sys.argv[1],"platform/scripts/land-4085-rows")
l=importlib.machinery.SourceFileLoader("l",p);s=importlib.util.spec_from_loader("l",l);m=importlib.util.module_from_spec(s);l.exec_module(m)
for kind,name,f in m.rows()[0]:
    if kind=="alerts": print(name,f["alertRoute"],json.dumps(f["hasDomain"]))' "$ROOT"
  test "$status" -eq 0
  test "$(echo "$output" | grep -c ' kade ')" -eq 6
  echo "$output" | grep -qF 'wine-diary-bottles-errors-alert kade "wine-diary-bottles"'
  echo "$output" | grep -qF 'wine-diary-crash-alert kade ["wine-diary-access", "wine-diary-bottles", "wine-diary-purchases", "wine-diary-tastings", "wine-diary-wines"]'
  ! echo "$output" | grep -q jeff || return 1
}
