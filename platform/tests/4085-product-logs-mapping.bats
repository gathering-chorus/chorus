#!/usr/bin/env bats
# @test-type: unit — runs log-harvest-gen.py on fixture plists, mapping and Loki jobs; no store, no Loki, no live LaunchDaemons
# @domain: logs
# @card: #4085
# Checks platform/scripts/log-harvest-gen.py, platform/scripts/land-4085-rows and the Logs fold in platform/api/public/athena/facets.js.
#
# #4085 AC9 — the diary's API runs as its own account from /Library/LaunchDaemons
# (com.wine-diary.api; Silas 12-12 08:01), outside the LaunchAgents the harvest read. A
# UnitDomainMapping row naming it puts its log (Loki job wine-diary-api) on all five
# Wine Diary domains, so each domain's Logs fold reads it. Option (b): only a daemon a
# mapping row names is read; Chorus units there and unmapped ones never are.
# NEGATIVE PROOF: with the mapping removed, no LogSource carries a diary domain, so the
# fold reads 0 (the run counts 0 units).

GEN="$BATS_TEST_DIRNAME/../scripts/log-harvest-gen.py"

setup() {
  T="$BATS_TEST_TMPDIR"
  mkdir -p "$T/agents" "$T/daemons" "$T/logs"
  : > "$T/logs/api.log"
  python3 - "$T" <<'PY'
import plistlib,sys
t=sys.argv[1]
for label in ("com.wine-diary.api", "com.chorus.jeff-signer", "com.other.thing"):
    plistlib.dump({"Label":label,"StandardOutPath":f"{t}/logs/api.log","StandardErrorPath":f"{t}/logs/api.log"},
                  open(f"{t}/daemons/{label}.plist","wb"))
PY
  for d in access bottles purchases tastings wines; do printf 'com.wine-diary.api\twine-diary-%s\n' "$d"; done > "$T/map.tsv"
  printf 'com.chorus.jeff-signer\tidentity\n' >> "$T/map.tsv"
  printf 'wine-diary-api\n' > "$T/jobs"
}

gen() { python3 "$GEN" --plists "$T/agents" --daemons "$T/daemons" --mapping "$1" --loki-jobs "$T/jobs"; }
domains_of() { awk -v u="<urn:chorus:logsource-library-$1>" '$0==u{f=1;next} f&&/^$/{f=0} f&&/hasDomain/{print $2}' | sed 's/chorus://' | tr '\n' ' '; }

@test "the mapped diary daemon is one LogSource on all five domains, with its Loki job" {
  run gen "$T/map.tsv"
  test "$status" -eq 0
  test "$(echo "$output" | domains_of com.wine-diary.api)" = "wine-diary-access wine-diary-bottles wine-diary-purchases wine-diary-tastings wine-diary-wines "
  echo "$output" | grep -qF 'chorus:lokiJob "wine-diary-api"'
}

@test "option (b): a Chorus unit in LaunchDaemons and an unmapped product unit are never read" {
  run gen "$T/map.tsv"
  ! echo "$output" | grep -qF 'logsource-library-com.chorus.jeff-signer' || return 1
  ! echo "$output" | grep -qF 'logsource-library-com.other.thing' || return 1
  run python3 "$GEN" --plists "$T/agents" --daemons "$T/daemons" --mapping "$T/map.tsv" --loki-jobs "$T/jobs" --check
  test "$status" -eq 0                               # nothing read, so nothing unmapped
}

@test "NEGATIVE PROOF: with the mapping removed, no LogSource carries a diary domain (the fold reads 0)" {
  grep -v wine-diary "$T/map.tsv" > "$T/nomap.tsv"
  run gen "$T/nomap.tsv"
  test "$status" -eq 0
  test "$(echo "$output" | grep -c 'chorus:hasDomain chorus:wine-diary-')" -eq 0
  echo "$output" | grep -qF '0 units'
}

@test "another account's log the harvest may not stat is unobservable, never a crash" {
  python3 - "$T" <<'PY'
import plistlib,sys
t=sys.argv[1]
plistlib.dump({"Label":"com.wine-diary.api","StandardOutPath":"/var/root/nope/api.log"},open(f"{t}/daemons/com.wine-diary.api.plist","wb"))
PY
  run gen "$T/map.tsv"
  test "$status" -eq 0
  echo "$output" | grep -qE 'logStatus "(unobservable|missing)"'
}

@test "land-4085-rows writes the mapping row: the diary's label on the five domains" {
  run python3 -c '
import importlib.machinery,importlib.util,json,os,sys
p=os.path.join(sys.argv[1],"land-4085-rows")
l=importlib.machinery.SourceFileLoader("l",p);s=importlib.util.spec_from_loader("l",l);m=importlib.util.module_from_spec(s);l.exec_module(m)
for kind,name,f in m.rows()[0]:
    if kind=="unitdomainmappings": print(name,f["launchdLabel"],json.dumps(f["hasDomain"]))' "$BATS_TEST_DIRNAME/../scripts"
  test "$status" -eq 0
  test "$output" = 'unitdomain-wine-diary-api com.wine-diary.api ["wine-diary-access", "wine-diary-bottles", "wine-diary-purchases", "wine-diary-tastings", "wine-diary-wines"]'
}

# the Logs fold's filter, read from the shipped facets.js (never copied), run on rows in node:
# prints one line per row, "in" or "out", for domain $1; $2 = the filter's source (onDomain, or the old one)
fold() {
  node -e '
const fs=require("fs"); const src=fs.readFileSync(process.argv[1],"utf8");
const dname=process.argv[2];
const tail=eval("("+src.match(/function tail\(iri\) \{[^\n]*\}/)[0]+")");
const onDomain=eval(src.match(/const onDomain = (r => [^\n]*);/)[1]);
const old=r => tail(r.hasDomain || (r.links && r.links.hasDomain) || "") === dname;
const f=process.argv[3]==="old"?old:onDomain;
const rows=[
  {launchdLabel:"com.chorus.api", hasDomain:"https://jeffbridwell.com/chorus#logs"},
  {launchdLabel:"com.chorus.hooks", links:{hasDomain:"chorus:logs"}},
  {launchdLabel:"com.wine-diary.api", hasDomain:["chorus:wine-diary-access","chorus:wine-diary-bottles","chorus:wine-diary-wines"]},
];
for (const r of rows) console.log(r.launchdLabel, f(r)?"in":"out");' "$BATS_TEST_DIRNAME/../api/public/athena/facets.js" "$1" "$2"
}

@test "the Logs fold: a single-domain Chorus unit lists as before, both edge shapes" {
  run fold logs new
  test "$status" -eq 0
  test "$output" = "$(printf 'com.chorus.api in\ncom.chorus.hooks in\ncom.wine-diary.api out')"
}

@test "the Logs fold reads every domain edge of a multi-domain row, not only the last" {
  run fold wine-diary-access new
  test "$output" = "$(printf 'com.chorus.api out\ncom.chorus.hooks out\ncom.wine-diary.api in')"
  run fold wine-diary-wines new
  echo "$output" | grep -qx 'com.wine-diary.api in'
}

@test "NEGATIVE PROOF: the old filter misses the diary on its first domain, while still listing Chorus's" {
  run fold wine-diary-access old
  echo "$output" | grep -qx 'com.wine-diary.api out'
  run fold logs old
  echo "$output" | grep -qx 'com.chorus.api in'
}

@test "a unit with one readable and one unreadable log reports on the readable one" {
  python3 - "$T" <<'PY'
import plistlib,sys
t=sys.argv[1]
plistlib.dump({"Label":"com.wine-diary.api","StandardOutPath":"/var/root/nope/api.log","StandardErrorPath":f"{t}/logs/api.log"},open(f"{t}/daemons/com.wine-diary.api.plist","wb"))
PY
  run gen "$T/map.tsv"
  test "$status" -eq 0
  echo "$output" | grep -qF 'logStatus "active"'
}

@test "one label in two plists is one LogSource, and its Loki job comes from the com.<product>.api rule" {
  cp "$T/daemons/com.wine-diary.api.plist" "$T/daemons/com.wine-diary.api.copy.plist"
  run gen "$T/map.tsv"
  test "$status" -eq 0
  test "$(echo "$output" | grep -c '^<urn:chorus:logsource-library-com.wine-diary.api>$')" -eq 1
  echo "$output" | grep -qF 'chorus:lokiJob "wine-diary-api"'
}
