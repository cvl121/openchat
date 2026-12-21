import js from '@eslint/js';
import globals from 'globals';

// Minimal flat config: @eslint/js recommended plus the right globals per
// place. src/renderer runs in the app's webview; src/shared is imported by
// the page and, under Node, by tests and by the Rust build (which reads its
// tables out); tests run under node:test.
export default [
  js.configs.recommended,
  {
    // .claude/ is gitignored local agent tooling, not part of the app
    ignores: ['dist/**', 'node_modules/**', 'build/**', 'docs/**', '.claude/**', 'src-tauri/target*/**', 'src-tauri/gen/**'],
  },
  {
    languageOptions: {
      ecmaVersion: 'latest',
      sourceType: 'module',
    },
    rules: {
      // Underscore-prefixed args are the project's way of documenting an
      // intentionally unused parameter, and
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
    files: ['src/shared/**/*.js', 'tests/**/*.js', 'src-tauri/**/*.mjs', '.github/scripts/**/*.mjs', 'eslint.config.js'],
    languageOptions: { globals: { ...globals.node } },
  },
  {
    files: ['src/renderer/**/*.js'],
    languageOptions: { globals: { ...globals.browser } },
  },
];
