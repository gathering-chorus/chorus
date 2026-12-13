/**
 * GET /api/chorus/domain/:name/releases — a domain's Deployment rows, newest first (#5102).
 *
 * #5102 — rewritten off git log. A release is a Deployment row (/v1/cicd/deployments), and a row
 * belongs to a domain THROUGH its unit's UnitDomainMapping (unitdomain-<deployedUnit>, hasDomain),
 * never through git log or card tags. So the fold lists exactly the deploys of the units mapped to
 * this domain, with their card and commit, newest first.
 *
 * Dependencies injected (server wires domainFacetDeps: { owl, envelope, sparql }):
 *   owl      — (path) => Promise<{ data: Row[] }>, one read through the model door (athena-make)
 *   envelope — (queryName, data, duration, extra) => wrapped body
 *   now      — () => number
 *
 * Behavior:
 *   - Resolve the domain name (primary + aliases) via the shared resolver.
 *   - Read UnitDomainMapping rows; a unit belongs to this domain iff its hasDomain (string OR
 *     array) intersects the resolved terms. Units are derived ONLY from these mappings.
 *   - For each mapped unit, read its Deployment rows (?deployedUnit=<unit>); merge, newest first.
 *   - A Deployment row whose unit has no UnitDomainMapping, or a mapping without this domain, never
 *     appears (the NEGATIVE PROOF): unmapped units are never queried, wrong-domain units excluded.
 *   - Any throw → empty envelope, original domain name preserved.
 */
import type { FetchResult } from './codebase-topology';
import { resolveDomainIdentity } from './domain-identity';

type Envelope = (queryName: string, data: unknown, durationMs: number, extra?: Record<string, unknown>) => unknown;
type OwlRead = (path: string) => Promise<unknown>;

export interface ChorusDomainReleasesDeps {
  owl: OwlRead;
  envelope: Envelope;
  now?: () => number;
}

interface UnitDomainRow {
  name?: string;
  hasDomain?: string | string[];
}

interface DeploymentRow {
  name?: string;
  deployedUnit?: string;
  cardId?: string;
  deployedCommit?: string;
  deployedAt?: string;
}

export interface ReleaseEntry {
  name: string;
  cardId: string;
  commit: string;
  deployedUnit: string;
  deployedAt: string;
}

/** Read the `data` array from a model-door envelope; [] when the shape is anything else. */
function rows<T>(body: unknown): T[] {
  if (body && typeof body === 'object') {
    const data = (body as { data?: unknown }).data;
    if (Array.isArray(data)) return data as T[];
  }
  return [];
}

/** hasDomain is a single string or a list; normalise to a list. */
function domainsOf(row: UnitDomainRow): string[] {
  const h = row.hasDomain;
  if (Array.isArray(h)) return h.filter((d): d is string => typeof d === 'string');
  if (typeof h === 'string' && h) return [h];
  return [];
}

/** unit name from a mapping row named `unitdomain-<unit>` (or the bare name as a fallback). */
function unitOf(row: UnitDomainRow): string {
  const n = row.name ?? '';
  return n.startsWith('unitdomain-') ? n.slice('unitdomain-'.length) : n;
}

/** The units mapped to any of `searchTerms` (pure, so the join is unit-testable). */
export function unitsForDomain(mappings: UnitDomainRow[], searchTerms: string[]): string[] {
  const out: string[] = [];
  for (const m of mappings) {
    const unit = unitOf(m);
    if (!unit) continue;
    if (domainsOf(m).some((d) => searchTerms.includes(d)) && !out.includes(unit)) {
      out.push(unit);
    }
  }
  return out;
}

export async function fetchChorusDomainReleases(
  deps: ChorusDomainReleasesDeps,
  name: string,
): Promise<FetchResult> {
  const now = deps.now ?? Date.now;
  const start = now();
  const identity = resolveDomainIdentity(name);
  const searchTerms = [identity.primary, ...identity.aliases];

  try {
    const mappings = rows<UnitDomainRow>(await deps.owl('/v1/infrastructure/unitdomainmappings?limit=500'));
    const units = unitsForDomain(mappings, searchTerms);

    const releases: ReleaseEntry[] = [];
    for (const unit of units) {
      const unitRows = rows<DeploymentRow>(
        await deps.owl(`/v1/cicd/deployments?deployedUnit=${encodeURIComponent(unit)}`),
      );
      for (const d of unitRows) {
        // the row's own unit is authoritative; skip a row the filter returned that is not this unit
        if ((d.deployedUnit ?? unit) !== unit) continue;
        releases.push({
          name: d.name ?? '',
          cardId: String(d.cardId ?? ''),
          commit: String(d.deployedCommit ?? '').slice(0, 8),
          deployedUnit: unit,
          deployedAt: d.deployedAt ?? '',
        });
      }
    }
    releases.sort((a, b) => (a.deployedAt < b.deployedAt ? 1 : a.deployedAt > b.deployedAt ? -1 : 0));

    return {
      status: 200,
      body: deps.envelope(
        'domain-releases',
        { domain: name, releases },
        now() - start,
        { count: releases.length, units: units.length },
      ),
    };
  } catch {
    return {
      status: 200,
      body: deps.envelope(
        'domain-releases',
        { domain: name, releases: [] },
        now() - start,
        { count: 0, units: 0 },
      ),
    };
  }
}
