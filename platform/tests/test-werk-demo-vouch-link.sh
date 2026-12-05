#!/usr/bin/env bash
# @test-type: unit — runs werk-demo vouch link acceptance/refusal test
# @domain: decisions
# @card: #5070
# #5070 AC2: the owner vouch for a Wine Diary demo accepts the LAN link and still refuses a localhost link.

set -euo pipefail
ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
cd "$ROOT"

CARGO_BUILD_JOBS=2 nice -n 15 cargo test --offline -p werk-demo --test demo_order_4875 the_wine_diary_owner_vouch_accepts_lan_link_and_refuses_localhost_5070
echo "PASS: #5070 AC2 vouch link accepts LAN and refuses localhost"
