#!/usr/bin/env bats
# @test-type: unit — the model file or the rows plan against a fixture of the door (LAND_LIVE_JSON);
# dry run, no store, no network, the runner is never called
# @domain: principles
# @card: #5056 AC1 · owner: wren
# Covers: platform/scripts/land-5056-rows
# What Jeff sees on the principles page: roles named as a reader of principles, from an edge in the model.
# Model source this suite reads, named so a change to it runs this suite: roles/silas/ontology/chorus.ttl
# Shared setup, named so a change to it runs this suite: platform/tests/5056-helpers.bash

load 5056-helpers

setup() { setup_5056; }

@test "AC1: the model names roles as a reader of principles" {
  run readers_of "$MODEL" principles
  [ "$status" -eq 0 ] || { echo "$output"; return 1; }
  echo "$output" | grep -qx 'roles' || { echo "readers of principles: $output"; return 1; }
}

@test "AC1 NEGATIVE: without that edge the same read names no reader" {
  grep -vF 'chorus:roles chorus:consumes chorus:principles .' "$MODEL" > "$T/without.ttl"
  ! cmp -s "$MODEL" "$T/without.ttl" || { echo "the fixture did not change the file"; return 1; }
  run readers_of "$T/without.ttl" principles
  ! echo "$output" | grep -qx 'roles' || { echo "roles is still read as a reader: $output"; return 1; }
  # and the read itself still works on that file: roles still reads security there
  run readers_of "$T/without.ttl" security
  echo "$output" | grep -qx 'roles' || { echo "the read found nothing at all: $output"; return 1; }
}
