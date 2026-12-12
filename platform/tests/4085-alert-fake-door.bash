# @test-type: helper — sourced by the #4085 alert-case tests (4085-case-closes.bats, 4085-deep-health-one-case.bats)
# @domain: alerts
# @card: #4085
# A fake model door for alert-case: like the real one, it keeps caseOf as an edge and
# reads it back as alert-<alert> (12-12 07:48). Sourced by the #4085 alert-case tests.
alert_fake_door() {
  T="$1"
  mkdir -p "$T/bin"
  cat > "$T/bin/curl" <<EOS
#!/bin/bash
m=GET; body=""; url=""
while [ \$# -gt 0 ]; do case "\$1" in -X) m="\$2"; shift ;; --data-binary) body=\$(cat "\${2#@}"); shift ;; -H|-o|-w|--max-time) shift ;; http*) url="\$1" ;; esac; shift; done
python3 - "$T/rows.json" "\$m" "\$url" "\$body" <<'PY'
import json,sys,urllib.parse as u
p,m,url,body=sys.argv[1:5]; rows=json.load(open(p))
if m=="GET":
    q=dict(u.parse_qsl(u.urlparse(url).query))
    out=[r for r in rows if all(r.get(k)==v for k,v in q.items() if k in("caseOf","caseSubject"))
         and (q.get("caseClosedAt.absent")!="true" or not r.get("caseClosedAt"))]
    if "limit" in q: out=out[:int(q["limit"])]   # the door answers at most limit rows
    print(json.dumps({"data":out}, indent=1)); print(200); sys.exit()
b=json.loads(body)
if m=="POST":
    b["caseOf"]="alert-"+b["caseOf"]   # the edge, read back as the Alert row's IRI
    rows.append(b)
else:
    name=u.urlparse(url).path.rsplit("/",1)[-1]
    for r in rows:
        if r["name"]==name: r.update(b)
json.dump(rows,open(p,"w")); print("{}"); print(200)
PY
EOS
  chmod +x "$T/bin/curl"
  printf '#!/bin/bash\necho tok-alerts\n' > "$T/token"; chmod +x "$T/token"
  export ALERT_CURL="$T/bin/curl" ALERT_DOOR="http://door.test" ALERT_TOKEN_BIN="$T/token"
  echo '[]' > "$T/rows.json"
}
open_cases() { python3 -c 'import json,sys;print(sum(1 for r in json.load(open(sys.argv[1])) if not r.get("caseClosedAt")))' "$T/rows.json"; }
all_cases() { python3 -c 'import json,sys;print(len(json.load(open(sys.argv[1]))))' "$T/rows.json"; }
# the pre-#4085 alert-case: the bare caseOf lookup, for the negative proofs
old_alert_case() {
  sed 's/caseOf=$(enc "$(case_of "$1")")/caseOf=$(enc "$1")/g' "$1" > "$2"; chmod +x "$2"
  # the rewrite must have changed all three lookups (open/close, firing, subjects), or the proof proves nothing
  test "$(grep -cF 'case_of "$1"' "$2")" -eq 0 && test "$(grep -cF 'caseOf=$(enc "$1")' "$2")" -eq 3
}
