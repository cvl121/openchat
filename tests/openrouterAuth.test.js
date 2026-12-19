import { test } from 'node:test';
import assert from 'node:assert/strict';
import crypto from 'node:crypto';
import http from 'node:http';
import { signIn, cancelSignIn, pkcePair } from '../src/main/openrouterAuth.js';
import { PROVIDERS } from '../src/shared/providers.js';
import { APP_NAME } from '../src/shared/appInfo.js';
import { t } from '../src/shared/i18n.js';

/** GET a loopback URL the way a browser redirect would; resolves to {status, body}. */
function get(url, headers = {}) {
  return new Promise((resolve, reject) => {
    const req = http.get(url, { headers }, (res) => {
      let body = '';
      res.setEncoding('utf8');
      res.on('data', (chunk) => (body += chunk));
      res.on('end', () => resolve({ status: res.statusCode, body }));
    });
    req.on('error', reject);
  });
}

/** A fetch stand-in for the code exchange that records what it was sent. */
function exchangeStub(response = { status: 200, json: { key: 'sk-or-v1-test' } }) {
  const calls = [];
  const fetchImpl = async (url, init) => {
    calls.push({ url, init, body: JSON.parse(init.body) });
    return {
      ok: response.status >= 200 && response.status < 300,
      status: response.status,
      json: async () => response.json,
    };
  };
  return { calls, fetchImpl };
}

/**
 * Start a sign-in whose "browser" is `visit(authURL)`. Resolves to the opened
 * URL and the sign-in promise once the authorization page has been "opened".
 */
async function start(visit, options = {}) {
  let opened = null;
  const whenOpened = new Promise((resolve) => {
    opened = resolve;
  });
  const result = signIn({
    openExternal: async (url) => {
      opened(new URL(url));
    },
    ...options,
  });
  result.catch(() => {});
  const authURL = await whenOpened;
  const visited = visit ? visit(authURL) : null;
  return { authURL, result, visited };
}

const callbackOf = (authURL) => new URL(authURL.searchParams.get('callback_url'));
// Refused on both loopback addresses surfaces as an AggregateError whose code says why
const connectionRefused = (err) => /ECONNREFUSED|ECONNRESET/.test(`${err.code} ${err.message}`);

test('pkcePair: the challenge is the base64url SHA-256 of the verifier', () => {
  const { verifier, challenge } = pkcePair();
  assert.match(verifier, /^[A-Za-z0-9_-]{43}$/);
  assert.equal(challenge, crypto.createHash('sha256').update(verifier).digest('base64url'));
  assert.notEqual(pkcePair().verifier, verifier);
});

test('signIn: opens the provider page with a loopback callback and resolves to the exchanged key', async () => {
  const exchange = exchangeStub();
  const { authURL, result, visited } = await start(
    (url) => {
      const callback = callbackOf(url);
      callback.searchParams.set('code', 'auth-code-1');
      callback.searchParams.set('state', url.searchParams.get('state'));
      return get(callback);
    },
    { fetchImpl: exchange.fetchImpl }
  );

  assert.equal(authURL.origin + authURL.pathname, PROVIDERS.openrouter.authURL);
  assert.equal(authURL.searchParams.get('code_challenge_method'), 'S256');
  assert.equal(authURL.searchParams.get('key_label'), APP_NAME);
  const callback = callbackOf(authURL);
  assert.equal(callback.protocol, 'http:');
  assert.equal(callback.hostname, 'localhost');
  assert.equal(callback.pathname, '/callback');
  assert.ok(Number(callback.port) > 0);

  assert.equal(await result, 'sk-or-v1-test');
  const page = await visited;
  assert.equal(page.status, 200);
  assert.ok(page.body.includes(t('auth.pageDoneTitle')));
  assert.ok(!page.body.includes('sk-or-v1-test'), 'the key never reaches the browser tab');

  assert.equal(exchange.calls.length, 1);
  const call = exchange.calls[0];
  assert.equal(call.url, `${PROVIDERS.openrouter.baseURL}/auth/keys`);
  assert.equal(call.init.method, 'POST');
  assert.equal(call.body.code, 'auth-code-1');
  assert.equal(call.body.code_challenge_method, 'S256');
  // The verifier sent in the exchange is the one the opened URL's challenge was derived from
  assert.equal(
    crypto.createHash('sha256').update(call.body.code_verifier).digest('base64url'),
    authURL.searchParams.get('code_challenge')
  );
  assert.ok(!authURL.toString().includes(call.body.code_verifier), 'the verifier is never put in a URL');

  // The one-shot server is gone once the sign-in settles
  await assert.rejects(get(callback), connectionRefused);
});

test('signIn: a code without this sign-in\'s state is refused and the sign-in keeps waiting', async () => {
  const exchange = exchangeStub();
  const { authURL, result } = await start(null, { fetchImpl: exchange.fetchImpl });
  const callback = callbackOf(authURL);

  const forged = new URL(callback);
  forged.searchParams.set('code', 'forged');
  forged.searchParams.set('state', 'not-the-state');
  assert.equal((await get(forged)).status, 400);
  const stateless = new URL(callback);
  stateless.searchParams.set('code', 'forged');
  assert.equal((await get(stateless)).status, 400);
  assert.equal(exchange.calls.length, 0);

  const real = new URL(callback);
  real.searchParams.set('code', 'real');
  real.searchParams.set('state', authURL.searchParams.get('state'));
  assert.equal((await get(real)).status, 200);
  assert.equal(await result, 'sk-or-v1-test');
  assert.equal(exchange.calls.length, 1);
  assert.equal(exchange.calls[0].body.code, 'real');
});

test('signIn: other paths, methods and Host names get nothing', async () => {
  const { authURL, result } = await start(null, { fetchImpl: exchangeStub().fetchImpl });
  const callback = callbackOf(authURL);
  const withCode = new URL(callback);
  withCode.searchParams.set('code', 'x');
  withCode.searchParams.set('state', authURL.searchParams.get('state'));

  assert.equal((await get(new URL('/', callback))).status, 404);
  assert.equal((await get(new URL('/callback/extra', callback))).status, 404);
  // A request that reached this port under another DNS name (rebinding)
  assert.equal((await get(withCode, { Host: `attacker.example:${callback.port}` })).status, 404);

  cancelSignIn();
  await assert.rejects(result, { message: t('errors.signInCancelled') });
});

test('signIn: the user declining in the browser rejects', async () => {
  const exchange = exchangeStub();
  const { result, visited } = await start((url) => get(callbackOf(url)), { fetchImpl: exchange.fetchImpl });
  await assert.rejects(result, { message: t('errors.signInDenied') });
  assert.ok((await visited).body.includes(t('auth.pageFailedTitle')));
  assert.equal(exchange.calls.length, 0);
});

test('signIn: a refused exchange rejects with the provider\'s reason', async () => {
  const exchange = exchangeStub({ status: 403, json: { error: { message: 'Invalid code or code_verifier' } } });
  const { result, visited } = await start(
    (url) => {
      const callback = callbackOf(url);
      callback.searchParams.set('code', 'stale');
      callback.searchParams.set('state', url.searchParams.get('state'));
      return get(callback);
    },
    { fetchImpl: exchange.fetchImpl }
  );
  await assert.rejects(result, /Invalid code or code_verifier/);
  assert.ok((await visited).body.includes(t('auth.pageFailedTitle')));
});

test('signIn: a 200 exchange without a key rejects', async () => {
  const exchange = exchangeStub({ status: 200, json: {} });
  const { result } = await start(
    (url) => {
      const callback = callbackOf(url);
      callback.searchParams.set('code', 'c');
      callback.searchParams.set('state', url.searchParams.get('state'));
      return get(callback);
    },
    { fetchImpl: exchange.fetchImpl }
  );
  await assert.rejects(result, (err) => err.message === t('errors.signInExchange', { detail: 'no key in the response' }));
});

test('signIn: times out, and closes its server', async () => {
  const { authURL, result } = await start(null, { timeoutMs: 30 });
  await assert.rejects(result, { message: t('errors.signInTimeout') });
  await assert.rejects(get(callbackOf(authURL)), connectionRefused);
});

test('signIn: starting a second sign-in cancels the first', async () => {
  const first = await start(null);
  const second = await start(null);
  await assert.rejects(first.result, { message: t('errors.signInCancelled') });
  assert.notEqual(callbackOf(first.authURL).port, callbackOf(second.authURL).port);
  assert.notEqual(first.authURL.searchParams.get('state'), second.authURL.searchParams.get('state'));
  cancelSignIn();
  await assert.rejects(second.result, { message: t('errors.signInCancelled') });
});

test('signIn: a browser that cannot be opened rejects and leaves nothing listening', async () => {
  await assert.rejects(
    signIn({
      openExternal: async () => {
        throw new Error('no browser');
      },
    }),
    /no browser/
  );
  // Nothing left to cancel
  cancelSignIn();
});

test('signIn: a stray codeless callback during an active exchange does not abort it', async () => {
  let releaseExchange;
  const exchangeGate = new Promise((resolve) => {
    releaseExchange = resolve;
  });
  const fetchImpl = async () => {
    await exchangeGate;
    return { ok: true, status: 200, json: async () => ({ key: 'sk-or-late' }) };
  };
  const { authURL, result } = await start(null, { fetchImpl });
  const good = callbackOf(authURL);
  good.searchParams.set('code', 'c1');
  good.searchParams.set('state', authURL.searchParams.get('state'));
  const firstReq = get(good);
  // Wait briefly so the server enters `exchanging = true`
  await new Promise((resolve) => setTimeout(resolve, 25));
  const stray = await get(callbackOf(authURL)); // no code
  assert.equal(stray.status, 400);
  releaseExchange();
  assert.equal(await result, 'sk-or-late');
  assert.equal((await firstReq).status, 200);
});
