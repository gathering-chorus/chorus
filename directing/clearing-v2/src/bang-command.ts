// @domain: messages
// #4720 — Run leading `! <command>` or `@<role> ! <command>` from Clearing v2 in Jeff's shell
// (the clearing-v2 process runs as jeffbridwell; role sessions run as chorus-<role>).
// Security boundary:
//   - Triggered ONLY on live HTTP POST /api/send, NEVER on Buzz relay replay.
//   - Requires BOTH exact Jeff WebID from verified session cookie AND verified Nostr Schnorr
//     signature from `jeff`'s registered pubkey, on a fresh non-replayed event.
//   - Replay IDs persist across restarts; bounded timeout + UTF-8-safe output cap + redaction.
import { spawn } from 'child_process';
import fs from 'fs';
import os from 'os';
import path from 'path';

export interface BangCommand {
  role: string;
  command: string;
}

export interface BangExecOptions {
  role: string;
  cwd?: string;
  timeoutMs?: number;
  maxOutputBytes?: number;
}

export interface BangExecResult {
  stdout: string;
  stderr: string;
  exitCode: number;
  timedOut: boolean;
}

export interface BangSpineEvent {
  who: string;
  role: string;
  command: string;
  exitCode: number;
}

export type BangRunner = (command: string, opts: BangExecOptions) => Promise<BangExecResult>;
export type BangSpineEmitter = (ev: BangSpineEvent) => void;

export const DEFAULT_JEFF_WEBID = 'https://id.lightlifeurbangardens.com/jeff/profile/card#me';
export const DEFAULT_BANG_TIMEOUT_MS = 60_000;
export const DEFAULT_BANG_MAX_OUTPUT_BYTES = 16_384;
export const BANG_FRESHNESS_SECS = 120;
export const DEFAULT_BANG_SEEN_FILE = path.join(os.homedir(), '.chorus', 'clearing-v2-bang-seen.json');

const SECRET_PATTERNS: Array<[RegExp, string]> = [
  [/\bAKIA[0-9A-Z]{16}\b/g, '[REDACTED_AWS_KEY]'],
  [/\bsk-ant-[A-Za-z0-9_-]{10,}\b/g, '[REDACTED_ANTHROPIC_KEY]'],
  [/\bgh[pousr]_[A-Za-z0-9_]{20,}\b/g, '[REDACTED_GH_TOKEN]'],
  [/\bnsec1[0-9a-z]{20,}\b/g, '[REDACTED_NSEC]'],
  [/\bBearer\s+[A-Za-z0-9._-]{20,}\b/g, 'Bearer [REDACTED_TOKEN]'],
];

const SENSITIVE_ENV_KEY = /^(SHARE_STATE_FILE|PULSE_SECRET|BUZZ_SIGNER_|CHORUS_SESSION_TOKEN)/i;

/** Redact well-known credential shapes before publishing command text or output to room/Buzz/spine. */
export function redactSecrets(text: string): string {
  let out = text;
  for (const [re, replacement] of SECRET_PATTERNS) {
    out = out.replace(re, replacement);
  }
  return out;
}

/**
 * Parse a leading `! <command>` or `@<role> ! <command>` (whitespace required after `!`
 * so emphatic chat like `!!!` or `!important` is never mistaken for a shell command).
 */
export function parseBangCommand(text: string, knownRoles: Iterable<string>): BangCommand | null {
  if (!text) return null;
  const trimmed = text.trim();
  if (!trimmed) return null;

  const direct = trimmed.match(/^!\s+(\S[\s\S]*)$/);
  if (direct) {
    return { role: 'jeff', command: direct[1].trim() };
  }

  const targeted = trimmed.match(/^@([a-z0-9-]+)\s+!\s+(\S[\s\S]*)$/i);
  if (targeted) {
    const role = targeted[1].toLowerCase();
    const known = new Set(Array.from(knownRoles, (r) => r.toLowerCase()));
    if (role !== 'jeff' && known.has(role)) {
      return { role, command: targeted[2].trim() };
    }
  }

  return null;
}

/** File-backed anti-replay set for `!` command event IDs so restarts inside the freshness window cannot replay. */
export class BangReplayGuard {
  private entries = new Map<string, number>();

  constructor(private readonly filePath?: string) {
    if (this.filePath) this.load();
  }

  has(eventId: string): boolean {
    return this.entries.has(eventId);
  }

  record(eventId: string, nowSec: number): void {
    this.entries.set(eventId, nowSec);
    this.prune(nowSec);
    if (this.filePath) this.save();
  }

  private prune(nowSec: number): void {
    const cutoff = nowSec - BANG_FRESHNESS_SECS * 2;
    for (const [id, ts] of this.entries) {
      if (ts < cutoff) this.entries.delete(id);
    }
    while (this.entries.size > 1000) {
      const oldest = this.entries.keys().next().value;
      if (!oldest) break;
      this.entries.delete(oldest);
    }
  }

  private load(): void {
    if (!this.filePath) return;
    try {
      // eslint-disable-next-line security/detect-non-literal-fs-filename -- fixed operator state file or test temp path
      if (!fs.existsSync(this.filePath)) return;
      // eslint-disable-next-line security/detect-non-literal-fs-filename -- fixed operator state file or test temp path
      const raw = JSON.parse(fs.readFileSync(this.filePath, 'utf8')) as Record<string, unknown>;
      for (const [k, v] of Object.entries(raw)) {
        if (typeof v === 'number' && Number.isFinite(v)) this.entries.set(k, v);
      }
    } catch (err) {
      console.error(`[clearing-v2] failed to load bang replay guard: ${(err as Error).message}`);
    }
  }

  private save(): void {
    if (!this.filePath) return;
    const tmp = `${this.filePath}.tmp.${process.pid}`;
    try {
      // eslint-disable-next-line security/detect-non-literal-fs-filename -- fixed operator state dir
      fs.mkdirSync(path.dirname(this.filePath), { recursive: true });
      // eslint-disable-next-line security/detect-non-literal-fs-filename -- atomic temp file beside operator state file
      fs.writeFileSync(tmp, JSON.stringify(Object.fromEntries(this.entries)), { mode: 0o600 });
      // eslint-disable-next-line security/detect-non-literal-fs-filename -- atomic rename to operator state file
      fs.renameSync(tmp, this.filePath);
    } catch (err) {
      console.error(`[clearing-v2] failed to persist bang replay guard: ${(err as Error).message}`);
    }
  }
}

export interface BangAuthInput {
  sessionWebId: string | null;
  expectedJeffWebId?: string;
  eventRole: string | null;
  eventId: string;
  createdAt: number;
  nowSec: number;
  replayGuard: Pick<BangReplayGuard, 'has'>;
}

export type BangAuthVerdict =
  | { ok: true }
  | { ok: false; status: number; error: string; detail: string };

/**
 * Enforce exact Jeff WebID (from verified cookie), verified Nostr identity `jeff`,
 * replay guard, and timestamp freshness for `!` commands.
 */
export function authorizeBang(input: BangAuthInput): BangAuthVerdict {
  const wantWebId = input.expectedJeffWebId || process.env.CLEARING_JEFF_WEBID || DEFAULT_JEFF_WEBID;
  if (!input.sessionWebId || !input.eventRole) {
    return { ok: false, status: 401, error: 'not-signed-in', detail: 'Sign in as Jeff to run ! commands.' };
  }
  if (input.sessionWebId !== wantWebId || input.eventRole !== 'jeff') {
    return {
      ok: false,
      status: 403,
      error: 'bang-forbidden',
      detail: 'Only Jeff\'s signed-in identity can run ! commands.',
    };
  }
  if (input.replayGuard.has(input.eventId)) {
    return { ok: false, status: 409, error: 'bang-replay', detail: 'This ! command event was already executed.' };
  }
  if (!Number.isFinite(input.createdAt) || Math.abs(input.nowSec - input.createdAt) > BANG_FRESHNESS_SECS) {
    return {
      ok: false,
      status: 403,
      error: 'bang-stale',
      detail: `Refused stale or clock-skewed ! command (must be within ${BANG_FRESHNESS_SECS}s of server time).`,
    };
  }
  return { ok: true };
}

/** Resolve working directory for a `!` command. */
export function resolveBangCwd(role: string, explicitCwd?: string): string {
  if (explicitCwd) return explicitCwd;
  const chorusHome = process.env.CHORUS_HOME || path.resolve(__dirname, '../../..');
  if (role && role !== 'jeff' && /^[a-z0-9-]+$/.test(role)) {
    const roleDir = path.join(chorusHome, 'roles', role);
    // eslint-disable-next-line security/detect-non-literal-fs-filename -- role validated against /^[a-z0-9-]+$/ under fixed CHORUS_HOME/roles
    if (fs.existsSync(roleDir)) return roleDir;
  }
  // eslint-disable-next-line security/detect-non-literal-fs-filename -- operator CHORUS_HOME path
  return fs.existsSync(chorusHome) ? chorusHome : process.cwd();
}

function utf8LeadLength(lead: number): number {
  if (lead >= 0xf0) return 4;
  if (lead >= 0xe0) return 3;
  if (lead >= 0xc0) return 2;
  return 1;
}

/** Decode a byte-capped buffer to UTF-8 without corrupting a multi-byte character split at the end. */
export function decodeUtf8Safe(buf: Buffer): string {
  let end = buf.length;
  let cont = 0;
  while (end > 0 && cont < 4 && (buf[end - 1] & 0xc0) === 0x80) {
    end--;
    cont++;
  }
  if (end === 0) return buf.toString('utf8');
  const needed = utf8LeadLength(buf[end - 1]);
  const safeEnd = needed > 1 && cont + 1 < needed ? end - 1 : buf.length;
  return buf.subarray(0, safeEnd).toString('utf8');
}

function buildChildEnv(): NodeJS.ProcessEnv {
  const extraPath = `/usr/local/bin:/opt/homebrew/bin:${path.join(os.homedir(), '.chorus', 'bin')}`;
  const filtered = Object.entries(process.env).filter(
    (entry): entry is [string, string] => entry[1] !== undefined && !SENSITIVE_ENV_KEY.test(entry[0]),
  );
  const env: NodeJS.ProcessEnv = Object.fromEntries(filtered);
  env.PATH = env.PATH ? `${env.PATH}:${extraPath}` : extraPath;
  return env;
}

function killProcessTree(child: ReturnType<typeof spawn>, sig: NodeJS.Signals): void {
  if (!child.pid) return;
  try {
    process.kill(-child.pid, sig);
  } catch (groupErr) {
    if ((groupErr as NodeJS.ErrnoException).code === 'ESRCH') return;
    try {
      child.kill(sig);
    } catch (childErr) {
      if ((childErr as NodeJS.ErrnoException).code !== 'ESRCH') {
        console.error(`[clearing-v2] failed to signal bang child ${child.pid}:`, childErr);
      }
    }
  }
}

/**
 * Execute a shell command in Jeff's account with bounded timeout, UTF-8-safe output cap,
 * and post-exit stream drain so a backgrounded grandchild holding FDs never hangs the call.
 */
export function runShellCommand(
  command: string,
  opts: Partial<BangExecOptions> = {},
): Promise<BangExecResult> {
  const timeoutMs = opts.timeoutMs ?? (parseInt(process.env.CLEARING_BANG_TIMEOUT_MS || '', 10) || DEFAULT_BANG_TIMEOUT_MS);
  const maxBytes = opts.maxOutputBytes ?? DEFAULT_BANG_MAX_OUTPUT_BYTES;
  const cwd = resolveBangCwd(opts.role || 'jeff', opts.cwd);

  return new Promise((resolve) => {
    const child = spawn('/bin/bash', ['-lc', command], {
      cwd,
      env: buildChildEnv(),
      detached: true,
      stdio: ['ignore', 'pipe', 'pipe'],
    });

    const stdoutChunks: Buffer[] = [];
    const stderrChunks: Buffer[] = [];
    let totalBytes = 0;
    let truncated = false;
    let timedOut = false;
    let settled = false;
    let exitDrainTimer: ReturnType<typeof setTimeout> | undefined;

    const append = (chunk: Buffer, target: Buffer[]) => {
      if (truncated) return;
      const remaining = maxBytes - totalBytes;
      if (remaining <= 0) { truncated = true; return; }
      const slice = chunk.length > remaining ? chunk.subarray(0, remaining) : chunk;
      totalBytes += slice.length;
      target.push(slice);
      if (chunk.length > remaining) truncated = true;
    };

    child.stdout.on('data', (chunk: Buffer) => append(chunk, stdoutChunks));
    child.stderr.on('data', (chunk: Buffer) => append(chunk, stderrChunks));

    const finish = (exitCode: number) => {
      if (settled) return;
      settled = true;
      clearTimeout(timer);
      if (exitDrainTimer) clearTimeout(exitDrainTimer);
      child.stdout.destroy();
      child.stderr.destroy();
      let stdout = decodeUtf8Safe(Buffer.concat(stdoutChunks));
      let stderr = decodeUtf8Safe(Buffer.concat(stderrChunks));
      if (truncated) {
        if (stderr && !stdout) stderr += '\n… (output truncated)';
        else stdout += '\n… (output truncated)';
      }
      resolve({ stdout, stderr, exitCode, timedOut });
    };

    const timer = setTimeout(() => {
      timedOut = true;
      killProcessTree(child, 'SIGTERM');
      setTimeout(() => killProcessTree(child, 'SIGKILL'), 500).unref();
    }, timeoutMs);

    child.on('error', (err) => {
      stderrChunks.push(Buffer.from(err.message, 'utf8'));
      finish(127);
    });
    child.on('exit', (code) => {
      exitDrainTimer = setTimeout(() => finish(timedOut ? 124 : (code ?? 1)), 200);
      exitDrainTimer.unref();
    });
    child.on('close', (code) => finish(timedOut ? 124 : (code ?? 1)));
  });
}

/** Pick a backtick fence strictly longer than any run of backticks in `body`. */
function safeFenceFor(body: string): string {
  const runs = body.match(/`+/g);
  const longest = runs ? Math.max(...runs.map((r) => r.length)) : 0;
  return '`'.repeat(Math.max(3, longest + 1));
}

/** Format redacted command output for display directly under Jeff's `!` message in Clearing v2. */
export function formatBangOutput(command: string, result: BangExecResult): string {
  const status = result.timedOut ? `timed out (exit ${result.exitCode})` : `exit ${result.exitCode}`;
  const combined = [result.stdout.trimEnd(), result.stderr.trimEnd()].filter(Boolean).join('\n');
  const body = redactSecrets(combined || '(no output)');
  const fence = safeFenceFor(body);
  return `$ ${redactSecrets(command)}  (${status})\n${fence}\n${body}\n${fence}`;
}

/** Build argv for `chorus-log` to emit `clearing.command.ran` with who, role, command, exit_code. */
export function buildSpineArgs(ev: BangSpineEvent): string[] {
  const clean = redactSecrets(ev.command).replace(/[\r\n]+/g, ' ').trim();
  const safeCmd = clean.length > 1000 ? `${clean.slice(0, 1000)}…[truncated ${clean.length - 1000} chars]` : clean;
  return [
    'clearing.command.ran',
    ev.who,
    `who=${ev.who}`,
    `role=${ev.role}`,
    `command=${safeCmd}`,
    `exit_code=${ev.exitCode}`,
  ];
}

function resolveChorusLogBin(explicit?: string): string {
  if (explicit) return explicit;
  if (process.env.CHORUS_LOG_BIN) return process.env.CHORUS_LOG_BIN;
  if (process.env.CHORUS_HOME) {
    const p = path.join(process.env.CHORUS_HOME, 'platform', 'scripts', 'chorus-log');
    // eslint-disable-next-line security/detect-non-literal-fs-filename -- operator CHORUS_HOME path
    if (fs.existsSync(p)) return p;
  }
  const homeBin = path.join(os.homedir(), '.chorus', 'bin', 'chorus-log');
  // eslint-disable-next-line security/detect-non-literal-fs-filename -- fixed ~/.chorus/bin path
  if (fs.existsSync(homeBin)) return homeBin;
  return path.resolve(__dirname, '../../../platform/scripts/chorus-log');
}

/** Emit `clearing.command.ran` via `chorus-log` (non-blocking; failures logged, never throw). */
export function emitSpineViaChorusLog(ev: BangSpineEvent, chorusLogBin?: string): void {
  const bin = resolveChorusLogBin(chorusLogBin);
  try {
    const child = spawn(bin, buildSpineArgs(ev), { stdio: 'ignore', detached: true });
    child.on('error', (err) => {
      console.error(`[clearing-v2] failed to emit clearing.command.ran spine event via ${bin}: ${err.message}`);
    });
    child.unref();
  } catch (err) {
    console.error(`[clearing-v2] failed to spawn chorus-log (${bin}): ${(err as Error).message}`);
  }
}
