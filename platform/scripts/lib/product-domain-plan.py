#!/usr/bin/env python3
"""#5117 AC1 — plan a product's Domain-row load. Writes nothing to the store.
# @domain: tests

  product-domain-plan.py check <product> <dir>
      <dir>/all.nt (the product's designing/data/domain-instances.ttl, by riot) and
      <dir>/products.json (the Product rows). Prints `<owner>\t<rows>` per owner.
      Refuses (exit 4, one line naming every reason) when a Domain is not in the
      Product's hasDomain or has no single owner: the whole load stops.

  product-domain-plan.py rows <product> <dir> <owner> <served.json>
      The same checks, then one JSON line per row of <owner>:
      {"id", "fields", "skipped"}. fields is the whole row as the door takes it: every
      chorus: IRI absolute, a literal as its text, and null for a field the product owns
      (its ttl uses it on any Domain row) that this row leaves out, so an edge removed
      from the ttl leaves the store; a field only Chorus sets (gapCard) is never touched. skipped names each ttl field that is not written:
      gaps and status are off Domain since #5045 (Wren 12-11 20:21); dependsOn and
      definesVocabulary wait for the door fix (WAITS_FOR_DOOR); and a field the door
      does not serve is never written.
"""
import json
import os
import re
import sys

NS = "https://jeffbridwell.com/chorus#"
# #5119: an edge on an ADR, Page or Endpoint row is sent as the target's local name, never NS + it.
# The door's create refuses a full IRI ("invalid local name … for edge", 422); a stub that took
# anything hid it until the first live pass after #5117 refused all 110 rows.
# #5118: and the name is the one the door's mint takes (athena-model mint, ADR-040 Rule 0): a
# Domain is a bare kind (chorus:<name>), so hasDomain is the domain's name; Repository and
# CodeKind are prefixed kinds (chorus:<kind>-<name>), so the mint adds "repository-" and
# "code-kind-" itself and refuses a value that already carries it ("double-prefix", 422).
CODE_KIND = "code"  # chorus:code-kind-code
RDF_TYPE = "http://www.w3.org/1999/02/22-rdf-syntax-ns#type"
RDFS = "http://www.w3.org/2000/01/rdf-schema#"
LINE = re.compile(r'^<([^>]+)> <([^>]+)> (<([^>]+)>|"((?:[^"\\]|\\.)*)"(?:\^\^<[^>]+>|@[a-zA-Z-]+)?) \.\s*$')
OFF_DOMAIN = {"gaps", "status"}  # #5045: a gap is the card that closes it; status is read from pipeline events
NOT_WRITTEN = {"name", "ownedBy", "iri", "type", "created", "modified", "creator"}  # key, owner, type, stamps
KEPT = {"instancesGraph", "ownerSequence"}  # set by Chorus, not by the product: never nulled
# The door's PATCH writes these wrong today: dependsOn has no class, so it is stored as one
# string; definesVocabulary is linked by chorus kind + name, so a wine-diary: class comes back
# as a chorus: IRI. Neither is written, set or nulled, until the door fix lands (Wren 12-11
# 20:25: split off #5117, since a full read of athena-make's 9,837-line lib.rs is Jeff's call).
WAITS_FOR_DOOR = {"dependsOn", "definesVocabulary"}


def unescape(s):
    return json.loads('"%s"' % s)


def field_name(pred):
    if pred.startswith(NS):
        return pred[len(NS):]
    if pred.startswith(RDFS):
        return pred[len(RDFS):]
    return None


def load(product, out):
    rows = json.load(open(os.path.join(out, "products.json")))["data"]
    triples = []
    for ln in open(os.path.join(out, "all.nt")):
        m = LINE.match(ln)
        if m:
            s, p, _, iri, lit = m.groups()
            triples.append((s, p, ("iri", iri) if iri is not None else ("lit", unescape(lit))))
    listed = set()
    for r in rows:
        if r.get("name") == product:
            hd = r.get("hasDomain") or []
            listed = {re.sub(r"^.*[#/]", "", str(x)) for x in (hd if isinstance(hd, list) else [hd]) if x}
    return triples, listed


def check(product, triples, listed):
    domains = sorted({s for s, p, o in triples if p == RDF_TYPE and o == ("iri", NS + "Domain")})
    bad, owners = [], {}
    for s in domains:
        name = s[len(NS):] if s.startswith(NS) else s
        if name not in listed:
            bad.append("%s is not a domain of %s" % (name, product))
            continue
        own = [o for t, p, o in triples if t == s and p == NS + "ownedBy"]
        if len(own) != 1 or own[0][0] != "iri" or not own[0][1].startswith(NS + "principal-"):
            bad.append("%s has no single owner (ownedBy)" % name)
            continue
        owners.setdefault(own[0][1][len(NS + "principal-"):], []).append(s)
    return bad, owners


def owned_fields(domains, triples):
    """The fields this product's ttl uses on any of its Domain rows: the product owns these,
    and only these are nulled when a row leaves one out. A field Chorus sets on the row
    (gapCard, inLayer, foldNote...) is never touched (Silas 12-11 20:31)."""
    return {f for t, p, o in triples if t in domains and p != RDF_TYPE for f in [field_name(p)] if f}


def row_fields(s, triples, served, owned):
    vals, skipped = {}, []
    for t, p, o in triples:
        if t != s or p == RDF_TYPE:
            continue
        f = field_name(p)
        if f is None or f in NOT_WRITTEN:
            continue
        if f in OFF_DOMAIN:
            skipped.append("%s (off Domain since #5045)" % f)
            continue
        if f in WAITS_FOR_DOOR:
            skipped.append("%s (waits for the door fix: it would be written wrong)" % f)
            continue
        if f not in served:
            skipped.append("%s (the door does not serve it)" % f)
            continue
        if o[0] == "iri" and not o[1].startswith(NS):
            # the door links an edge by chorus kind + name, so a foreign IRI would come back
            # as a chorus: one: skipped, whatever the field, until the door fix lands
            skipped.append("%s %s (an IRI outside chorus: waits for the door fix)" % (f, o[1]))
            continue
        vals.setdefault(f, []).append(o[1])
    fields = {f: (v if len(v) > 1 else v[0]) for f, v in sorted(vals.items())}
    held = {x.split(" ")[0] for x in skipped}
    for f in sorted((owned & served) - set(fields) - held - NOT_WRITTEN - KEPT - OFF_DOMAIN - WAITS_FOR_DOOR):
        fields[f] = None
    return fields, sorted(set(skipped))


ADR_FILE = re.compile(r"^[0-9]{4}-[a-z0-9-]+\.md$")
DOMAIN_LINE = re.compile(r"^\s*(?:#|//|\*|<!--)?\s*@domain:\s*(.*?)\s*(?:-->)?\s*$", re.I)  # md, code, or an HTML comment


def product_facts(product, rows):
    """The Product row's domains, owner and repository (repository-<name>), or refuse."""
    listed, owner, repo = set(), "", ""
    for r in rows:
        if r.get("name") == product:
            hd = r.get("hasDomain") or []
            listed = {re.sub(r"^.*[#/]", "", str(x)) for x in (hd if isinstance(hd, list) else [hd]) if x}
            owner = re.sub(r"^.*[#/:]", "", str(r.get("ownedBy") or "")).removeprefix("principal-")
            repo = re.sub(r"^.*[#/:]", "", str(r.get("inRepository") or ""))
    if not re.fullmatch(r"repository-[a-z0-9][a-z0-9-]*", repo):
        raise ValueError("%s names no repository (inRepository), so its rows cannot say which repo they are from" % product)
    return listed, owner, repo


def repo_edge(repo):
    """The inRepository value a create takes: the repository's name without the prefix the
    door's mint adds (repository-wine-diary -> wine-diary). #5118. A name without that prefix is
    refused by name, never chopped (Wren 17:08)."""
    if not repo.startswith("repository-") or repo == "repository-":
        raise ValueError("%r is not a repository-<name> row name, so its inRepository cannot be written" % repo)
    return repo[len("repository-"):]


def declared_domains(text, listed):
    """EVERY domain the first @domain line names ('@domain: a b' gives both): the product's
    own, and the rest (named by the caller, never written)."""
    named, outside = [], []
    for ln in text[:4000].splitlines():
        m = DOMAIN_LINE.match(ln)
        if m:
            for d in re.split(r"[\s,]+", m.group(1).strip()):
                d = d.strip().lower()
                if d and re.fullmatch(r"[a-z0-9][a-z0-9-]*", d):
                    (named if d in listed else outside).append(d)
            break
    return named, outside


PAGE_FILE = re.compile(r"^[a-z0-9][a-z0-9-]*\.html$")


def page_rows(product, root, rows):
    """#5117 AC2 (UI Pages) — one Page row per <root>/web/*.html, id <product>-page-<stem>,
    route from the path, hasDomain every domain its @domain line names. A page naming a domain
    outside the product is REFUSED by name, nothing written for it (Silas 12-11 20:42). A page
    with no @domain line is written with no domain, never guessed."""
    listed, owner, repo = product_facts(product, rows)
    web = os.path.join(root, "web")
    out, refused = [], []
    for f in sorted(os.listdir(web)) if os.path.isdir(web) else []:
        if not PAGE_FILE.match(f):
            continue
        text = open(os.path.join(web, f), encoding="utf-8").read()
        named, outside = declared_domains(text, listed)
        if outside:
            refused.append("web/%s names %s, not a domain of %s" % (f, ", ".join(outside), product))
            continue
        m = re.search(r"<title>([^<]+)</title>", text)
        fields = {"label": m.group(1).strip() if m else f, "filePath": "web/" + f,
                  "route": "/" if f == "index.html" else "/" + f, "pageType": "page",
                  "hasKind": CODE_KIND, "inRepository": repo_edge(repo),
                  "hasDomain": (named if len(named) > 1 else named[0]) if named else None}
        out.append({"id": "%s-page-%s" % (product, f[:-5]), "fields": fields, "skipped": []})
    return owner, repo, out, refused


SLUG = re.compile(r"[^a-z0-9]+")
METHODS = ("get", "put", "post", "delete", "patch", "head", "options")


def endpoint_rows(product, root, rows, triples):
    """#5117 AC3 (API Contract) — one Endpoint row per path x method in <root>/api/surfaces/
    <Class>.openapi.json, hasDomain the product domain whose ttl definesVocabulary names that
    class (the graph does not hold it yet: the door card). The id is <product>-ep-<method>-<path
    slug>, stable when the file is reordered (Silas 12-11 21:28). A surface whose class no product
    domain defines is REFUSED by name, nothing written for it."""
    listed, owner, repo = product_facts(product, rows)
    by_class = {}
    for s, p, o in triples:
        if p == NS + "definesVocabulary" and o[0] == "iri" and s.startswith(NS):
            d = s[len(NS):]
            if d in listed:
                by_class.setdefault(re.sub(r"^.*[#/]", "", o[1]), d)
    surfaces = os.path.join(root, "api", "surfaces")
    out, refused, seen = [], [], {}
    for f in sorted(os.listdir(surfaces)) if os.path.isdir(surfaces) else []:
        if not f.endswith(".openapi.json"):
            continue
        cls = f[: -len(".openapi.json")]
        dom = by_class.get(cls)
        if not dom:
            refused.append("api/surfaces/%s: class %s is in no %s domain" % (f, cls, product))
            continue
        doc = json.load(open(os.path.join(surfaces, f), encoding="utf-8"))
        for path, ops in sorted((doc.get("paths") or {}).items()):
            for m in sorted(k for k in (ops or {}) if k in METHODS):
                eid = "%s-ep-%s-%s" % (product, m, SLUG.sub("-", path.lower()).strip("-"))
                if eid in seen:
                    # two paths that slug alike, in one surface or two: name both, never guess
                    refused.append("%s %s (api/surfaces/%s): its id %s is taken by %s" % (m.upper(), path, f, eid, seen[eid]))
                    continue
                seen[eid] = "%s %s in api/surfaces/%s" % (m.upper(), path, f)
                out.append({"id": eid, "skipped": [], "fields": {
                    "label": "%s %s" % (m.upper(), path), "filePath": "api/surfaces/" + f,
                    "routePath": path, "httpMethod": m.upper(), "hasKind": CODE_KIND,
                    "inRepository": repo_edge(repo), "hasDomain": dom}})
    return owner, repo, out, refused


def adr_rows(product, root, rows):
    """#5117 AC2 — one ADR row per <root>/docs/adr/NNNN-*.md, id <product>-<stem> (never
    colliding with Chorus's adr-NNN), label its first heading, hasDomain EVERY domain its
    @domain line names ('@domain: a b' gives both). A named domain the Product does not
    list is skipped by name, never written."""
    listed, owner, repo = product_facts(product, rows)
    adr = os.path.join(root, "docs", "adr")
    out = []
    for f in sorted(os.listdir(adr)) if os.path.isdir(adr) else []:
        if not ADR_FILE.match(f):
            continue
        text = open(os.path.join(adr, f), encoding="utf-8").read()
        title = next((ln[2:].strip() for ln in text.splitlines() if ln.startswith("# ")), f[:-3])
        named, outside = declared_domains(text, listed)
        skipped = ["hasDomain %s (not a domain of %s)" % (d, product) for d in outside]
        fields = {"label": title, "filePath": "docs/adr/" + f, "inRepository": repo_edge(repo),
                  "hasDomain": (named if len(named) > 1 else named[0]) if named else None}
        out.append({"id": "%s-%s" % (product, f[:-3]), "fields": fields, "skipped": sorted(set(skipped))})
    return owner, repo, out


def main():
    mode, product, out = sys.argv[1], sys.argv[2], sys.argv[3]
    if mode in ("endpoints", "pages"):
        # <mode> <product> <dir> <root>: <dir>/products.json (and all.nt for endpoints); the owner and
        # repo, then one JSON line per row; any refusal exits 4 and nothing is written
        root = sys.argv[4]
        try:
            rows = json.load(open(os.path.join(out, "products.json")))["data"]
            if mode == "pages":
                owner, repo, found, refused = page_rows(product, root, rows)
            else:
                # no surfaces: nothing to map, and a product with no ttl is not refused for it
                has = os.path.isdir(os.path.join(root, "api", "surfaces"))
                owner, repo, found, refused = endpoint_rows(product, root, rows, load(product, out)[0] if has else [])
        except Exception as e:
            print("unreadable: %s" % e)
            return 2
        if refused:
            print("; ".join(refused))
            return 4
        print("%s\t%s" % (owner, repo))
        for a in found:
            print(json.dumps(a, sort_keys=True))
        return 0
    if mode == "adrs":
        # adrs <product> <dir> <root>: <dir>/products.json; prints the owner, then one JSON line per ADR
        try:
            owner, repo, adrs = adr_rows(product, sys.argv[4], json.load(open(os.path.join(out, "products.json")))["data"])
        except Exception as e:
            print("unreadable: %s" % e)
            return 2
        print("%s\t%s" % (owner, repo))  # the product's owner and its repository, e.g. repository-wine-diary
        for a in adrs:
            print(json.dumps(a, sort_keys=True))
        return 0
    try:
        triples, listed = load(product, out)
        served = set()
        if mode == "rows":
            owner = sys.argv[4]
            served = set(json.load(open(sys.argv[5])))
    except Exception as e:
        print("unreadable: %s" % e)
        return 2
    bad, owners = check(product, triples, listed)
    if bad:
        print("; ".join(bad))
        return 4
    if mode == "check":
        for o, subs in sorted(owners.items()):
            print("%s\t%d" % (o, len(subs)))
        return 0
    owned = owned_fields({s for subs in owners.values() for s in subs}, triples)
    for s in owners.get(owner, []):
        fields, skipped = row_fields(s, triples, served, owned)
        print(json.dumps({"id": s[len(NS):], "fields": fields, "skipped": skipped}, sort_keys=True))
    return 0


if __name__ == "__main__":
    sys.exit(main())
