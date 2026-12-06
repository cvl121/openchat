import js from '@eslint/js';
import globals from 'globals';

// Minimal flat config: @eslint/js recommended plus the right globals per
// process. src/main and src/shared run under Node (the ESM main process);
// src/renderer runs in the sandboxed BrowserWindow; tests run under node:test.
export default [
  js.configs.recommended,
  {
    // .claude/ is gitignored local agent tooling, not part of the app
    ignores: ['dist/**', 'node_modules/**', 'build/**', 'docs/**', '.claude/**'],
  },
  {
    languageOptions: {
      ecmaVersion: 'latest',
      sourceType: 'module',
    },
    rules: {
      // Underscore-prefixed args are the project's way of documenting an
      // intentionally unused parameter (IPC handlers get `_event`), and
      // `catch {}` / `catch (e) {}` are used for best-effort cleanup paths.
      'no-unused-vars': [
        'error',
        { argsIgnorePattern: '^_', caughtErrors: 'none', ignoreRestSiblings: true },
      ],
      'no-empty': ['error', { allowEmptyCatch: true }],
      // ASCII-range classes like [^\x00-\x7f] are deliberate (text folding,
      // URL scanning) — the rule only flags the literal control byte.
      'no-control-regex': 'off',
      // `let x = ''; try { x = await ... } catch { return; }` is used
      // throughout; the initializer documents the fallback, not a bug.
      'no-useless-assignment': 'off',
      // Rethrowing a user-facing message without `{ cause }` is deliberate in
      // storage/import paths (the original error is logged, not chained).
      'preserve-caught-error': 'off',
    },
  },
  {
    files: ['src/main/**/*.js', 'src/shared/**/*.js', 'tests/**/*.js', 'eslint.config.js'],
    languageOptions: { globals: { ...globals.node } },
  },
  {
    files: ['src/main/**/*.cjs', 'src/renderer/**/*.cjs'],
    languageOptions: { sourceType: 'commonjs', globals: { ...globals.node } },
  },
  {
    files: ['src/renderer/**/*.js'],
    languageOptions: { globals: { ...globals.browser } },
  },
];
