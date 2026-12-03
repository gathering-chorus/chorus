#!/bin/sh
# @domain: policies
# #4960 — a git tree in $1 holding violations of policy-qual-stdout-to-loki-no-log-files; the check run there must count them.
# #5059 — two kinds: a committed *.log file, and a tracked LaunchAgent whose StandardErrorPath is a .log file
# (key and value on separate lines, as plutil writes them). The plist's StandardOutPath goes to /dev/null: not counted.
set -e
cd "$1"
git init -q .
echo "x" > run.log
mkdir -p launchd
cat > launchd/com.example.svc.plist <<'PLIST'
<?xml version="1.0" encoding="UTF-8"?>
<plist version="1.0"><dict>
	<key>Label</key>
	<string>com.example.svc</string>
	<key>StandardOutPath</key>
	<string>/dev/null</string>
	<key>StandardErrorPath</key>
	<string>/Users/x/Library/Logs/svc.log</string>
</dict></plist>
PLIST
git add -A
