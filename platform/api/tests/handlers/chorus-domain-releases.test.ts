// @test-type: unit — stubbed dependencies; no live service.
// @domain: domains — placed by chorus-crawl's domain rules (#4538)
/**
 * chorus-domain-releases handler — unit tests (#5102).
 * A release is a Deployment row that belongs to the domain THROUGH its unit's UnitDomainMapping
 * (unitdomain-<unit>, hasDomain), never git log or card tags. Newest first.
 */
import {
  fetchChorusDomainReleases,
  unitsForDomain,
  type ChorusDomainReleasesDeps,
} from '../../src/handlers/chorus-domain-releases';

const envelope = (queryName: string, data: unknown, _d: number, extra?: Record<string, unknown>) => ({
  _meta: { query_name: queryName, ...extra },
  data,
});

interface Mapping {
  name: string;
  hasDomain: string | string[];
}
interface Deployment {
  name?: string;
  deployedUnit: string;
  cardId: string;
  deployedCommit: string;
  deployedAt: string;
}

/** a model-door read that serves UnitDomainMapping rows and per-unit Deployment rows */
function owlFrom(mappings: Mapping[], deployments: Deployment[]): ChorusDomainReleasesDeps['owl'] {
  return async (path: string) => {
    if (path.includes('unitdomainmappings')) return { data: mappings };
    const m = path.match(/deployedUnit=([^&]+)/);
    const unit = m ? decodeURIComponent(m[1]) : '';
    return { data: deployments.filter((d) => d.deployedUnit === unit) };
  };
}

function releasesDeps(owl: ChorusDomainReleasesDeps['owl']): ChorusDomainReleasesDeps {
  return { owl, envelope, now: () => 1_000_000 };
}

type ReleasesBody = {
  _meta: { query_name: string; count: number; units: number };
  data: { domain: string; releases: Array<{ cardId: string; commit: string; deployedUnit: string; timestamp: string }> };
};

describe('fetchChorusDomainReleases (#5102 — Deployment rows via unitdomain)', () => {
  test('a domain fold lists its units deploys, newest first, with card + commit', async () => {
    const mappings: Mapping[] = [{ name: 'unitdomain-photos-api', hasDomain: ['photos', 'music'] }];
    const deployments: Deployment[] = [
      { name: 'dep-10-photos-api-1', deployedUnit: 'photos-api', cardId: '10', deployedCommit: 'aaaaaaaa1111', deployedAt: '2026-12-01T00:00:00Z' },
      { name: 'dep-20-photos-api-2', deployedUnit: 'photos-api', cardId: '20', deployedCommit: 'bbbbbbbb2222', deployedAt: '2026-12-10T00:00:00Z' },
    ];
    const body = (await fetchChorusDomainReleases(releasesDeps(owlFrom(mappings, deployments)), 'photos')).body as ReleasesBody;
    expect(body._meta.count).toBe(2);
    expect(body._meta.units).toBe(1);
    expect(body.data.releases.map((r) => r.cardId)).toEqual(['20', '10']); // newest first
    expect(body.data.releases[0].commit).toBe('bbbbbbbb'); // short commit
    expect(body.data.releases[0].deployedUnit).toBe('photos-api');
    // #5132: the OUTPUT field is `timestamp`, sourced from the Deployment's `deployedAt`. The page
    // and the readable-5034 spec read `timestamp`; emitting `deployedAt` draws an empty release time.
    expect(body.data.releases[0].timestamp).toBe('2026-12-10T00:00:00Z');
  });

  test('hasDomain as a single string also maps', async () => {
    const mappings: Mapping[] = [{ name: 'unitdomain-solo', hasDomain: 'photos' }];
    const deployments: Deployment[] = [
      { deployedUnit: 'solo', cardId: '7', deployedCommit: 'cccccccc', deployedAt: '2026-12-05T00:00:00Z' },
    ];
    const body = (await fetchChorusDomainReleases(releasesDeps(owlFrom(mappings, deployments)), 'photos')).body as ReleasesBody;
    expect(body.data.releases.map((r) => r.cardId)).toEqual(['7']);
  });

  test('NEGATIVE PROOF: a Deployment row whose unit has NO unitdomain mapping never appears', async () => {
    // 'photos-api' is mapped; 'orphan-unit' is not. Both have a live deploy. Query photos.
    const mappings: Mapping[] = [{ name: 'unitdomain-photos-api', hasDomain: ['photos'] }];
    const deployments: Deployment[] = [
      { deployedUnit: 'photos-api', cardId: '10', deployedCommit: 'aaaaaaaa', deployedAt: '2026-12-01T00:00:00Z' },
      { deployedUnit: 'orphan-unit', cardId: '99', deployedCommit: 'dddddddd', deployedAt: '2026-12-11T00:00:00Z' },
    ];
    const body = (await fetchChorusDomainReleases(releasesDeps(owlFrom(mappings, deployments)), 'photos')).body as ReleasesBody;
    const cards = body.data.releases.map((r) => r.cardId);
    expect(cards).toContain('10');
    expect(cards).not.toContain('99'); // unmapped unit excluded (units derived from mappings, not deploys)
  });

  test('NEGATIVE PROOF: a unitdomain mapping WITHOUT this domain is excluded', async () => {
    // 'music-api' maps only to music; its deploy must not show on the photos fold even though a
    // row exists. If unitsForDomain stopped filtering, this row would appear -> red.
    const mappings: Mapping[] = [
      { name: 'unitdomain-photos-api', hasDomain: ['photos'] },
      { name: 'unitdomain-music-api', hasDomain: ['music'] },
    ];
    const deployments: Deployment[] = [
      { deployedUnit: 'photos-api', cardId: '10', deployedCommit: 'aaaaaaaa', deployedAt: '2026-12-01T00:00:00Z' },
      { deployedUnit: 'music-api', cardId: '55', deployedCommit: 'eeeeeeee', deployedAt: '2026-12-09T00:00:00Z' },
    ];
    const body = (await fetchChorusDomainReleases(releasesDeps(owlFrom(mappings, deployments)), 'photos')).body as ReleasesBody;
    const cards = body.data.releases.map((r) => r.cardId);
    expect(cards).toEqual(['10']);
    expect(cards).not.toContain('55');
  });

  test('no mapping for the domain → empty fold', async () => {
    const mappings: Mapping[] = [{ name: 'unitdomain-music-api', hasDomain: ['music'] }];
    const body = (await fetchChorusDomainReleases(releasesDeps(owlFrom(mappings, [])), 'photos')).body as ReleasesBody;
    expect(body._meta.count).toBe(0);
    expect(body.data.releases).toEqual([]);
  });

  test('owl throw → empty envelope, domain name preserved', async () => {
    const owl: ChorusDomainReleasesDeps['owl'] = async () => {
      throw new Error('door down');
    };
    const body = (await fetchChorusDomainReleases(releasesDeps(owl), 'photos-domain')).body as ReleasesBody;
    expect(body._meta.count).toBe(0);
    expect(body.data.releases).toEqual([]);
    expect(body.data.domain).toBe('photos-domain');
  });

  test('envelope carries query_name "domain-releases"', async () => {
    const body = (await fetchChorusDomainReleases(releasesDeps(owlFrom([], [])), 'photos')).body as ReleasesBody;
    expect(body._meta.query_name).toBe('domain-releases');
  });
});

describe('unitsForDomain (the pure unit→domain join)', () => {
  const mappings = [
    { name: 'unitdomain-photos-api', hasDomain: ['photos', 'music'] },
    { name: 'unitdomain-music-only', hasDomain: 'music' },
    { name: 'bare-name-unit', hasDomain: ['photos'] }, // no unitdomain- prefix → unit is the bare name
  ];

  test('returns the units mapped to the domain, bare names included', () => {
    expect(unitsForDomain(mappings, ['photos'])).toEqual(['photos-api', 'bare-name-unit']);
  });

  test('NEGATIVE PROOF: a unit mapped only to another domain is not returned', () => {
    expect(unitsForDomain(mappings, ['photos'])).not.toContain('music-only');
    expect(unitsForDomain([], ['photos'])).toEqual([]);
  });
});
