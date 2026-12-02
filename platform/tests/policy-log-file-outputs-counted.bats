#!/usr/bin/env bats
# @test-type: contract — the real policy-validate runs the planned command check in throwaway git trees; no store, no network.
# @domain: policies
# @card: #5059
# @owner: silas
#
# #5059 AC3 — qual-stdout-to-loki-no-log-files counts tracked service config that writes to a
# log file. It listed only committed *.log files, which .gitignore already hides; 236 plist
# outputs to .log files went uncounted (2026-12-02).

# Shared setup, named so a change to it runs this suite: platform/tests/5059-helpers.bash
load 5059-helpers

tree() { d="$BATS_TEST_TMPDIR/$1"; mkdir -p "$d"; (cd "$d" && git init -q .); echo "$d"; }

plist() {
  cat > "$1" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<plist version="1.0"><dict>
	<key>Label</key>
	<string>com.example.x</string>
	<key>StandardOutPath</key>
	<string>$2</string>
</dict></plist>
PLIST
}

@test "negative proof: a tracked plist whose StandardOutPath is a .log file is counted" {
  d=$(tree red); plist "$d/x.plist" /Users/x/Library/Logs/x.log; (cd "$d" && git add -A)
  policy_as qual-stdout-to-loki-no-log-files 0
  run sh -c "cd '$d' && '$PV'"
  [ "$status" -eq 1 ] || { echo "$output"; return 1; }
  [[ "$output" == *"FAIL qual-stdout-to-loki-no-log-files 1 > 0"* ]] || { echo "$output"; return 1; }
}

@test "the plan's fixture holds both kinds and both are counted" {
  d=$(tree fx); sh "$ROOT/platform/tests/fixtures/4960/qual-stdout-to-loki-no-log-files.sh" "$d" >/dev/null
  policy_as qual-stdout-to-loki-no-log-files 0
  run sh -c "cd '$d' && '$PV'"
  [[ "$output" == *"FAIL qual-stdout-to-loki-no-log-files 2 > 0"* ]] || { echo "$output"; return 1; }
}

@test "an untracked plist, or one that writes to /dev/null, is clean" {
  d=$(tree clean); plist "$d/null.plist" /dev/null; (cd "$d" && git add -A); plist "$d/untracked.plist" /tmp/u.log
  policy_as qual-stdout-to-loki-no-log-files 0
  run sh -c "cd '$d' && '$PV'"
  [ "$status" -eq 0 ] || { echo "$output"; return 1; }
}
