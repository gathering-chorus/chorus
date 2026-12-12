#!/usr/bin/env python3
# @test-type: helper — the strict stub door run by 5118-door-create-rules.bats and 5119-product-edge-names.bats
# @domain: tests
# @card: #5118
"""A stub for crawl-products' door() that applies the real door's create and PATCH rules.

#5119 and #5118: two live passes had every ADR, Page and Endpoint row refused by rules the old
stubs did not know (a full IRI on an edge; then the mint's double-prefix). This stub follows the
rule list in /tmp/5118-rules.md (Wren 17:04), and takes its two tables from their sources, never
from a copy:
  - each class's fields and required fields: the door's own GET /v1/schema/<class> (Wren 17:05),
    read once per run; unreachable is a loud failure (exit 3), never a pass
  - which kinds mint bare and which prefixed: the KINDS table in athena-model's source
    (STRICT_DOOR_KINDS_SRC, default platform/services/athena-model/src/lib.rs)

Usage, as crawl-products calls door(): <verb> [id] [fields-json], with DOOR_CLASS=<domain>/<class>.
Env: STRICT_DOOR_DIR (state: writes log, schema cache), STRICT_DOOR_TARGETS (JSON {local: Class}:
the rows the store holds), OWLAPI (default http://localhost:3360).
"""
import json
import os
import re
import sys
import urllib.request

ROOT = os.path.abspath(os.path.join(os.path.dirname(__file__), "..", ".."))
STATE = os.environ["STRICT_DOOR_DIR"]
OWLAPI = os.environ.get("OWLAPI", "http://localhost:3360").rstrip("/")
KINDS_SRC = os.environ.get("STRICT_DOOR_KINDS_SRC", os.path.join(ROOT, "platform/services/athena-model/src/lib.rs"))
SAFE = re.compile(r"[A-Za-z0-9_-]{1,128}")  # athena-make is_safe_local


def refuse(msg, code=1):
    print('{ "error": "validation", "message": %s }' % json.dumps(msg, ensure_ascii=False))
    sys.exit(code)


def kinds():
    """athena-model KINDS: kind -> (Class, bare). Read from the source; none parsed is a failure."""
    src = open(KINDS_SRC, encoding="utf-8").read()
    i = src.find("const KINDS")
    j = src.find("];", i)
    rows = re.findall(r'\(\s*"([a-z0-9-]+)"\s*,\s*"([A-Za-z]+)"\s*,\s*(true|false)\s*\)', src[i:j]) if i >= 0 else []
    if not rows:
        refuse("strict door: no KINDS table in %s — cannot mint, so nothing is taken" % KINDS_SRC, 3)
    return {k: (c, b == "true") for k, c, b in rows}


def kebab(cls):  # athena-make kind_of_class
    return re.sub(r"(?<!^)([A-Z])", r"-\1", cls).lower()


def slug(v):  # athena-model normalize_slug
    s = re.sub(r"[^a-z0-9]+", "-", v.strip().lower()).strip("-")
    if not s:
        refuse("empty-name: '%s' normalizes to nothing" % v)
    return s


def schema(door_class):
    cls = door_class.split("/")[1]
    cls = cls[:-1] if cls.endswith("s") else cls
    cache = os.path.join(STATE, "schema-%s.json" % cls)
    if not os.path.exists(cache):
        url = "%s/v1/schema/%s" % (OWLAPI, cls)
        try:
            body = urllib.request.urlopen(url, timeout=10).read()
            d = json.loads(body)
            d["fields"]
        except Exception as e:  # the door's answer is the truth; without it, nothing is taken
            refuse("strict door: cannot read %s (%s) — no shape, so nothing is taken" % (url, e), 3)
        open(cache, "wb").write(body)
    d = json.load(open(cache))
    fields = {}
    for f in d["fields"]:
        name, _, ann = f.partition("|")
        fields[name] = ann[len("edge:"):] if ann.startswith("edge:") else None
    return fields, d.get("writeRequired") or []


def targets():
    return json.load(open(os.environ["STRICT_DOOR_TARGETS"]))


def mint_and_check(prop, cls, value):
    """athena-model plan: mint the target by its kind's grain, refuse a double prefix, then the
    target must exist and be of the edge's class."""
    kind = kebab(cls)
    table = kinds()
    bare = table[kind][1] if kind in table else False  # a served class not in the table is prefixed
    n = slug(value)
    if not bare and n.startswith(kind + "-"):
        refuse("double-prefix: '%s' already starts with '%s-' — pass the bare name; the mint adds the prefix (ADR-040 Rule 0)" % (value, kind))
    local = n if bare else "%s-%s" % (kind, n)
    have = targets()
    if local not in have:
        refuse("unknown-target: %s → <chorus:%s> exists neither in the store nor in this batch" % (prop, local))
    if have[local] != cls:
        refuse("shape-violation: %s → <chorus:%s> is not a %s" % (prop, local, cls))


def values(v):
    return v if isinstance(v, list) else [v]


def log(*parts):
    with open(os.path.join(STATE, "writes"), "a") as f:
        f.write(" ".join(parts) + "\n")


def main():
    verb = sys.argv[1]
    door_class = os.environ.get("DOOR_CLASS", "")
    if verb == "served":
        print(json.dumps(sorted(schema(door_class)[0])))
        return
    if verb == "list":
        print("[]")
        return
    if verb == "exists":
        sys.exit(0 if sys.argv[2] in targets() else 1)
    if verb == "athena-delete":
        log(door_class, verb, sys.argv[2])
        return
    rid, body = sys.argv[2], json.loads(sys.argv[3])
    fields, required = schema(door_class)
    if verb == "athena-add":
        # crawl-products' door() drops None before a create (crawl-products:253); the door itself
        # refuses null on a create (athena-make 1729)
        body = {k: v for k, v in body.items() if v is not None}
        if not SAFE.fullmatch(rid):
            refuse("invalid entity name")
        for k in body:
            if k not in ("name", "label") and k not in fields:
                refuse("off-model property '%s' is not in the shape" % k)
        for k, v in body.items():
            cls = fields.get(k)
            if cls is None or k == "ownedBy":
                continue
            for x in values(v):
                if x == "":
                    continue
                if not SAFE.fullmatch(x):
                    refuse("invalid local name '%s' for edge '%s'" % (x, k))
                mint_and_check(k, cls, x)
        present = set(body) | {"ownedBy"}  # the door sets the owner from the verified caller
        for r in required:
            if r not in present:
                refuse("'%s' is required by the shape and the body does not carry it" % r)
        log(door_class, verb, rid, json.dumps(body))
        return
    if verb == "athena-set":
        if rid not in targets():
            refuse("entity does not exist; PATCH changes a row, it never creates one")
        for k, v in body.items():
            if k in ("name", "ownedBy", "type", "iri"):
                refuse("'%s' cannot be patched" % k)
            if k not in fields and v is not None:
                refuse("off-model property '%s' is not in the shape; a patch may remove it (null) but not set it" % k)
            cls = fields.get(k)
            if cls is None or v is None:
                continue
            kind = kebab(cls)
            for x in values(v):
                local = re.split(r"[#:]", x)[-1]  # athena-make 4097-4098
                local = local[len(kind) + 1:] if local.startswith(kind + "-") else local
                mint_and_check(k, cls, local)
        log(door_class, verb, rid, json.dumps(body))
        return
    refuse("strict door: unknown verb %s" % verb, 3)


if __name__ == "__main__":
    main()
