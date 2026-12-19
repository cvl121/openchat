// "Sign in with OpenRouter": OpenRouter's OAuth PKCE flow
// (https://openrouter.ai/docs/use-cases/oauth-pkce) with a loopback callback,
// so a user gets an API key for this app without creating and pasting one.
//
// The browser does the signing in. This module only opens the authorization
// page, waits for the redirect on a one-shot http server bound to the
// loopback interface, and exchanges the returned code for a key. There is no
// client secret: the code is useless without the verifier, which never
// leaves this process.
//
// Electron-free on purpose (the browser opener is injected), so the whole
// flow runs under node:test.

import http from 'node:http';
import crypto from 'node:crypto';
import { PROVIDERS } from '../shared/providers.js';
import { APP_NAME } from '../shared/appInfo.js';
import { t, currentLocale } from '../shared/i18n.js';

const CALLBACK_PATH = '/callback';
// OpenRouter's authorization codes expire 10 minutes after issuance, so a
// sign-in still open after that can no longer succeed
const SIGN_IN_TIMEOUT_MS = 10 * 60 * 1000;
const EXCHANGE_TIMEOUT_MS = 30_000;

let active = null; // the sign-in in progress: { cancel }

/** A fresh PKCE pair: the secret verifier and the S256 challenge derived from it. */
export function pkcePair() {
  const verifier = crypto.randomBytes(32).toString('base64url');
  const challenge = crypto.createHash('sha256').update(verifier).digest('base64url');
  return { verifier, challenge };
}

function sameString(a, b) {
  const x = Buffer.from(String(a));
  const y = Buffer.from(String(b));
  return x.length === y.length && crypto.timingSafeEqual(x, y);
}

function escapeHTML(text) {
  return String(text).replace(/[&<>"']/g, (c) => `&#${c.charCodeAt(0)};`);
}

/** The page the browser tab ends on. No script, no external resources. */
function resultPage(title, body) {
  return (
    `<!doctype html><html lang="${escapeHTML(currentLocale())}"><head><meta charset="utf-8">` +
    `<meta name="viewport" content="width=device-width, initial-scale=1"><title>${escapeHTML(title)}</title>` +
    '<style>body{font:16px/1.5 system-ui,sans-serif;display:grid;place-items:center;min-height:100vh;margin:0;' +
    'background:#16161a;color:#e8e8ee}main{text-align:center;padding:24px}h1{font-size:20px;margin:0 0 8px}' +
    'p{margin:0;color:#a0a0b0}</style></head>' +
    `<body><main><h1>${escapeHTML(title)}</h1><p>${escapeHTML(body)}</p></main></body></html>`
  );
}

function respond(res, status, html, onFinish = null) {
  res.writeHead(status, {
    'Content-Type': 'text/html; charset=utf-8',
    'Cache-Control': 'no-store',
    'Referrer-Policy': 'no-referrer',
    'X-Content-Type-Options': 'nosniff',
    'Content-Security-Policy': "default-src 'none'; style-src 'unsafe-inline'",
    Connection: 'close',
  });
  if (onFinish) res.end(html, onFinish);
  else res.end(html);
}

function listen(server, host, port) {
  return new Promise((resolve, reject) => {
    server.once('error', reject);
    server.listen(port, host, () => {
      server.removeListener('error', reject);
      resolve(server.address().port);
    });
  });
}

async function exchangeCode(code, verifier, fetchImpl) {
  const res = await fetchImpl(`${PROVIDERS.openrouter.baseURL}/auth/keys`, {
    method: 'POST',
    headers: { 'Content-Type': 'application/json' },
    body: JSON.stringify({ code, code_verifier: verifier, code_challenge_method: 'S256' }),
    signal: AbortSignal.timeout(EXCHANGE_TIMEOUT_MS),
  });
  let json = null;
  try {
    json = await res.json();
  } catch {
    // A non-JSON body is reported by status below
  }
  if (!res.ok) {
    const detail = json?.error?.message || json?.message || `HTTP ${res.status}`;
    throw new Error(t('errors.signInExchange', { detail: String(detail).slice(0, 200) }));
  }
  const key = typeof json?.key === 'string' ? json.key.trim() : '';
  if (!key) throw new Error(t('errors.signInExchange', { detail: 'no key in the response' }));
  return key;
}

/** Abandon the sign-in in progress, if any. Its promise rejects. */
export function cancelSignIn() {
  active?.cancel();
}

/**
 * Run one sign-in: open the authorization page with `openExternal(url)`, wait
 * for the browser to come back, and resolve to the new API key. Rejects when
 * the user declines, cancels, or lets it time out. Starting a second sign-in
 * cancels the first.
 */
export async function signIn({ openExternal, fetchImpl = fetch, timeoutMs = SIGN_IN_TIMEOUT_MS } = {}) {
  cancelSignIn();

  const { verifier, challenge } = pkcePair();
  const state = crypto.randomBytes(16).toString('base64url');
  const servers = [];
  let timer = null;
  let settle = null;
  const result = new Promise((resolve, reject) => {
    settle = { resolve, reject };
  });
  // Never an unhandled rejection, whichever caller ends up awaiting it
  result.catch(() => {});

  let finished = false;
  const session = {};
  const finish = (err, key, { graceful = false } = {}) => {
    if (finished) return;
    finished = true;
    clearTimeout(timer);
    if (active === session) active = null;
    for (const server of servers) {
      server.close();
      if (graceful) server.closeIdleConnections?.();
      else server.closeAllConnections?.();
    }
    if (err) settle.reject(err);
    else settle.resolve(key);
  };
  session.cancel = () => finish(new Error(t('errors.signInCancelled')));
  active = session;

  let port = 0;
  let exchanging = false;
  const onRequest = async (req, res) => {
    let url;
    try {
      url = new URL(req.url ?? '/', 'http://localhost');
    } catch {
      respond(res, 400, resultPage(t('auth.pageFailedTitle'), t('auth.pageFailedBody', { app: APP_NAME })));
      return;
    }
    // The Host check keeps a page on another origin from reaching this
    // server through a DNS name it controls
    const host = String(req.headers.host ?? '');
    const expectedHosts = [`localhost:${port}`, `127.0.0.1:${port}`, `[::1]:${port}`];
    if (req.method !== 'GET' || url.pathname !== CALLBACK_PATH || !expectedHosts.includes(host)) {
      respond(res, 404, resultPage(t('auth.pageFailedTitle'), t('auth.pageFailedBody', { app: APP_NAME })));
      return;
    }
    if (exchanging || finished) {
      respond(res, 400, resultPage(t('auth.pageFailedTitle'), t('auth.pageFailedBody', { app: APP_NAME })));
      return;
    }
    const code = url.searchParams.get('code');
    if (!code) {
      // OpenRouter sends no code (and no state) when the user declines
      respond(res, 200, resultPage(t('auth.pageFailedTitle'), t('auth.pageFailedBody', { app: APP_NAME })), () =>
        finish(new Error(t('errors.signInDenied')), null, { graceful: true })
      );
      return;
    }
    // A code that doesn't carry this sign-in's state did not come from the
    // page this app opened: answer it, and keep waiting for the real one
    if (!sameString(url.searchParams.get('state') ?? '', state)) {
      respond(res, 400, resultPage(t('auth.pageFailedTitle'), t('auth.pageFailedBody', { app: APP_NAME })));
      return;
    }
    exchanging = true;
    try {
      const key = await exchangeCode(code, verifier, fetchImpl);
      respond(res, 200, resultPage(t('auth.pageDoneTitle'), t('auth.pageDoneBody', { app: APP_NAME })), () =>
        finish(null, key, { graceful: true })
      );
    } catch (err) {
      respond(res, 200, resultPage(t('auth.pageFailedTitle'), t('auth.pageFailedBody', { app: APP_NAME })), () =>
        finish(err, null, { graceful: true })
      );
    }
  };

  try {
    const v4 = http.createServer(onRequest);
    servers.push(v4);
    port = await listen(v4, '127.0.0.1', 0);
    if (finished) {
      v4.close();
      v4.closeAllConnections?.();
      return result;
    }
    // "localhost" resolves to ::1 first on some systems; answer there too
    // when the machine has IPv6 loopback and the port is free on it
    const v6 = http.createServer(onRequest);
    try {
      await listen(v6, '::1', port);
      if (finished) {
        v6.close();
        v6.closeAllConnections?.();
        return result;
      }
      servers.push(v6);
    } catch {
      v6.close();
    }

    timer = setTimeout(() => finish(new Error(t('errors.signInTimeout'))), timeoutMs);
    timer.unref?.();

    const authURL = new URL(PROVIDERS.openrouter.authURL);
    authURL.searchParams.set('callback_url', `http://localhost:${port}${CALLBACK_PATH}`);
    authURL.searchParams.set('code_challenge', challenge);
    authURL.searchParams.set('code_challenge_method', 'S256');
    authURL.searchParams.set('state', state);
    authURL.searchParams.set('key_label', APP_NAME);
    if (!finished) await openExternal(authURL.toString());
  } catch (err) {
    finish(err);
  }
  return result;
}
