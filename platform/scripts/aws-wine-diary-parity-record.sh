#!/usr/bin/env bash
# aws-wine-diary-parity-record.sh (#5123 R5/R9) — run the behavior checks against both live copies and
# keep the result for the operations page (Jeff 17:37: "i need to see same behavior and data").
#   aws-wine-diary-parity-record.sh <aws-release-file>
# <aws-release-file> is the box's /opt/wine-diary/RELEASE (the live arm fetches it over SSM).
# Writes <go store>/ops/wine-diary-parity.json, 0600 in a 0700 dir, in the schema chorus-go's ops.rs
# pins (PARITY_SCHEMA 1): {schema, library_commit, aws_commit, at, lines}. The go store is the
# account's own (~/.chorus/go, from the directory service, never $HOME or an env path), so only the
# pipeline's account (jeffbridwell) writes it and no role can forge a green panel (Silas 17:44).
# Exit: the parity check's own exit (0 same, 1 drift, 2 down). A record is written ONLY for a full
# measured answer (0 or 1): a down copy or an aborted check writes nothing and leaves the last record,
# which the page then shows as old — never a fresh row from a half result (Silas 17:55).
set -uo pipefail
HERE="$(cd "$(dirname "$0")" && pwd)"
AWS_REL="${1:?the RELEASE file from the box}"
SRC_DIR="${WD_SRC_DIR:-/Users/jeffbridwell/CascadeProjects/wine-diary}"
LIB_URL="${WD_LIBRARY_URL:-https://chorusconsulting.ai/wine-diary}"
AWS_URL="${WD_AWS_URL:-https://chorusconsulting.ai/wine-diary-aws}"
fail(){ echo "parity-record: FAIL $*" >&2; exit 2; }
commit_of(){ awk -F'\t' '$1=="commit"{print $2}' "$1"; }

lib_rel="$(mktemp)"; model="$(mktemp)"; out="$(mktemp)"; trap 'rm -f "$lib_rel" "$model" "$out"' EXIT
bash "$HERE/aws-wine-diary-release.sh" > "$lib_rel" || fail "the running Library release could not be read"
lib="$(commit_of "$lib_rel")"; aws="$(commit_of "$AWS_REL")"
# the collections both copies should serve: the model at the release Library runs
git -C "$SRC_DIR" show "$lib:api/src/model.rs" > "$model" 2>/dev/null || fail "no model at the Library commit $lib"
bash "$HERE/aws-wine-diary-parity.sh" "$LIB_URL" "$AWS_URL" "$model" > "$out"; rc=$?
case "$rc" in 0|1) ;; *) cat "$out"; echo "parity-record: not measured (exit $rc) — no record written" >&2; exit 2 ;; esac

if [ -n "${WD_GO_STORE:-}" ]; then store="$WD_GO_STORE"          # tests only: never the real store
else
  user="$(/usr/bin/id -un)"
  home="$(/usr/bin/dscl . -read "/Users/$user" NFSHomeDirectory 2>/dev/null | sed 's/^NFSHomeDirectory: *//')"
  [ -n "$home" ] || fail "no home for $user in the directory service"
  store="$home/.chorus/go"
fi
mkdir -p "$store/ops" && chmod 700 "$store" "$store/ops" || fail "cannot make $store/ops"
python3 - "$lib" "$aws" "$out" "$store/ops/wine-diary-parity.json" <<'PY' || fail "cannot write the record"
import json, os, sys, time
lib, aws, out, dest = sys.argv[1:5]
rec = {"schema": 1, "library_commit": lib, "aws_commit": aws, "at": int(time.time()), "lines": open(out).read()}
tmp = dest + ".tmp"
with open(tmp, "w") as f: json.dump(rec, f)
os.chmod(tmp, 0o600); os.replace(tmp, dest)
PY
cat "$out"
exit "$rc"
