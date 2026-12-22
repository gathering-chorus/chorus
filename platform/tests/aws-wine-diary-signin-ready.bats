#!/usr/bin/env bats
# @test-type: unit — node drives the check's own wait and verdict over a stand-in page; no browser, no network.
# @domain: tests
# @card: #5153
# @owner: wren
# Covers: platform/scripts/aws-wine-diary-browser-signin.mjs
# #5153 AC1 (Jeff 12-22 09:57: no new review layer, no temporary box): the live AWS browser check waits
# for the bottles to show before it reads the page, and a list that never draws is its own red, named
# as a timeout. #5149 run 2 read "Wine Diary ⋯" with 0 bottles while the API had 9: the old 20 s wait
# swallowed its timeout and the check read a page still loading. NEGATIVE PROOF: a page whose bottles
# never appear fails on the timeout; a check that reads before they render fails the case.

MJS="${BATS_TEST_DIRNAME}/../../platform/scripts/aws-wine-diary-browser-signin.mjs"

# a stand-in page whose first bottle becomes visible after APPEAR_MS (never, if APPEAR_MS is "never")
wait_run() {
  node --input-type=module -e "
    import { waitForBottles } from '$MJS';
    const appear = process.argv[1], limit = Number(process.argv[2]);
    const page = { locator: () => ({ first: () => ({ waitFor: ({ timeout }) => new Promise((ok, no) => {
      if (appear === 'never') return setTimeout(() => no(new Error('Timeout')), timeout);
      const t = Number(appear); if (t > timeout) return setTimeout(() => no(new Error('Timeout')), timeout);
      setTimeout(ok, t); }) }) }) };
    const r = await waitForBottles(page, limit);
    console.log(JSON.stringify(r)); process.exit(r.appeared ? 0 : 1);" "$1" "$2"
}
verdict() {
  node --input-type=module -e "
    import { signedInVerdict } from '$MJS';
    const v = signedInVerdict(JSON.parse(process.argv[1]));
    console.log(JSON.stringify(v)); process.exit(v.ok ? 0 : 1);" "$1"
}
GOOD='{"signedIn":true,"bottleCount":9,"imagesTotal":3,"imagesLoaded":3,"errorText":"","msgText":"","nameTried":true,"nameSaved":true,"bottlesAppeared":true,"readyWaitSecs":60}'

@test "#5153 AC1: a list that draws late (1.5 s) is waited for, not read early" {
  run wait_run 1500 4000
  [ "$status" -eq 0 ] || { echo "the wait gave up before the bottles drew: $output"; return 1; }
}

@test "#5153 AC1 NEGATIVE PROOF: bottles that never appear end the wait as a timeout, not as success" {
  run wait_run never 800
  [ "$status" -eq 1 ] && [[ "$output" == *'"appeared":false'* ]] || { echo "$output"; return 1; }
}

@test "#5153 AC1 NEGATIVE PROOF: a timed-out wait is red with its own reason, even if a count slipped in" {
  run verdict '{"signedIn":true,"bottleCount":9,"imagesTotal":3,"imagesLoaded":3,"errorText":"","msgText":"","nameTried":true,"nameSaved":true,"bottlesAppeared":false,"readyWaitSecs":60}'
  [ "$status" -eq 1 ] && [[ "$output" == *"did not appear within 60 s"* ]] || { echo "$output"; return 1; }
}

@test "#5153 AC1: a list that drew in time, with bottles and photos, is green" {
  run verdict "$GOOD"
  [ "$status" -eq 0 ] || { echo "$output"; return 1; }
}

@test "#5153 AC1 NEGATIVE PROOF: the live check reads the page only after the wait (no swallowed 20 s wait left)" {
  # the check's own source: the facts are read after waitForBottles, and no wait for the list swallows its timeout
  w=$(grep -n 'await waitForBottles(page' "$MJS" | head -1 | cut -d: -f1)
  f=$(grep -n 'const facts = await page.evaluate' "$MJS" | head -1 | cut -d: -f1)
  [ -n "$w" ] && [ -n "$f" ] && [ "$w" -lt "$f" ] || { echo "the facts are read before the wait (wait line $w, facts line $f)"; return 1; }
  ! grep -qE "\[data-bottle\], \.bottle'\)\.first\(\)\.waitFor\(\{ timeout: [0-9]+ \}\)\.catch\(\(\) => \{\}\)" "$MJS" \
    || { echo "a bottle wait that swallows its timeout is back"; return 1; }
}
