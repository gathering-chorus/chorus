#!/usr/bin/env bats
# @test-type: unit
# @domain: cicd
# @card: #5129
# @owner: wren
# Covers: platform/services/chorus-go/src/page.html
# #5129 AC6 (Jeff 12-20: "i get 1000 words on each issue that i cant understand") — the go page
# shows each red issue as its plain meaning and the risk if not fixed now, with the raw finding
# folded shut. The page reads them from the stored finding text, so the signed digest covers them.

PAGE="${BATS_TEST_DIRNAME}/../services/chorus-go/src/page.html"

# Run the page's own two functions (not a copy) on an input and print JSON.
run_page_fn() {
  node -e '
    const fs = require("fs");
    const src = fs.readFileSync(process.argv[1], "utf8");
    const pick = (name) => { const one = new RegExp("^function " + name + "\\(.*\\}$", "m").exec(src); const m = one || new RegExp("^function " + name + "\\([\\s\\S]*?\\n}", "m").exec(src); if (!m) throw new Error("missing " + name); return m[0]; };
    eval(pick("splitFindings") + "\n" + pick("plainOf") + "\nglobalThis.splitFindings=splitFindings; globalThis.plainOf=plainOf;");
    const out = splitFindings(process.argv[2]).map((r) => ({ raw: r, plain: plainOf(r) }));
    console.log(JSON.stringify(out));
  ' "$PAGE" "$1"
}

@test "AC6: an issue with plain lines shows its meaning and risk, raw kept for the fold" {
  in='src:code a.rs:3 — item 1 — the start is detached · means: a failed box start still says starting · risk: you think the copy is up when it is not | src:arch b.rs:9 — item 3 — reads the store · means: a script writes the page store directly · risk: low, one script'
  run run_page_fn "$in"
  [ "$status" -eq 0 ] || { echo "$output"; return 1; }
  [[ "$output" == *'"means":"a failed box start still says starting"'* ]] || { echo "$output"; return 1; }
  [[ "$output" == *'"risk":"you think the copy is up when it is not"'* ]] || { echo "$output"; return 1; }
  [[ "$output" == *'"means":"a script writes the page store directly"'* ]] || { echo "$output"; return 1; }
  [[ "$output" == *'item 1 — the start is detached'* ]] || { echo "the raw finding must stay for the fold: $output"; return 1; }
}

@test "AC6 NEGATIVE PROOF: an issue without plain lines is shown raw, never hidden behind an empty summary" {
  in='src:quality c.rs:1 — item 2 — a failure is swallowed | src:code d.rs:4 — item 1 — x · means:  · risk: '
  run run_page_fn "$in"
  [ "$status" -eq 0 ] || { echo "$output"; return 1; }
  [ "$(printf '%s' "$output" | grep -o '"plain":null' | wc -l | tr -d ' ')" = 2 ] || { echo "both must fall back to raw: $output"; return 1; }
}

# The page's real redBox, run against a minimal stand-in document; prints what each issue shows.
render_red() {
  node -e '
    const fs = require("fs");
    const src = fs.readFileSync(process.argv[1], "utf8");
    const pick = (name) => { const one = new RegExp("^function " + name + "\\(.*\\}$", "m").exec(src); const m = one || new RegExp("^function " + name + "\\([\\s\\S]*?\\n}", "m").exec(src); if (!m) throw new Error("missing " + name); return m[0]; };
    const el = (tag) => ({ tag, className: "", textContent: "", children: [], append(...c) { this.children.push(...c); } });
    globalThis.document = { createElement: el };
    eval(pick("splitFindings") + "\n" + pick("plainOf") + "\n" + pick("redBox") + "\nglobalThis.redBox=redBox;");
    const box = redBox({ gate: "code", findings: process.argv[2] });
    const show = (n) => ({ tag: n.tag, cls: n.className, text: n.textContent, kids: n.children.map(show) });
    console.log(JSON.stringify(show(box)));
  ' "$PAGE" "$1"
}

@test "AC6: the go page renders meaning and risk up front, the review's words folded in details" {
  run render_red 'src:code a.rs:3 — item 1 — the start is detached · means: a failed box start still says starting · risk: you think the copy is up when it is not'
  [ "$status" -eq 0 ] || { echo "$output"; return 1; }
  [[ "$output" == *'"cls":"means","text":"a failed box start still says starting"'* ]] || { echo "$output"; return 1; }
  [[ "$output" == *'"text":"Risk if not fixed now: you think the copy is up when it is not"'* ]] || { echo "$output"; return 1; }
  [[ "$output" == *'"tag":"details"'*'"text":"src:code a.rs:3 — item 1 — the start is detached'* ]] || { echo "the raw words must sit inside details: $output"; return 1; }
}

@test "AC6 NEGATIVE PROOF: the go page renders an issue without plain lines raw and open, no details fold" {
  run render_red 'src:quality c.rs:1 — item 2 — a failure is swallowed'
  [ "$status" -eq 0 ] || { echo "$output"; return 1; }
  [[ "$output" == *'"cls":"f","text":"src:quality c.rs:1 — item 2 — a failure is swallowed"'* ]] || { echo "$output"; return 1; }
  [[ "$output" != *'"tag":"details"'* && "$output" != *'"cls":"means"'* ]] || { echo "no fold and no blank meaning for a raw issue: $output"; return 1; }
}

@test "AC6: a plain line that runs over two lines still shows as meaning and risk (multi-line regex)" {
  in=$'src:code a.rs:3 — item 1 — x · means: saved notes\ncan vanish · risk: data loss\non save'
  run run_page_fn "$in"
  [ "$status" -eq 0 ] || { echo "$output"; return 1; }
  [[ "$output" != *'"plain":null'* ]] || { echo "a multi-line means/risk must still parse: $output"; return 1; }
  [[ "$output" == *'"means":"saved notes\ncan vanish"'* ]] || { echo "$output"; return 1; }
}
