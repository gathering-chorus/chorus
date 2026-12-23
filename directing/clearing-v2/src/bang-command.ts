// @domain: messages
// #4720 — Run leading `!` commands from Clearing v2 in Jeff's shell (the clearing-v2
// process runs as jeffbridwell, whereas role sessions run as chorus-<role>).
// Security boundary:
//   - Triggered ONLY on live HTTP POST /api/send, NEVER on Buzz relay replay.
//   - Requires BOTH a verified session cookie for `jeff` AND a verified Nostr Schnorr
//     signature from `jeff`'s registered pubkey, on a fresh non-replayed event.
//   - Bounded by timeout + output size cap; every run emits a spine event.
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

export const DEFAULT_BANG_TIMEOUT_MS = 60_000;
export const DEFAULT_BANG_MAX_OUTPUT_BYTES = 16_384;
export const BANG_FRESHNESS_SECS = 300;

/**
 * Parse a leading `! <command>` or `@<role> ! <command>`.
 * Returns null for normal messages, mid-line `!`, empty commands, or unknown `@role`.
 */
export function parseBangCommand(text: string, knownRoles: Iterable<string>): BangCommand | null {
  if (!text) return null;
  const trimmed = text.trim();
  if (!trimmed) return null;

  const direct = trimmed.match(/^!\s*(\S[\s\S]*)$/);
  if (direct) {
    return { role: 'jeff', command: direct[1].trim() };
  }

  const targeted = trimmed.match(/^@([a-z0-9-]+)\s+!\s*(\S[\s\S]*)$/i);
  if (targeted) {
    const role = targeted[1].toLowerCase();
    const known = new Set(Array.from(knownRoles, (r) => r.toLowerCase()));
    if (role !== 'jeff' && known.has(role)) {
      return { role, command: targeted[2].trim() };
    }
  }

  return null;
}

export interface BangAuthInput {
  sessionRole: string | null;
  eventRole: string | null;
  eventId: string;
  createdAt: number;
  nowSec: number;
  seenIds: Set<string>;
}

export type BangAuthVerdict =
  | { ok: true }
  | { ok: false; status: number; error: string; detail: string };

/**
 * Enforce Jeff-only authorization, freshness, and anti-replay for `!` commands.
 */
export function authorizeBang(input: BangAuthInput): BangAuthVerdict {
  if (!input.sessionRole || !input.eventRole) {
    return { ok: false, status: 401, error: 'not-signed-in', detail: 'Sign in as Jeff to run ! commands.' };
  }
  if (input.sessionRole !== 'jeff' || input.eventRole !== 'jeff') {
    return {
      ok: false,
      status: 403,
      error: 'bang-forbidden',
      detail: 'Only Jeff\'s signed-in identity can run ! commands.',
    };
  }
  if (input.seenIds.has(input.eventId)) {
    return { ok: false, status: 409, error: 'bang-replay', detail: 'This ! command event was already executed.' };
  }
  if (!Number.isFinite(input.createdAt) || Math.abs(input.nowSec - input.createdAt) > BANG_FRESHNESS_SECS) {
    return { ok: false, status: 403, error: 'bang-stale', detail: 'Refused stale ! command event.' };
  }
  return { ok: true };
}

/**
 * Resolve working directory for a `!` command: role directory when `@<role>` is named
 * and present, otherwise CHORUS_HOME, otherwise current working directory.
 */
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

/**
 * Execute a shell command in Jeff's account with bounded timeout and output size.
 */
export function runShellCommand(
  command: string,
  opts: Partial<BangExecOptions> = {},
): Promise<BangExecResult> {
  const timeoutMs = opts.timeoutMs ?? (parseInt(process.env.CLEARING_BANG_TIMEOUT_MS || '', 10) || DEFAULT_BANG_TIMEOUT_MS);
  const maxBytes = opts.maxOutputBytes ?? DEFAULT_BANG_MAX_OUTPUT_BYTES;
  const cwd = resolveBangCwd(opts.role || 'jeff', opts.cwd);

  const extraPath = `/usr/local/bin:/opt/homebrew/bin:${path.join(os.homedir(), '.chorus', 'bin')}`;
  const env: NodeJS.ProcessEnv = {
    ...process.env,
    PATH: process.env.PATH ? `${process.env.PATH}:${extraPath}` : extraPath,
  };

  return new Promise((resolve) => {
    const child = spawn('/bin/bash', ['-lc', command], {
      cwd,
      env,
      detached: true,
      stdio: ['ignore', 'pipe', 'pipe'],
    });

    let stdout = '';
    let stderr = '';
    let totalBytes = 0;
    let truncated = false;
    let timedOut = false;
    let settled = false;

    const append = (chunk: Buffer, target: 'stdout' | 'stderr') => {
      if (truncated) return;
      const remaining = maxBytes - totalBytes;
      if (remaining <= 0) {
        truncated = true;
        return;
      }
      const slice = chunk.length > remaining ? chunk.subarray(0, remaining) : chunk;
      totalBytes += slice.length;
      if (target === 'stdout') stdout += slice.toString('utf8');
      else stderr += slice.toString('utf8');
      if (chunk.length > remaining) truncated = true;
    };

    child.stdout.on('data', (chunk: Buffer) => append(chunk, 'stdout'));
    child.stderr.on('data', (chunk: Buffer) => append(chunk, 'stderr'));

    const killTree = (sig: NodeJS.Signals) => {
      if (!child.pid) return;
      try {
        process.kill(-child.pid, sig);
      } catch {
        try { child.kill(sig); } catch { /* process already exited */ }
      }
    };

    const timer = setTimeout(() => {
      timedOut = true;
      killTree('SIGTERM');
      setTimeout(() => killTree('SIGKILL'), 500).unref();
    }, timeoutMs);

    const finish = (exitCode: number) => {
      if (settled) return;
      settled = true;
      clearTimeout(timer);
      if (truncated) {
        if (stderr && !stdout) stderr += '\n… (output truncated)';
        else stdout += '\n… (output truncated)';
      }
      resolve({ stdout, stderr, exitCode, timedOut });
    };

    child.on('error', (err) => {
      stderr += (stderr ? '\n' : '') + err.message;
      finish(127);
    });

    child.on('close', (code) => {
      finish(timedOut ? 124 : (code ?? 1));
    });
  });
}

/**
 * Format command output for display directly under Jeff's `!` message in Clearing v2.
 */
export function formatBangOutput(command: string, result: BangExecResult): string {
  const status = result.timedOut ? `timed out (exit ${result.exitCode})` : `exit ${result.exitCode}`;
  const combined = [result.stdout.trimEnd(), result.stderr.trimEnd()].filter(Boolean).join('\n');
  const body = combined || '(no output)';
  // Use a fence longer than any triple backticks present in output so formatting never breaks
  const fence = body.includes('```') ? '~~~~' : '```';
  return `$ ${command}  (${status})\n${fence}\n${body}\n${fence}`;
}

/**
 * Build argv for `chorus-log` to emit `clearing.command.ran` with who, role, command, exit_code.
 */
export function buildSpineArgs(ev: BangSpineEvent): string[] {
  const safeCmd = ev.command.replace(/[\r\n]+/g, ' ').trim().slice(0, 240);
  return [
    'clearing.command.ran',
    ev.who,
    `who=${ev.who}`,
    `role=${ev.role}`,
    `command=${safeCmd}`,
    `exit_code=${ev.exitCode}`,
  ];
}

/**
 * Emit `clearing.command.ran` via `chorus-log` (non-blocking; failures logged, never throw).
 */
export function emitSpineViaChorusLog(ev: BangSpineEvent, chorusLogBin?: string): void {
  const bin = chorusLogBin
    || process.env.CHORUS_LOG_BIN
    || path.resolve(__dirname, '../../../platform/scripts/chorus-log');
  try {
    const child = spawn(bin, buildSpineArgs(ev), { stdio: 'ignore', detached: true });
    child.on('error', (err) => {
      console.error(`[clearing-v2] failed to emit clearing.command.ran spine event: ${err.message}`);
    });
    child.unref();
  } catch (err) {
    console.error(`[clearing-v2] failed to spawn chorus-log: ${(err as Error).message}`);
  }
}
