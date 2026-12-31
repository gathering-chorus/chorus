#!/usr/bin/env bats
# @test-type: unit — node runs the pure verdict over fixture page facts; no browser, no network.
# @domain: tests
# @card: #5123, #5151
# @owner: wren
# Covers: platform/scripts/aws-wine-diary-browser-signin.mjs
# #5123 R1 — the browser sign-in check is green only for a signed-in diary with bottles and every
# label photo loaded. Each clause has its own fixture that goes RED (#3734): a blank page, a sign-in
# error, a page with no photo, and a photo that did not load.

verdict() {
  node --input-type=module -e "
    import { signedInVerdict } from '${BATS_TEST_DIRNAME}/../../platform/scripts/aws-wine-diary-browser-signin.mjs';
    const v = signedInVerdict(JSON.parse(process.argv[1]));
    console.log(JSON.stringify(v)); process.exit(v.ok ? 0 : 1);" "$1"
}
GOOD='{"signedIn":true,"bottleCount":11,"imagesTotal":3,"imagesLoaded":3,"errorText":"","msgText":"","nameTried":true,"nameSaved":true}'

@test "R1: a signed-in diary with bottles and every label photo loaded is green" {
  run verdict "$GOOD"
  [ "$status" -eq 0 ] || { echo "$output"; return 1; }
}

@test "R1 NEGATIVE PROOF: a blank page (signed in, no bottles) is red" {
  run verdict '{"signedIn":true,"bottleCount":0,"imagesTotal":0,"imagesLoaded":0,"errorText":""}'
  [ "$status" -eq 1 ] && [[ "$output" == *"blank page"* ]] || { echo "$output"; return 1; }
}

@test "R1 NEGATIVE PROOF: a sign-in error page is red" {
  run verdict '{"signedIn":false,"bottleCount":0,"imagesTotal":0,"imagesLoaded":0,"errorText":"Invalid issuer"}'
  [ "$status" -eq 1 ] && [[ "$output" == *"not signed in"* && "$output" == *"Invalid issuer"* ]] || { echo "$output"; return 1; }
}

@test "R1 NEGATIVE PROOF: bottles but no label photo on the page is red" {
  run verdict '{"signedIn":true,"bottleCount":11,"imagesTotal":0,"imagesLoaded":0,"errorText":""}'
  [ "$status" -eq 1 ] && [[ "$output" == *"no label photo"* ]] || { echo "$output"; return 1; }
}

@test "R1 NEGATIVE PROOF: a label photo that did not load (the blank-photo bug) is red, counted" {
  run verdict '{"signedIn":true,"bottleCount":11,"imagesTotal":3,"imagesLoaded":1,"errorText":""}'
  [ "$status" -eq 1 ] && [[ "$output" == *"2 of 3 on-screen label photos did not load"* ]] || { echo "$output"; return 1; }
}

@test "R1 NEGATIVE PROOF: no facts at all is never green" {
  run verdict 'null'
  [ "$status" -eq 1 ] || { echo "$output"; return 1; }
}

@test "R1 (run 22): the diary page with bottles and no sign-in control reads as signed in" {
  run node --input-type=module -e "
    import { signedInFromPage } from '${BATS_TEST_DIRNAME}/../../platform/scripts/aws-wine-diary-browser-signin.mjs';
    process.exit(signedInFromPage({ hasPassword: false, title: 'Wine Diary', controls: ['Add a bottle', 'Sort', 'Menu'] }) ? 0 : 1);"
  [ "$status" -eq 0 ] || { echo "a signed-in diary read as not signed in"; return 1; }
}

@test "R1 NEGATIVE PROOF (run 22): the diary still offering its Sign in button is NOT signed in" {
  # run 22: no password box, title 'Wine Diary', but the page offered 'Sign in' -> the old check said signed in
  run node --input-type=module -e "
    import { signedInFromPage } from '${BATS_TEST_DIRNAME}/../../platform/scripts/aws-wine-diary-browser-signin.mjs';
    process.exit(signedInFromPage({ hasPassword: false, title: 'Wine Diary', controls: ['⋯', 'Sign in'] }) ? 0 : 1);"
  [ "$status" -ne 0 ] || { echo "the Sign in screen read as signed in (the run 22 false pass)"; return 1; }
}

@test "#5151 NEGATIVE PROOF: stuck on Signing you in is red even with bottles" {
  run verdict '{"signedIn":true,"bottleCount":11,"imagesTotal":3,"imagesLoaded":3,"errorText":"","msgText":"Signing you in…","nameTried":true,"nameSaved":true}'
  [ "$status" -ne 0 ] || { echo "$output"; return 1; }
  [[ "$output" == *"Signing you in"* ]] || { echo "$output"; return 1; }
}

@test "#5151 NEGATIVE PROOF: a name that does not save and read back is red" {
  run verdict '{"signedIn":true,"bottleCount":11,"imagesTotal":3,"imagesLoaded":3,"errorText":"","msgText":"","nameTried":true,"nameSaved":false}'
  [ "$status" -ne 0 ] || { echo "$output"; return 1; }
  run verdict '{"signedIn":true,"bottleCount":11,"imagesTotal":3,"imagesLoaded":3,"errorText":"","msgText":"","nameTried":false,"nameSaved":false}'
  [ "$status" -ne 0 ] || { echo "$output"; return 1; }
}

@test "#5150: a signed-in member who already has a name is green without a save-a-name offer" {
  run verdict '{"signedIn":true,"bottleCount":11,"imagesTotal":3,"imagesLoaded":3,"errorText":"","msgText":"","nameAlreadySet":true,"nameTried":false,"nameSaved":false}'
  [ "$status" -eq 0 ] || { echo "$output"; return 1; }
  # NEGATIVE PROOF: no name set and none offered stays red (the live-run AC1 cause)
  run verdict '{"signedIn":true,"bottleCount":11,"imagesTotal":3,"imagesLoaded":3,"errorText":"","msgText":"","nameAlreadySet":false,"nameTried":false,"nameSaved":false}'
  [ "$status" -ne 0 ] && [[ "$output" == *"no way to save a name"* ]] || { echo "$output"; return 1; }
}
