# @domain: builds
# #5058 — a tiny real cargo crate in two werks, for the shared-build-folder suites.
ROOT="$(cd "$BATS_TEST_DIRNAME/../.." && pwd)"
# the scratch werks sit outside the repo, where its rust-toolchain.toml does not reach
export RUSTUP_TOOLCHAIN="${RUSTUP_TOOLCHAIN:-$(cd "$ROOT" && rustup show active-toolchain 2>/dev/null | cut -d' ' -f1)}"

# tiny_werk <dir> <with-retired-test: yes|no> — a werk holding one std-only crate
tiny_werk() {
  mkdir -p "$1/tiny/src"
  printf '[package]\nname = "tiny5058"\nversion = "0.1.0"\nedition = "2021"\n[workspace]\n' > "$1/tiny/Cargo.toml"
  { echo 'pub fn one() -> u32 { 1 }'
    echo '#[cfg(test)] mod t { #[test] fn kept_case() { assert_eq!(super::one(), 1); }'
    [ "$2" = yes ] && echo '#[test] fn retired_case() {}'
    echo '}'; } > "$1/tiny/src/lib.rs"
}

# kb <dir> — the folder's size in KB
kb() { du -sk "$1" | awk '{print $1}'; }
