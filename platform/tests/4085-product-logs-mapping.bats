#!/usr/bin/env bats
# @test-type: unit — the diary's UnitDomainMapping row from land-4085-rows, and the Logs fold's filter run in node; no store, no live service
# @domain: logs
# @card: #4085
# Checks platform/scripts/land-4085-rows and the Logs fold in platform/api/public/athena/facets.js.
# #5117 reopen AC3 (Wren 12-12 15:13): the log-harvest-gen.py tests are gone with #4085's edit to that
# script, retired by #4199 (the crawler writes LogSource rows); the crawler's own proof is
# platform/services/chorus-crawl/tests/product_logs_5117.rs.
#
# #4085 AC9 — the diary's API runs as its own account from /Library/LaunchDaemons
# (com.wine-diary.api); the UnitDomainMapping row land-4085-rows writes names its log on all five
# Wine Diary domains, and each domain's Logs fold reads every domain edge of a row.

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

