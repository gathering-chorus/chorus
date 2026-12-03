#!/usr/bin/env bats
# @test-type: e2e — reads the staging store's directory on this machine after an athena run.
# @needs: machine — the staging store exists only on Library; a card run leaves it to the nightly
# @domain: athena
# @card: #5058
# @owner: silas
#
# #5058 AC1 — the one-time reclaim: after the first athena run that compacts, staging holds
# ONE TDB2 generation and it is model-sized. On 2026-12-02 20:20 it held Data-0001 at ~410 GB
# (df 172 GiB free). NEGATIVE PROOF: today's store fails both checks (one generation, but
# hundreds of GB), so this test is red until a compaction has run.

STAGING="${STAGING_DB_DIR:-${CHORUS_OWNER_HOME:-$HOME}/.gathering/data/databases/staging}"   # the nightly runs as the owner
LIMIT_GB="${STAGING_LIMIT_GB:-20}"

@test "AC1: staging holds one generation, under the limit" {
  [ -d "$STAGING" ] || { echo "no staging store at $STAGING — UNMEASURED, not green"; return 1; }
  gens=$(find "$STAGING" -maxdepth 1 -name 'Data-*' -type d | wc -l | tr -d ' ')
  [ "$gens" -eq 1 ] || { echo "$gens generations in $STAGING"; return 1; }
  kb=$(du -sk "$STAGING" | awk '{print $1}')
  [ "$kb" -lt $((LIMIT_GB * 1024 * 1024)) ] || { echo "staging is $((kb / 1024 / 1024)) GB, limit $LIMIT_GB"; return 1; }
}
