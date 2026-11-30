/**
 * #4361 — where is a role? Its Presence row says.
 *
 * One answer, from the model: chorus-principal writes a Presence (pane, tty)
 * for each SessionRun it starts, and ends the run on logout or exit. A role is
 * reachable at the Presence of its live run (runEndedAt empty). The registry
 * files under ~/.chorus/sessions are no longer read for routing.
 *
 * The result reuses TypedResolution so transport routing (tmux / tty) stays in
 * planDelivery, unchanged.
 */
import type { SessionReg, TypedResolution } from './session-registry';

export interface PresenceRow { name: string; presenceOf?: string; pane?: string; tty?: string; checkedAt?: string; reachableOver?: string; reachability?: string }
export interface RunRow { name: string; runEndedAt?: string; startedAt?: string }

/** presenceOf names the run as the API stored it: "<kind>-<run name>"
 * ("session-run-wren-run-x" live). Match on the run name, whatever the prefix. */
function ofLiveRun(presenceOf: string, live: Set<string>): boolean {
  return liveRunOf(presenceOf, live) !== null;
}
function liveRunOf(presenceOf: string, live: Set<string>): string | null {
  for (const run of live) if (presenceOf === run || presenceOf.endsWith(`-${run}`)) return run;
  return null;
}
/** #4424 — reachableOver names a Channel; the store may keep the bare kind
 * ("agent") or the row name ("channel-agent"). */
function overAgent(p: PresenceRow): boolean {
  const over = p.reachableOver ?? '';
  return over === 'agent' || over.endsWith('-agent');
}

// #4362 — only a tmux pane id (%N) is a pane. A run logged in outside tmux
// stores "-", which tmux reads as "the current pane": every nudge typed into
// whoever was on screen.
const paneOf = (p: PresenceRow): string => (/^%\d+$/.test(p.pane ?? '') ? (p.pane as string) : '');

/** The role's Presences of live runs, the one delivery would use first: a live run
 *  with a real pane wins; then the newest. Shared by delivery and the roster (#4895). */
const isLiveRunOf = (r: RunRow, role: string): boolean => r.name.startsWith(`${role}-run-`) && !r.runEndedAt;
/** #4985 — the role has a live run (runEndedAt empty), whatever its Presence says. */
export function hasLiveRun(runs: RunRow[], role: string): boolean {
  return runs.some((r) => isLiveRunOf(r, role));
}
function liveCandidates(presences: PresenceRow[], runs: RunRow[], role: string): PresenceRow[] {
  const live = new Set(runs.filter((r) => isLiveRunOf(r, role)).map((r) => r.name));
  return presences
    .filter((p) => p.name.startsWith(`${role}-presence-`) && ofLiveRun(p.presenceOf ?? '', live))
    .sort((a, b) => Number(!!paneOf(b)) - Number(!!paneOf(a)) || (b.checkedAt ?? '').localeCompare(a.checkedAt ?? ''));
}

/** #4895 — what the room shows: the reachability the principal wrote on the Presence
 *  delivery would use ("reachable" only after a delivery landed there, "unreachable" the
 *  moment one failed for good), or "offline" when no live run has a Presence. */
export function reachabilityFromPresence(presences: PresenceRow[], runs: RunRow[], role: string): string {
  const live = liveCandidates(presences, runs, role);
  return live.length === 0 ? 'offline' : (live[0].reachability || 'unknown');
}

export function resolveFromPresence(presences: PresenceRow[], runs: RunRow[], role: string): TypedResolution {
  const mine = presences.filter((p) => p.name.startsWith(`${role}-presence-`));
  if (mine.length === 0) return { kind: 'unregistered' };
  const live = new Set(runs.filter((r) => r.name.startsWith(`${role}-run-`) && !r.runEndedAt).map((r) => r.name));
  const candidates = liveCandidates(presences, runs, role);
  if (candidates.length === 0) return { kind: 'dead' };
  // #4424 — a run on another model is reached through the agent supervisor,
  // addressed by the run's own name (the supervisor's session id).
  const agent = candidates.find(overAgent);
  if (agent && candidates.some((p) => !overAgent(p))) return { kind: 'ambiguous' };
  if (agent) {
    const run = liveRunOf(agent.presenceOf ?? '', live);
    if (run) return { kind: 'agent', run };
  }
  const current = candidates[0];
  const pane = paneOf(current);
  // No live run has a pane: typing by tty would land in whatever that terminal
  // runs now (on 2026-10-01, silas's only live run was a werk-demo on ttys007).
  if (!pane) return { kind: 'no-pane' };
  const session: SessionReg = { role, pid: 0, tty: current.tty ?? '', host: 'tmux', tmux: pane };
  return { kind: 'resolved', session };
}

/** Read both collections from athena-make. A failed read is its own answer
 * (never a fallback to the registry files): the caller reports it typed. */
/** #4361 — both ends of a delivery: the target's resolution, and the
 * sender's session (for the #3352 same-session rule). */
export async function resolveEnds(to: string, from?: string): Promise<{ toRes: TypedResolution | { kind: 'unread'; why: string }; sender: SessionReg | null }> {
  const toRes = await fetchPresenceResolution(to);
  const fromRes = from ? await fetchPresenceResolution(from) : null;
  return { toRes, sender: fromRes?.kind === 'resolved' ? fromRes.session : null };
}

export async function fetchPresenceResolution(role: string, base = process.env.ATHENA_MAKE_URL || 'http://localhost:3360'): Promise<TypedResolution | { kind: 'unread'; why: string }> {
  return (await fetchPresenceView(role, base)).resolution;
}

/** #4895 — one read of both collections answers where a role is and how reachable it is
 *  (/api/where serves both; AC2's check needs reachable, not only a resolved pane). */
export async function fetchPresenceView(role: string, base = process.env.ATHENA_MAKE_URL || 'http://localhost:3360'): Promise<{ resolution: TypedResolution | { kind: 'unread'; why: string }; reachability?: string }> {
  try {
    const get = async (p: string): Promise<unknown[]> => {
      const r = await fetch(`${base}/v1/identity/${p}?limit=5000`, { signal: AbortSignal.timeout(2000) });
      if (!r.ok) throw new Error(`${p} answered HTTP ${r.status}`);
      // #5055 — a 200 with no data list (the door's Discovery index, 2026-11-29) was not
      // read: it throws to "unread" so delivery retries, never "unregistered".
      const body = (await r.json()) as { data?: unknown } | null;
      if (!Array.isArray(body?.data)) throw new Error(`${p} answered HTTP ${r.status} without a data list`);
      return body.data;
    };
    const [presences, runs] = await Promise.all([get('presences'), get('sessionruns')]);
    return {
      resolution: resolveFromPresence(presences as PresenceRow[], runs as RunRow[], role),
      reachability: reachabilityFromPresence(presences as PresenceRow[], runs as RunRow[], role),
    };
  } catch (e) {
    return { resolution: { kind: 'unread', why: e instanceof Error ? e.message : String(e) } };
  }
}

// #4889 — the #4362 fallback (reading a pane from the role's tmux session) is retired:
// a role is reached at its one live registration or not at all (Jeff 07:48).
