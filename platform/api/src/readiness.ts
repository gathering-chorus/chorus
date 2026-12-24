/**
 * #5132 — the readiness reply for GET /api/chorus/ready.
 *
 * Liveness (/api/chorus/health, /health) answers 200 the moment the process is up — that is what
 * deep-health, perf-baseline and the monitors read, and it must never gate on work. READINESS is
 * a different question: is the server ready to SERVE the ops-view / policy-link checks without the
 * cold ~49s policy-validate lint computing inside the request? It is 503 "warming" until the boot
 * warm has filled the policy-counts caches, then 200 "ready". env_up smokes THIS route (its demo
 * chorus-api smoke_path), so the env blocks until the lint is hot; a liveness monitor keeps reading
 * /health and never sees the warming window.
 *
 * Pure so the gate is unit-tested without booting the server: it only READS the warm flag — it
 * never triggers the compute.
 */
export interface ReadinessReply {
  status: number;
  body: { status: 'ready' | 'warming'; uptime: number; timestamp: string };
}

export function readinessReply(warmReady: boolean, uptime: number, timestamp: string): ReadinessReply {
  return warmReady
    ? { status: 200, body: { status: 'ready', uptime, timestamp } }
    : { status: 503, body: { status: 'warming', uptime, timestamp } };
}
