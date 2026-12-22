#!/usr/bin/env bats
# @test-type: unit — node decides the speed verdict over fixture timings; the generator runs on a fixture
#   dump; no browser, no AWS. The live arm of aws-wine-diary-share.bats runs both on the real box.
# @domain: tests
# @card: #5154
# @owner: wren
# Covers: platform/scripts/aws-wine-diary-perf.mjs
# Covers: platform/scripts/aws-wine-diary-speed-bottles.sh
# #5154 AC2 (Jeff 12-22 15:30 "AWS mirrors Library"; the 2,000 live on the box only): with 2,000 bottles
# on the AWS box, the list draws within 6 s and a bottle opens within 2 s at p95, over 20 loads each on a
# throttled phone profile. NEGATIVE PROOF: a p95 over budget is red; too few loads, a list not at scale,
# or no sign-in is red with its own reason, never read as fast.

MJS="${BATS_TEST_DIRNAME}/../scripts/aws-wine-diary-perf.mjs"
SB="${BATS_TEST_DIRNAME}/../scripts/aws-wine-diary-speed-bottles.sh"
LIVE="${BATS_TEST_DIRNAME}/aws-wine-diary-share.bats"
NS='https://jeffbridwell.com/wine-diary#'

verdict() {
  node --input-type=module -e "
    import { speedVerdict } from '$MJS';
    const v = speedVerdict(JSON.parse(process.argv[1]));
    console.log(JSON.stringify(v)); process.exit(v.ok ? 0 : 1);" "$1"
}
# 20 loads at the given list and bottle times (ms), the list drawing N bottles
measures() { node -e "const [l,b,n]=process.argv.slice(1).map(Number);console.log(JSON.stringify({signedIn:true,bottlesShown:n,bottlesStored:2000,listMs:Array(20).fill(l),bottleMs:Array(20).fill(b)}))" "$1" "$2" "$3"; }

@test "#5154 AC2: p95 is the nearest-rank 95th percentile (19th of 20)" {
  run node --input-type=module -e "
    import { p95 } from '$MJS';
    const a = Array.from({ length: 20 }, (_, i) => (i + 1) * 100);
    console.log(p95(a), p95([7]), String(p95([])));"
  [ "$output" = "1900 7 NaN" ] || { echo "$output"; return 1; }
}

@test "#5154 AC2: a fast list and fast bottle pages at scale are green, and the list cap is said" {
  run verdict "$(measures 3000 800 1000)"
  [ "$status" -eq 0 ] && [[ "$output" == *'"listP95Ms":3000'* ]] && [[ "$output" == *'shows 1000 of 2000'* ]] || { echo "$output"; return 1; }
}

@test "#5154 AC2 NEGATIVE PROOF: a list over 6 s at p95 is red" {
  run verdict "$(measures 6500 800 1000)"
  [ "$status" -eq 1 ] && [[ "$output" == *"the list took 6500 ms"* ]] || { echo "$output"; return 1; }
}

@test "#5154 AC2 NEGATIVE PROOF: a bottle over 2 s to open at p95 is red" {
  run verdict "$(measures 3000 2500 1000)"
  [ "$status" -eq 1 ] && [[ "$output" == *"2500 ms to open"* ]] || { echo "$output"; return 1; }
}

@test "#5154 AC2 NEGATIVE PROOF: a list not drawn at scale, too few loads, or no sign-in is red, never fast" {
  run verdict "$(measures 100 100 11)"
  [ "$status" -eq 1 ] && [[ "$output" == *"not measured at scale"* ]] || { echo "scale: $output"; return 1; }
  run verdict '{"signedIn":true,"bottlesShown":1000,"listMs":[100,100],"bottleMs":[100,100]}'
  [ "$status" -eq 1 ] && [[ "$output" == *"only 2 of 20 list loads"* ]] || { echo "loads: $output"; return 1; }
  run verdict '{"signedIn":false,"bottlesShown":0,"listMs":[],"bottleMs":[]}'
  [ "$status" -eq 1 ] && [[ "$output" == *"not signed in"* ]] || { echo "sign-in: $output"; return 1; }
}

fixture_dump() {
  { printf '<urn:wine-diary:domains:security> { <%sprincipal-jeff> a <%sPrincipal> . }\n' "$NS" "$NS"
    printf '<urn:wine-diary:domains:wines> { <%swine-a-1> a <%sWine> . <%swine-b-2> a <%sWine> . }\n' "$NS" "$NS" "$NS" "$NS"
    for i in 1 2 3; do printf '<urn:wine-diary:domains:bottles> { <%sbottle-b-%s> a <%sBottle> . }\n' "$NS" "$i" "$NS"; done; } > "$1"
}

@test "#5154 AC2: the speed-check bottles bring the store to exactly the target, each naming a stored wine" {
  fixture_dump "$BATS_TEST_TMPDIR/d.trig"
  run bash "$SB" gen "$BATS_TEST_TMPDIR/d.trig" 2000 "$BATS_TEST_TMPDIR/add.trig"
  [ "$status" -eq 0 ] && [ "$output" = 1997 ] || { echo "$output"; return 1; }
  total=$(cat "$BATS_TEST_TMPDIR/d.trig" "$BATS_TEST_TMPDIR/add.trig" | grep -oE "a <${NS}Bottle>" | wc -l | tr -d ' ')
  [ "$total" = 2000 ] || { echo "store would hold $total"; return 1; }
  [ "$(grep -c '"speed check ' "$BATS_TEST_TMPDIR/add.trig")" = 1997 ] || return 1
  ! grep -oE "ofWine> <[^>]+>" "$BATS_TEST_TMPDIR/add.trig" | grep -vqE "wine-(a-1|b-2)>" || { echo "a bottle names a wine not in the store"; return 1; }
}

@test "#5154 AC2 NEGATIVE PROOF: a store already at the target gets none, and a store with no wines is refused" {
  fixture_dump "$BATS_TEST_TMPDIR/d.trig"
  run bash "$SB" gen "$BATS_TEST_TMPDIR/d.trig" 3 "$BATS_TEST_TMPDIR/add.trig"
  [ "$status" -eq 0 ] && [ "$output" = 0 ] && [ ! -s "$BATS_TEST_TMPDIR/add.trig" ] || { echo "$output"; return 1; }
  grep -v 'domains:wines' "$BATS_TEST_TMPDIR/d.trig" > "$BATS_TEST_TMPDIR/nowine.trig"
  run bash "$SB" gen "$BATS_TEST_TMPDIR/nowine.trig" 2000 "$BATS_TEST_TMPDIR/add.trig"
  [ "$status" -ne 0 ] && [[ "$output" == *"no wines"* ]] || { echo "$output"; return 1; }
}

@test "#5154 AC2: the live arm brings the box to 2,000 and runs the speed check on it, failing the run on red" {
  body=$(sed -n '/^@test "AC1 live/,/^}/p' "$LIVE")
  grep -q 'sb.sh add 2000' <<<"$body" || { echo "the live arm does not bring the box to 2,000"; return 1; }
  grep -q "grep -q '^stored=2000 '" <<<"$body" || { echo "the live arm does not check the box reached 2,000"; return 1; }
  grep -q 'node perf.mjs \$AWS' <<<"$body" || { echo "the live arm does not run the speed check"; return 1; }
  grep -A3 'node perf.mjs' <<<"$body" | grep -q 'fail=1' || { echo "a slow diary would not fail the live arm"; return 1; }
}
