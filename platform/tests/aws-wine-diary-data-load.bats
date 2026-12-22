#!/usr/bin/env bats
# @test-type: unit — counts fixture backups and reads the Start's own on-box step; no AWS, no box.
# @domain: tests
# @card: #5154
# @owner: wren
# Covers: platform/scripts/aws-wine-diary-data-count.sh
# Covers: platform/scripts/aws-wine-diary-share.sh
# #5154 AC1 (Jeff 12-21 "wd run exactly same on library and aws down to users"; 12-22 15:30 "AWS mirrors
# Library"): every Start replaces the box's diary data with Library's newest nightly backup and counts
# both copies the same way (bottles, label photos, photo files); a difference fails the Start. The live
# arm of share.bats runs that step on the real box.
# NEGATIVE PROOF: a box copy missing one bottle (or one photo file) is caught; a Start that adds on top
# instead of replacing, or never compares, fails the check below.

COUNT="${BATS_TEST_DIRNAME}/../scripts/aws-wine-diary-data-count.sh"
SHARE="${BATS_TEST_DIRNAME}/../scripts/aws-wine-diary-share.sh"
NS='https://jeffbridwell.com/wine-diary#'

# a backup pair the way the diary writes one: a TriG dump and a photos archive
fixture() {
  local d="$1" n="$2"; mkdir -p "$d/bytes/wine-diary-bottles/photos"
  : > "$d/dump.trig"
  for i in $(seq 1 "$n"); do
    printf '<urn:g> {\n\t<%sbottle-%s>\n\t\ta <%sBottle> ;\n\t\t<%sname> "b%s" .\n}\n' "$NS" "$i" "$NS" "$NS" "$i" >> "$d/dump.trig"
    printf '<urn:g> { <%sphoto-%s> a <%sLabelPhoto> . }\n' "$NS" "$i" "$NS" >> "$d/dump.trig"
    printf 'x%s' "$i" > "$d/bytes/wine-diary-bottles/photos/p$i"; printf 'image/jpeg' > "$d/bytes/wine-diary-bottles/photos/p$i.type"
  done
  tar czf "$d/photos.tgz" -C "$d/bytes" .
}

@test "#5154 AC1: a backup is counted as its bottles, label photos and photo files" {
  fixture "$BATS_TEST_TMPDIR/lib" 3
  run bash "$COUNT" count "$BATS_TEST_TMPDIR/lib/dump.trig" "$BATS_TEST_TMPDIR/lib/photos.tgz"
  [ "$status" -eq 0 ] && [ "$output" = "bottles=3 labelphotos=3 files=6" ] || { echo "$output"; return 1; }
}

@test "#5154 AC1: the box's unpacked folder counts the same as Library's archive (both sides count one way)" {
  fixture "$BATS_TEST_TMPDIR/lib" 4
  a=$(bash "$COUNT" count "$BATS_TEST_TMPDIR/lib/dump.trig" "$BATS_TEST_TMPDIR/lib/photos.tgz")
  b=$(bash "$COUNT" count "$BATS_TEST_TMPDIR/lib/dump.trig" "$BATS_TEST_TMPDIR/lib/bytes")
  run bash "$COUNT" compare "$a" "$b"
  [ "$status" -eq 0 ] || { echo "archive $a / folder $b: $output"; return 1; }
}

@test "#5154 AC1 NEGATIVE PROOF: a box copy missing one bottle fails the comparison, naming both counts" {
  fixture "$BATS_TEST_TMPDIR/lib" 3; fixture "$BATS_TEST_TMPDIR/box" 2
  a=$(bash "$COUNT" count "$BATS_TEST_TMPDIR/lib/dump.trig" "$BATS_TEST_TMPDIR/lib/photos.tgz")
  b=$(bash "$COUNT" count "$BATS_TEST_TMPDIR/box/dump.trig" "$BATS_TEST_TMPDIR/box/bytes")
  run bash "$COUNT" compare "$a" "$b"
  [ "$status" -eq 1 ] && [[ "$output" == *"bottles=3"*"bottles=2"* ]] || { echo "$output"; return 1; }
}

@test "#5154 AC1 NEGATIVE PROOF: a box copy missing one photo file fails, even with every bottle there" {
  fixture "$BATS_TEST_TMPDIR/lib" 3
  a=$(bash "$COUNT" count "$BATS_TEST_TMPDIR/lib/dump.trig" "$BATS_TEST_TMPDIR/lib/photos.tgz")
  rm "$BATS_TEST_TMPDIR/lib/bytes/wine-diary-bottles/photos/p2"
  b=$(bash "$COUNT" count "$BATS_TEST_TMPDIR/lib/dump.trig" "$BATS_TEST_TMPDIR/lib/bytes")
  run bash "$COUNT" compare "$a" "$b"
  [ "$status" -eq 1 ] || { echo "a lost photo passed: $a / $b"; return 1; }
}

@test "#5154 AC1: a Mac's hidden ._ copies are not photos on either side (run 2: 369 on Library, 725 on the box)" {
  fixture "$BATS_TEST_TMPDIR/lib" 3
  a=$(bash "$COUNT" count "$BATS_TEST_TMPDIR/lib/dump.trig" "$BATS_TEST_TMPDIR/lib/photos.tgz")
  printf 'x' > "$BATS_TEST_TMPDIR/lib/bytes/wine-diary-bottles/photos/._p1"
  tar czf "$BATS_TEST_TMPDIR/lib/mac.tgz" -C "$BATS_TEST_TMPDIR/lib/bytes" .
  b=$(bash "$COUNT" count "$BATS_TEST_TMPDIR/lib/dump.trig" "$BATS_TEST_TMPDIR/lib/bytes")
  c=$(bash "$COUNT" count "$BATS_TEST_TMPDIR/lib/dump.trig" "$BATS_TEST_TMPDIR/lib/mac.tgz")
  [ "$a" = "$b" ] && [ "$a" = "$c" ] || { echo "plain $a / folder with ._ $b / archive with ._ $c"; return 1; }
  # and the box never unpacks them
  grep -q -- "--exclude='._\*'" "$SHARE" || { echo "the Start unpacks the Mac copies onto the box"; return 1; }
}

@test "#5154 AC1 NEGATIVE PROOF: a side that was never counted fails, never passes as equal" {
  run bash "$COUNT" compare "" ""
  [ "$status" -eq 1 ] || return 1
  run bash "$COUNT" count "$BATS_TEST_TMPDIR/nothing.trig" "$BATS_TEST_TMPDIR/nothing.tgz"
  [ "$status" -ne 0 ] || return 1
}

# the Start's own steps, read from a given copy of share.sh (so a mutant can be checked the same way)
check() {
  local f="$1"
  grep -q 'dtrig="$(ls -1t "$WD_BACKUP_DIR"/wine-diary_\*.trig' "$f" || { echo "the Start does not pick Library's newest backup"; return 1; }
  grep -q 'rm -rf "\\$D/store" "\\$D/bytes"' "$f" || { echo "the Start adds Library's data on top instead of replacing the box's"; return 1; }
  grep -q 'load "\\$t/dump.trig"' "$f" || { echo "the Start does not load the backup into the box's store"; return 1; }
  grep -q "data-count.sh compare '\${libcount}'" "$f" || { echo "the Start never compares the box's counts with Library's"; return 1; }
}
mutant() { sed "$1" "$SHARE" > "$BATS_TEST_TMPDIR/m.sh"; ! cmp -s "$SHARE" "$BATS_TEST_TMPDIR/m.sh" || { echo "mutant not made: $1"; return 2; }; }

@test "#5154 AC1: every Start replaces the box's data with Library's newest backup and compares the counts" {
  run check "$SHARE"
  [ "$status" -eq 0 ] || { echo "$output"; return 1; }
  # and it happens in `up`, the Start the operations page runs, before the box is left up
  awk '/^  up\)/,/^    ;;/' "$SHARE" | grep -q 'measure it equal (#5154)' || { echo "the load is not in the Start (up)"; return 1; }
}

@test "#5154 AC1 NEGATIVE PROOF: a Start that keeps the old data and loads on top fails the check" {
  mutant 's#rm -rf "\\$D/store" "\\$D/bytes"; ##' || return 1
  run check "$BATS_TEST_TMPDIR/m.sh"
  [ "$status" -ne 0 ] && [[ "$output" == *"on top"* ]] || { echo "$output"; return 1; }
}

@test "#5154 AC1 NEGATIVE PROOF: a Start that never compares fails the check" {
  mutant "/data-count.sh compare '\${libcount}'/d" || return 1
  run check "$BATS_TEST_TMPDIR/m.sh"
  [ "$status" -ne 0 ] && [[ "$output" == *"never compares"* ]] || { echo "$output"; return 1; }
}

@test "#5154 AC1 NEGATIVE PROOF: an empty Library count is never equal, even to an empty box" {
  run bash "$COUNT" compare "bottles=0 labelphotos=0 files=0" "bottles=0 labelphotos=0 files=0"
  [ "$status" -eq 1 ] && [[ "$output" == *"no bottles"* ]] || { echo "$output"; return 1; }
}

@test "#5154 AC1: an archive with no photo files counts 0, not 'unreadable'" {
  mkdir -p "$BATS_TEST_TMPDIR/e/photos"; tar czf "$BATS_TEST_TMPDIR/e.tgz" -C "$BATS_TEST_TMPDIR/e" .
  printf '<urn:g> { <%sb1> a <%sBottle> . }\n' "$NS" "$NS" > "$BATS_TEST_TMPDIR/e.trig"
  run bash "$COUNT" count "$BATS_TEST_TMPDIR/e.trig" "$BATS_TEST_TMPDIR/e.tgz"
  [ "$status" -eq 0 ] && [ "$output" = "bottles=1 labelphotos=0 files=0" ] || { echo "$output"; return 1; }
}

@test "#5154 AC1: the box builds the new copy beside the live one and swaps only after the counts compare equal" {
  body=$(awk '/measure it equal \(#5154\)/,/^EOF$/' "$SHARE")
  c=$(grep -n "data-count.sh compare" <<<"$body" | cut -d: -f1); m=$(grep -n 'mv "\\$D/store.new"' <<<"$body" | cut -d: -f1)
  [ -n "$c" ] && [ -n "$m" ] && [ "$c" -lt "$m" ] || { echo "the swap is not after the compare (compare $c, swap $m)"; return 1; }
  grep -q 'STORE_PATH="\\$D/store.new"' <<<"$body" || { echo "the load is not into the side copy"; return 1; }
}
