#!/usr/bin/env bats
# @test-type: unit
# @domain: cicd
# @card: #5143
# @owner: wren
# Covers: platform/scripts/aws-wine-diary-share.sh
# #5143 — on 12-20 Jeff tapped Start on the ops page and nothing happened: chorus-go runs under
# launchd, whose PATH has no /usr/local/bin, so `aws` was never found, and `status` answered "none",
# which the page shows as stopped. A stand-in `aws` stands where the real one is; no AWS is called.

SHARE="${BATS_TEST_DIRNAME}/../scripts/aws-wine-diary-share.sh"

setup() {
  FAKE="$(mktemp -d)"
}
teardown() { rm -rf "$FAKE"; }

# The script as launchd would run it, with the stand-in dir in place of /usr/local/bin.
run_status() { sed "s#:/usr/local/bin:/opt/homebrew/bin#:$FAKE#" "$SHARE" > "$FAKE/share.sh"; env -i HOME="$HOME" PATH=/usr/bin:/bin bash "$FAKE/share.sh" status; }

@test "the script finds aws on its own under launchd's PATH" {
  printf '#!/bin/sh\ncase "$*" in *State.Name*) echo running;; *) echo i-0abc;; esac\n' > "$FAKE/aws"; chmod +x "$FAKE/aws"
  run run_status
  [ "$status" -eq 0 ]; [ "$output" = "running" ]
}

@test "negative proof: without the PATH line, aws is not found and the answer is not running" {
  printf '#!/bin/sh\necho running\n' > "$FAKE/aws"; chmod +x "$FAKE/aws"
  grep -v '^export PATH=' "$SHARE" > "$FAKE/share.sh"
  run env -i HOME="$HOME" PATH=/usr/bin:/bin bash "$FAKE/share.sh" status
  [ "$output" != "running" ]
}

@test "aws that cannot answer is unknown, never none" {
  printf '#!/bin/sh\nexit 255\n' > "$FAKE/aws"; chmod +x "$FAKE/aws"
  run run_status
  [ "$status" -eq 1 ]; [ "$output" = "unknown" ]
}

@test "no box at all is still none" {
  printf '#!/bin/sh\necho None\n' > "$FAKE/aws"; chmod +x "$FAKE/aws"
  run run_status
  [ "$status" -eq 0 ]; [ "$output" = "none" ]
}

@test "every aws call is bounded: connect and read timeouts reach the aws binary" {
  printf '#!/bin/sh\necho "$*" >> "%s/args"\ncase "$*" in *State.Name*) echo running;; *) echo i-0abc;; esac\n' "$FAKE" > "$FAKE/aws"; chmod +x "$FAKE/aws"
  run run_status
  [ "$output" = "running" ]
  [ "$(grep -c -- '--cli-connect-timeout 5 --cli-read-timeout 20' "$FAKE/args")" -eq 2 ] || { cat "$FAKE/args"; return 1; }
}

@test "NEGATIVE PROOF: without the wrapper the same check sees no timeout" {
  printf '#!/bin/sh\necho "$*" >> "%s/args"\necho None\n' "$FAKE" > "$FAKE/aws"; chmod +x "$FAKE/aws"
  sed -e "s#:/usr/local/bin:/opt/homebrew/bin#:$FAKE#" -e '/^aws(){/d' "$SHARE" > "$FAKE/share.sh"
  env -i HOME="$HOME" PATH=/usr/bin:/bin bash "$FAKE/share.sh" status >/dev/null
  ! grep -q -- '--cli-read-timeout' "$FAKE/args" || return 1
}

@test "cost prints the box type and its launch time in unix seconds" {
  printf '#!/bin/sh\ncase "$*" in *LaunchTime*) printf "t4g.small\\t2026-12-20T20:25:00+00:00\\n";; *) echo i-0abc;; esac\n' > "$FAKE/aws"; chmod +x "$FAKE/aws"
  sed "s#:/usr/local/bin:/opt/homebrew/bin#:$FAKE#" "$SHARE" > "$FAKE/share.sh"
  run env -i HOME="$HOME" PATH=/usr/bin:/bin bash "$FAKE/share.sh" cost
  [ "$status" -eq 0 ]; [ "$output" = "$(printf 't4g.small\t1797798300')" ] || { echo "$output"; return 1; }
}

@test "NEGATIVE PROOF: cost prints nothing and fails when aws cannot answer" {
  printf '#!/bin/sh\nexit 255\n' > "$FAKE/aws"; chmod +x "$FAKE/aws"
  sed "s#:/usr/local/bin:/opt/homebrew/bin#:$FAKE#" "$SHARE" > "$FAKE/share.sh"
  run env -i HOME="$HOME" PATH=/usr/bin:/bin bash "$FAKE/share.sh" cost
  [ "$status" -eq 1 ]; [ -z "$output" ]
}

@test "down waits for the box to be stopped, after the stop" {
  printf '#!/bin/sh\necho "$1 $2" >> "%s/calls"\ncase "$*" in *InstanceId*) echo i-0abc;; esac\n' "$FAKE" > "$FAKE/aws"; chmod +x "$FAKE/aws"
  sed "s#:/usr/local/bin:/opt/homebrew/bin#:$FAKE#" "$SHARE" > "$FAKE/share.sh"
  env -i HOME="$HOME" PATH=/usr/bin:/bin bash "$FAKE/share.sh" down >/dev/null 2>&1
  stop=$(grep -n '^ec2 stop-instances' "$FAKE/calls" | cut -d: -f1); wait=$(grep -n '^ec2 wait' "$FAKE/calls" | cut -d: -f1)
  [ -n "$stop" ] && [ -n "$wait" ] && [ "$wait" -gt "$stop" ] || { cat "$FAKE/calls"; return 1; }
}

@test "NEGATIVE PROOF: without the wait line, down returns while the box may still be stopping" {
  printf '#!/bin/sh\necho "$1 $2" >> "%s/calls"\ncase "$*" in *InstanceId*) echo i-0abc;; esac\n' "$FAKE" > "$FAKE/aws"; chmod +x "$FAKE/aws"
  sed -e "s#:/usr/local/bin:/opt/homebrew/bin#:$FAKE#" -e '/ec2 wait instance-stopped/d' "$SHARE" > "$FAKE/share.sh"
  env -i HOME="$HOME" PATH=/usr/bin:/bin bash "$FAKE/share.sh" down >/dev/null 2>&1
  grep -q '^ec2 stop-instances' "$FAKE/calls" || return 1
  ! grep -q '^ec2 wait' "$FAKE/calls" || return 1
}

@test "down fails when the stop is not confirmed, so the page never says Stop finished for a box still up" {
  printf '#!/bin/sh\ncase "$*" in *InstanceId*) echo i-0abc;; *"wait instance-stopped"*) exit 255;; esac\n' > "$FAKE/aws"; chmod +x "$FAKE/aws"
  sed "s#:/usr/local/bin:/opt/homebrew/bin#:$FAKE#" "$SHARE" > "$FAKE/share.sh"
  run env -i HOME="$HOME" PATH=/usr/bin:/bin bash "$FAKE/share.sh" down
  [ "$status" -eq 1 ] || { echo "$output"; return 1; }
  [[ "$output" == *"stop not confirmed"* ]] || { echo "$output"; return 1; }
  # NEGATIVE PROOF: a confirmed stop exits 0
  printf '#!/bin/sh\ncase "$*" in *InstanceId*) echo i-0abc;; esac\n' > "$FAKE/aws"
  run env -i HOME="$HOME" PATH=/usr/bin:/bin bash "$FAKE/share.sh" down
  [ "$status" -eq 0 ] || { echo "$output"; return 1; }
}

@test "down fails when AWS cannot say which box is up, never 'no box'" {
  printf '#!/bin/sh\nexit 255\n' > "$FAKE/aws"; chmod +x "$FAKE/aws"
  sed "s#:/usr/local/bin:/opt/homebrew/bin#:$FAKE#" "$SHARE" > "$FAKE/share.sh"
  run env -i HOME="$HOME" PATH=/usr/bin:/bin bash "$FAKE/share.sh" down
  [ "$status" -eq 1 ] || { echo "$output"; return 1; }
  [[ "$output" != *"no box"* ]] || { echo "$output"; return 1; }
  # NEGATIVE PROOF: AWS answering that there is no box is still "no box", exit 0
  printf '#!/bin/sh\necho None\n' > "$FAKE/aws"
  run env -i HOME="$HOME" PATH=/usr/bin:/bin bash "$FAKE/share.sh" down
  [ "$status" -eq 0 ] && [[ "$output" == *"no box"* ]] || { echo "$output"; return 1; }
}
