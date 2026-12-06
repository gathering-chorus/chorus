#!/usr/bin/env bats
# @test-type: integration — runs test-athena-gen-people-5079.sh (a generated product, built and served)
# @domain: domains
# @card: #5079
# #5079 AC3: a product's people ship in its generated API and load at start into the graph
# sign-in reads, replacing only the subjects the file names.
# NEGATIVE PROOF: without the people file the new-host WebID is refused (403); a file in another
# graph refuses to start and writes nothing; a crash loop keeps the pre-move backup (all three in
# the script; a skipped one fails it).

@test "#5079 AC3: people ship in the API and load at start, with its negative proofs" {
  run bash "$BATS_TEST_DIRNAME/test-athena-gen-people-5079.sh"
  echo "$output"
  [ "$status" -eq 0 ]
  echo "$output" | grep -q "ok   all three negative proofs ran (3)"
}
