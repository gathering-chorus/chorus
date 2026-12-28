module.exports = {
  preset: 'ts-jest',
  // #5175 — isolatedModules: ts-jest transpiles each test file alone, skipping the
  // full type-check at transform. That type-check is pure cold-start cost here and
  // tipped the clearing suites' beforeAll over its 5s hook timeout under the
  // nightly's parallel load. Type safety for tests/ is NOT lost: the
  // clearing-typecheck suite runs `tsc --noEmit` over src + tests every run
  // (tests/clearing-typecheck.bats, tsconfig.typecheck.json), with a negative proof.
  transform: { '^.+\\.tsx?$': ['ts-jest', { isolatedModules: true }] },
  testEnvironment: 'node',
  testMatch: ['**/tests/**/*.test.ts'],
  moduleFileExtensions: ['ts', 'js', 'json'],
  // #3606 — single worker for determinism. Under parallel workers a teardown
  // race intermittently force-exits a worker AND loses its coverage slice
  // (server.ts then reads 79% < its 80 threshold → rc=1 → the nightly's
  // "coverage run errored rc=1 — no clean measurement" red). The suite runs
  // ~11s; serial costs nothing and kills the whole race class. Remove only
  // with 10 consecutive clean parallel coverage runs as evidence.
  maxWorkers: 1,
  // #4363 — temp journal + tailer offsets for every test process (never ~/.chorus/clearing)
  // #4966 — stay-local: no test reaches another machine, directly or by following a redirect
  setupFiles: ['<rootDir>/tests/env-4363.setup.js', '<rootDir>/tests/room-roles-4432.setup.ts', '<rootDir>/../../platform/tests/fixtures/stay-local-4966.setup.ts'],
  // #2524 convention: *.integration.test.ts excluded from hermetic default.
  // Run integration tier with RUN_INTEGRATION=true.
  testPathIgnorePatterns: process.env.RUN_INTEGRATION === 'true' ? ['/node_modules/'] : [
    '/node_modules/',
    '\\.integration\\.test\\.ts$',
  ],
  // Coverage floors — #2167. Target: 60/75/80 (gathering baseline).
  //
  // Per-file thresholds lock modules as they hit 80% — regression on a
  // tested module fails the build, untested modules don't block. Global
  // threshold stays low until all src/ files are covered.
  //
  // Order: tailer (phase 1), transcript, participants → router, tiles,
  // chat, session-tailer (phase 2) → server.ts factory refactor (phase 3).
  coverageThreshold: {
    global: { branches: 0, functions: 0, lines: 0, statements: 0 },
    'src/tailer.ts': { branches: 60, functions: 75, lines: 80, statements: 80 },
    'src/transcript.ts': { branches: 60, functions: 75, lines: 80, statements: 80 },
    'src/participants.ts': { branches: 60, functions: 75, lines: 80, statements: 80 },
    'src/router.ts': { branches: 60, functions: 75, lines: 80, statements: 80 },
    'src/tiles.ts': { branches: 60, functions: 75, lines: 80, statements: 80 },
    'src/chat.ts': { branches: 60, functions: 75, lines: 80, statements: 80 },
    'src/session-tailer.ts': { branches: 60, functions: 75, lines: 80, statements: 80 },
    'src/server.ts': { branches: 60, functions: 75, lines: 80, statements: 80 },
  },
  collectCoverageFrom: ['src/**/*.ts', '!src/**/*.d.ts', '!src/**/*.test.ts'],
  // Quiet reporter by default (#2225). JEST_VERBOSE=true for full output.
  reporters: process.env.JEST_VERBOSE === 'true'
    ? ['default']
    : [['summary', { summaryThreshold: 0 }]],
};
