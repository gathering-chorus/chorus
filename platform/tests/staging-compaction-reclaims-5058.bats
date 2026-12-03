#!/usr/bin/env bats
# @test-type: integration — a real Fuseki (TDB2) on a temp store and a local port; never the live stores.
# @domain: persistence
# @card: #5058
# @owner: silas
#
# #5058 AC1 — the reclaim. A TDB2 store keeps every replaced copy until it is compacted:
# the live staging store held one generation of ~410 GB on 2026-12-02 20:20. Fuseki's
# compaction with deleteOld=true, run by athena-deploy's `staging compact` (the step
# `staging copy` now ends with, AC2), leaves one generation the size of one load. Jeff 2026-12-03 06:30: the live
# store is compacted once, after the land.
# Measured 2026-12-03 06:41 on Fuseki 6.0.0 (Borg Queen 06:55, 5.1.0: same): one load 195 MB, ten loads 531 MB, compacted 195 MB.
# NEGATIVE PROOF: the same ten loads without the compaction stay over the limit.
# The server is started with a bounded life (alarm, 40 s; a test needs ~15 s), so the test
# never has to stop it; bats waits for it, so the bound is also the suite's time.

ROOT="$(cd "$BATS_TEST_DIRNAME/../.." && pwd)"
CANON="$(dirname "$(git -C "$ROOT" rev-parse --path-format=absolute --git-common-dir)")"   # canonical, also from inside a werk
# the Fuseki prod runs (5.1.0, in the repo owner's home), not whatever else is installed
FUSEKI_HOME="${FUSEKI_HOME:-${CHORUS_OWNER_HOME:-$(eval echo ~"$(stat -f %Su "$CANON")")}/.gathering/data/fuseki-5.1.0}"
JAVA="${JAVA:-/opt/homebrew/opt/openjdk/bin/java}"

setup() {
  [ -f "$FUSEKI_HOME/fuseki-server.jar" ] && [ -x "$JAVA" ] || skip "no Fuseki at $FUSEKI_HOME or no java at $JAVA — UNMEASURED, not green"
  T="$BATS_TEST_TMPDIR"; mkdir -p "$T/db" "$T/base"
  P=$(python3 -c 'import socket; s=socket.socket(); s.bind(("127.0.0.1",0)); print(s.getsockname()[1])')
  URL="http://localhost:$P"
  (cd "$T" && FUSEKI_BASE="$T/base" FUSEKI_HOME="$FUSEKI_HOME" \
    perl -e 'alarm shift; exec @ARGV' 40 "$JAVA" -Xmx512m -cp "$FUSEKI_HOME/fuseki-server.jar" org.apache.jena.fuseki.cmd.FusekiCmd \
      --port="$P" --update --tdb2 --loc="$T/db" /stg >"$T/log" 2>&1 3>&- &)
  for _ in $(seq 60); do curl -sf -o /dev/null "$URL/\$/ping" && break; sleep 0.5; done
  curl -sf -o /dev/null "$URL/\$/ping" || { cat "$T/log"; return 1; }
  python3 -c 'for i in range(50000): print(f"<urn:s{i}> <urn:p> \"value {i} padding padding padding\" .")' > "$T/d.nt"
}

load_copy() { curl -sf -o /dev/null -X PUT -H 'Content-Type: application/n-triples' --data-binary @"$T/d.nt" "$URL/stg/data?graph=urn:g"; }
kb() { du -sk "$T/db" | cut -f1; }

# athena-deploy's own `staging compact` (compact_polling), not a shell copy of it. The test
# server has no password; a dummy one keeps the real credential file out of the request.
setup_file() {
  export ATHENA_TARGET="${CARGO_TARGET_DIR:-$ROOT/target/$(id -un)}"
  CARGO_TARGET_DIR="$ATHENA_TARGET" cargo build -q --release --manifest-path "$ROOT/platform/services/athena-deploy/Cargo.toml"
}
compact() {
  CHORUS_FUSEKI_BASE="$URL" STAGING_DATASET=stg STAGING_PROD_DATASET=pods STAGING_COMPACT_WAIT_SECS=30 \
    FUSEKI_ADMIN_PASSWORD=unused-test-server "$ATHENA_TARGET/release/athena-deploy" staging compact
}

@test "AC1: a store grown by ten copies compacts to one generation the size of one load" {
  load_copy; one=$(kb)
  for _ in $(seq 9); do load_copy; done; grown=$(kb)
  run compact
  [ "$status" -eq 0 ] || { echo "athena-deploy staging compact: $output"; return 1; }
  [[ "$output" == *"staging compacted"* ]] || { echo "$output"; return 1; }
  after=$(kb); gens=$(ls -d "$T"/db/Data-* | wc -l | tr -d ' ')
  echo "one load ${one} KB, ten loads ${grown} KB, compacted ${after} KB, ${gens} generation(s)" >&3
  [ "$gens" -eq 1 ] || return 1
  [ "$after" -le $(( one * 11 / 10 )) ] || return 1
}

@test "AC1 NEGATIVE: without the compaction the same ten copies stay over the limit" {
  load_copy; one=$(kb)
  for _ in $(seq 9); do load_copy; done; grown=$(kb)
  echo "one load ${one} KB, ten loads ${grown} KB, not compacted" >&3
  [ "$grown" -gt $(( one * 11 / 10 )) ] || { echo "the check cannot tell a grown store from a compacted one"; return 1; }
}
