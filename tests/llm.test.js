// Verifies the LLM layer against a local mock server speaking the OpenAI/
// OpenRouter SSE wire format, plus error handling and abort.

import test from 'node:test';
import assert from 'node:assert/strict';
import http from 'node:http';
import { sendMessage, listModels, getCredits, testConnection, LLMError, PROVIDERS, FALLBACK_MODELS, lookupModelPricing, buildLivePricingIndex, lookupLivePricing, lookupLiveContext, sseEvents, claudeRejectsSampling, claudeRejectsPrefill, claudeSupportsEffort, acceptsPrefill, isOpenAIChatModel, setFetch, openRouterClaudeRejectsSampling, mapGeminiModels, isKeyRejection } from '../src/main/llm.js';
import { makeZip } from './helpers/zip.js';
import { APP_NAME } from '../src/shared/appInfo.js';

const PNG = Buffer.from('89504e470d0a1a0a0000000d49484452', 'hex');

test('live pricing index: vendor mapping, id normalization, variant precedence', () => {
  const index = buildLivePricingIndex([
    { id: 'anthropic/claude-opus-4.8', pricing: { inPerM: 5, outPerM: 25 } },
    { id: 'openai/gpt-4o:extended', pricing: { inPerM: 9, outPerM: 99 } },
    { id: 'openai/gpt-4o', pricing: { inPerM: 2.5, outPerM: 10 } },
    { id: 'google/gemini-3.1-pro-preview', pricing: { inPerM: 2, outPerM: 12 } },
    { id: 'mistralai/mistral-large', pricing: { inPerM: 2, outPerM: 6 } }, // vendor not mapped to a native provider
    { id: 'deepseek/deepseek-chat', pricing: null }, // catalog entry without pricing
  ]);
  // OpenRouter's dotted version maps onto the native dashed id
  assert.deepEqual(lookupLivePricing(index, 'claude', 'claude-opus-4-8'), { inPerM: 5, outPerM: 25 });
  // Dated snapshots normalize onto the same key
  assert.deepEqual(lookupLivePricing(index, 'claude', 'claude-opus-4-8-20260101'), { inPerM: 5, outPerM: 25 });
  // The base listing wins over a ":variant" even when the variant came first
  assert.deepEqual(lookupLivePricing(index, 'openai', 'gpt-4o'), { inPerM: 2.5, outPerM: 10 });
  assert.deepEqual(lookupLivePricing(index, 'gemini', 'gemini-3.1-pro-preview'), { inPerM: 2, outPerM: 12 });
  // Unmapped vendors and priceless entries stay out of the index
  assert.equal(lookupLivePricing(index, 'deepseek', 'deepseek-chat'), null);
  assert.equal(index.has('kimi|mistral-large'), false);
  assert.equal(lookupLivePricing(null, 'openai', 'gpt-4o'), null);
});

test('lookupModelPricing: exact ids, dated-id prefixes, and longest-prefix wins', () => {
  // Exact match
  assert.deepEqual(lookupModelPricing('claude', 'claude-sonnet-5'), { inPerM: 3, outPerM: 15 });
  // Dated snapshot resolves via prefix
  assert.deepEqual(lookupModelPricing('claude', 'claude-haiku-4-5-20251001'), { inPerM: 1, outPerM: 5 });
  // Longest prefix wins: opus-4-1 must not fall into the opus-4-x $5 tier
  assert.equal(lookupModelPricing('claude', 'claude-opus-4-1-20250805').inPerM, 15);
  assert.equal(lookupModelPricing('claude', 'claude-opus-4-8').inPerM, 5);
  // Gemini flash-lite must beat the shorter "gemini-2.5-flash" prefix
  assert.equal(lookupModelPricing('gemini', 'gemini-2.5-flash-lite-preview').inPerM, 0.1);
  assert.equal(lookupModelPricing('gemini', 'gemini-2.5-flash-preview-05-20').inPerM, 0.3);
  // Unknown model / provider without a table
  assert.equal(lookupModelPricing('openai', 'some-experimental-model'), null);
  assert.equal(lookupModelPricing('nanogpt', 'gpt-4o'), null);
  assert.equal(lookupModelPricing('openrouter', 'openai/gpt-4o'), null);
});

function startMockServer() {
  const server = http.createServer((req, res) => {
    let body = '';
    req.on('data', (c) => (body += c));
    req.on('end', () => {
      const json = JSON.parse(body || '{}');
      server.lastRequest = { url: req.url, headers: req.headers, body: json };
      if (req.url.endsWith('/chat/completions')) {
        if (json.model === 'error-model') {
          res.writeHead(401, { 'Content-Type': 'application/json' });
          res.end(JSON.stringify({ error: { message: 'Invalid API key' } }));
          return;
        }
        if (json.stream) {
          res.writeHead(200, { 'Content-Type': 'text/event-stream' });
          if (json.model === 'image-model') {
            // OpenRouter image-capable models: image arrives on the delta
            const delta = { content: '', images: [{ image_url: { url: 'data:image/png;base64,AAAA' } }] };
            res.write(`data: ${JSON.stringify({ choices: [{ delta, finish_reason: 'stop' }] })}\n\n`);
            res.write('data: [DONE]\n\n');
            res.end();
            return;
          }
          if (json.model === 'reasoning-model') {
            // GLM/R1-style: thinking streams before any content — legacy
            // `reasoning` string and structured `reasoning_details` both occur
            res.write(`data: ${JSON.stringify({ choices: [{ delta: { reasoning: 'hmm, ' } }] })}\n\n`);
            res.write(`data: ${JSON.stringify({ choices: [{ delta: { reasoning_details: [{ type: 'reasoning.text', text: 'let me think' }] } }] })}\n\n`);
            res.write(`data: ${JSON.stringify({ choices: [{ delta: { content: 'The answer.' }, finish_reason: 'stop' }] })}\n\n`);
            res.write('data: [DONE]\n\n');
            res.end();
            return;
          }
          const chunks = ['Hello', ' from', ' the', ' tavern!'];
          for (const text of chunks) {
            res.write(`data: ${JSON.stringify({ choices: [{ delta: { content: text } }] })}\n\n`);
          }
          // Usage accounting arrives on a trailing content-less chunk
          // (OpenRouter shape: exact cost + cached-token details)
          res.write(`data: ${JSON.stringify({ choices: [], usage: { prompt_tokens: 12, completion_tokens: 4, cost: 0.00042, prompt_tokens_details: { cached_tokens: 8 } } })}\n\n`);
          res.write('data: [DONE]\n\n');
          res.end();
        } else {
          res.writeHead(200, { 'Content-Type': 'application/json' });
          res.end(JSON.stringify({ choices: [{ message: { content: 'Hello complete' } }], usage: { prompt_tokens: 12, completion_tokens: 4 } }));
        }
      } else if (req.url.endsWith('/messages')) {
        // Anthropic Messages API (non-streaming)
        res.writeHead(200, { 'Content-Type': 'application/json' });
        res.end(JSON.stringify({
          content: [{ type: 'text', text: 'Claude says hi' }],
          stop_reason: 'end_turn',
          usage: { input_tokens: 42, output_tokens: 7, cache_read_input_tokens: 100, cache_creation_input_tokens: 10 },
        }));
      } else if (req.url.endsWith('/ai/generate-image')) {
        // NovelAI: a zip of PNGs (deflated, with data descriptors), or a
        // JSON error in its {statusCode, message} shape
        if (json.model === 'bogus-model') {
          res.writeHead(400, { 'Content-Type': 'application/json' });
          res.end(JSON.stringify({ statusCode: 400, message: "Validation error: model bogus-model doesn't exist" }));
          return;
        }
        res.writeHead(200, { 'Content-Type': 'binary/octet-stream', 'Content-Disposition': 'attachment; filename=images.zip' });
        res.end(makeZip([{ name: 'image_0.png', data: PNG }], { deflate: true, descriptor: true }));
      } else if (req.url.endsWith('/user/subscription')) {
        if (req.headers.authorization !== 'Bearer test-key') {
          res.writeHead(401, { 'Content-Type': 'application/json' });
          res.end(JSON.stringify({ statusCode: 401, message: 'Unauthorized' }));
          return;
        }
        res.writeHead(200, { 'Content-Type': 'application/json' });
        res.end(JSON.stringify({ tier: 3, active: true, trainingStepsLeft: { fixedTrainingStepsLeft: 5509, purchasedTrainingSteps: 7758 } }));
      } else if (req.url.includes(':generateContent')) {
        // Gemini generateContent (non-streaming)
        res.writeHead(200, { 'Content-Type': 'application/json' });
        res.end(JSON.stringify({
          candidates: [{ content: { parts: [{ text: 'Gemini says hi' }] }, finishReason: 'STOP' }],
          usageMetadata: { promptTokenCount: 30, candidatesTokenCount: 5, cachedContentTokenCount: 20 },
        }));
      } else {
        res.writeHead(404);
        res.end();
      }
    });
  });
  return new Promise((resolve) => {
    server.listen(0, '127.0.0.1', () => resolve(server));
  });
}

function config(server, overrides = {}) {
  return {
    provider: 'openrouter',
    apiKey: 'test-key',
    baseURL: `http://127.0.0.1:${server.address().port}`,
    model: 'test-model',
    params: {
      max_tokens: 128,
      temperature: 0.7,
      top_p: 1,
      top_k: 0,
      frequency_penalty: 0,
      presence_penalty: 0,
      repetition_penalty: 1,
      min_p: 0,
      top_a: 0,
      stop_sequences: [],
      seed: -1,
      stream_response: true,
    },
    ...overrides,
  };
}

test('streams SSE chunks and returns full text', async () => {
  const server = await startMockServer();
  try {
    const chunks = [];
    const full = await sendMessage(
      [{ role: 'user', content: 'hi' }],
      config(server),
      (text) => chunks.push(text)
    );
    assert.equal(full, 'Hello from the tavern!');
    assert.deepEqual(chunks, ['Hello', ' from', ' the', ' tavern!']);
    // OpenRouter headers and auth present
    assert.equal(server.lastRequest.headers.authorization, 'Bearer test-key');
    assert.equal(server.lastRequest.headers['x-title'], APP_NAME);
    assert.equal(server.lastRequest.body.model, 'test-model');
    assert.equal(server.lastRequest.body.stream, true);
  } finally {
    server.close();
  }
});

test('non-streaming mode returns complete text', async () => {
  const server = await startMockServer();
  try {
    const cfg = config(server);
    cfg.params.stream_response = false;
    const full = await sendMessage([{ role: 'user', content: 'hi' }], cfg, null);
    assert.equal(full, 'Hello complete');
    assert.equal(server.lastRequest.body.stream, false);
  } finally {
    server.close();
  }
});

test('image requests add modalities and deliver images via onImage', async () => {
  const server = await startMockServer();
  try {
    const images = [];
    let finish = null;
    const full = await sendMessage(
      [{ role: 'user', content: 'draw an apple' }],
      config(server, { model: 'image-model', requestImages: true }),
      () => {},
      { onImage: (url) => images.push(url), onFinishReason: (r) => (finish = r) }
    );
    assert.deepEqual(server.lastRequest.body.modalities, ['image', 'text']);
    assert.deepEqual(images, ['data:image/png;base64,AAAA']);
    assert.equal(full, '');
    assert.equal(finish, 'stop');
  } finally {
    server.close();
  }
});

test('modalities omitted unless image output is requested', async () => {
  const server = await startMockServer();
  try {
    await sendMessage([{ role: 'user', content: 'hi' }], config(server), null);
    assert.equal(server.lastRequest.body.modalities, undefined);
  } finally {
    server.close();
  }
});

test('generated images in history become image_url parts on assistant turns', async () => {
  const server = await startMockServer();
  try {
    const png = 'data:image/png;base64,BBBB';
    await sendMessage(
      [
        { role: 'user', content: 'draw an apple' },
        { role: 'assistant', content: '', images: [png] },
        { role: 'user', content: 'now a pear' },
      ],
      config(server),
      null
    );
    const assistantTurn = server.lastRequest.body.messages[1];
    assert.equal(assistantTurn.role, 'assistant');
    assert.deepEqual(assistantTurn.content, [{ type: 'image_url', image_url: { url: png } }]);
  } finally {
    server.close();
  }
});

test('HTTP errors surface provider message', async () => {
  const server = await startMockServer();
  try {
    await assert.rejects(
      sendMessage([{ role: 'user', content: 'hi' }], config(server, { model: 'error-model' }), null),
      (err) => err instanceof LLMError && err.status === 401 && /Invalid API key/.test(err.message)
    );
  } finally {
    server.close();
  }
});

test('sampler params only included when active', async () => {
  const server = await startMockServer();
  try {
    const cfg = config(server);
    cfg.params.min_p = 0.05;
    cfg.params.top_k = 40;
    cfg.params.seed = 42;
    await sendMessage([{ role: 'user', content: 'hi' }], cfg, null);
    const body = server.lastRequest.body;
    assert.equal(body.min_p, 0.05);
    assert.equal(body.top_k, 40);
    assert.equal(body.seed, 42);
    assert.ok(!('top_a' in body)); // 0 = disabled, omitted
    assert.ok(!('repetition_penalty' in body)); // 1.0 = disabled, omitted
  } finally {
    server.close();
  }
});

test('abort signal cancels the request', async () => {
  const server = await startMockServer();
  try {
    const controller = new AbortController();
    controller.abort();
    await assert.rejects(
      sendMessage([{ role: 'user', content: 'hi' }], config(server), null, { signal: controller.signal }),
      (err) => err.name === 'AbortError'
    );
  } finally {
    server.close();
  }
});

test('listModels falls back to static list when unreachable', async () => {
  const models = await listModels({
    provider: 'claude',
    apiKey: '',
    baseURL: 'http://127.0.0.1:1', // nothing listens here
  });
  assert.deepEqual(models.map((m) => m.id), FALLBACK_MODELS.claude);
});

test('listModels surfaces auth errors instead of falling back', async () => {
  const server = http.createServer((req, res) => {
    res.writeHead(401, { 'Content-Type': 'application/json' });
    res.end(JSON.stringify({ error: { message: 'bad key' } }));
  });
  await new Promise((resolve) => server.listen(0, '127.0.0.1', resolve));
  try {
    await assert.rejects(listModels(config(server)), /rejected the API key/);
  } finally {
    server.close();
  }
});

test('messages with images become multimodal content parts', async () => {
  const server = await startMockServer();
  try {
    await sendMessage(
      [
        { role: 'system', content: 'sys' },
        { role: 'user', content: 'look', images: ['data:image/png;base64,AAAA'] },
      ],
      config(server),
      null
    );
    const sent = server.lastRequest.body.messages;
    assert.equal(sent[0].content, 'sys'); // no images → plain string
    assert.deepEqual(sent[1].content, [
      { type: 'text', text: 'look' },
      { type: 'image_url', image_url: { url: 'data:image/png;base64,AAAA' } },
    ]);
  } finally {
    server.close();
  }
});

test('image outputs in stream deltas fire onImage', async () => {
  const server = http.createServer((req, res) => {
    res.writeHead(200, { 'Content-Type': 'text/event-stream' });
    res.write(`data: ${JSON.stringify({ choices: [{ delta: { content: 'Here you go' } }] })}\n\n`);
    res.write(
      `data: ${JSON.stringify({
        choices: [{ delta: { images: [{ type: 'image_url', image_url: { url: 'data:image/png;base64,IMG' } }] } }],
      })}\n\n`
    );
    res.write('data: [DONE]\n\n');
    res.end();
  });
  await new Promise((resolve) => server.listen(0, '127.0.0.1', resolve));
  try {
    const images = [];
    const full = await sendMessage([{ role: 'user', content: 'draw' }], config(server), null, {
      onImage: (url) => images.push(url),
    });
    assert.equal(full, 'Here you go');
    assert.deepEqual(images, ['data:image/png;base64,IMG']);
  } finally {
    server.close();
  }
});

test('finish_reason "length" surfaces via onFinishReason', async () => {
  const server = http.createServer((req, res) => {
    res.writeHead(200, { 'Content-Type': 'text/event-stream' });
    res.write(`data: ${JSON.stringify({ choices: [{ delta: { content: 'Cut off mid-sen' } }] })}\n\n`);
    res.write(`data: ${JSON.stringify({ choices: [{ delta: {}, finish_reason: 'length' }] })}\n\n`);
    res.write('data: [DONE]\n\n');
    res.end();
  });
  await new Promise((resolve) => server.listen(0, '127.0.0.1', resolve));
  try {
    let reason = null;
    const full = await sendMessage([{ role: 'user', content: 'hi' }], config(server), null, {
      onFinishReason: (r) => (reason = r),
    });
    assert.equal(full, 'Cut off mid-sen');
    assert.equal(reason, 'length');
  } finally {
    server.close();
  }
});

test('normal stop reason also reported, not just truncation', async () => {
  const server = await startMockServer(); // sends no finish_reason at all
  try {
    let reason = 'unset';
    await sendMessage([{ role: 'user', content: 'hi' }], config(server), null, {
      onFinishReason: (r) => (reason = r),
    });
    assert.equal(reason, 'unset'); // callback only fires when the provider sent one
  } finally {
    server.close();
  }
});

test('final SSE event without trailing newline is not dropped', async () => {
  const server = http.createServer((req, res) => {
    res.writeHead(200, { 'Content-Type': 'text/event-stream' });
    res.write(`data: ${JSON.stringify({ choices: [{ delta: { content: 'part one' } }] })}\n\n`);
    // Last event: no trailing newline, then the socket closes
    res.end(`data: ${JSON.stringify({ choices: [{ delta: { content: ' and the very end' } }] })}`);
  });
  await new Promise((resolve) => server.listen(0, '127.0.0.1', resolve));
  try {
    const full = await sendMessage([{ role: 'user', content: 'hi' }], config(server), null);
    assert.equal(full, 'part one and the very end');
  } finally {
    server.close();
  }
});

test('getCredits returns remaining balance from OpenRouter', async () => {
  const server = http.createServer((req, res) => {
    if (req.url.endsWith('/credits')) {
      server.lastAuth = req.headers.authorization;
      res.writeHead(200, { 'Content-Type': 'application/json' });
      res.end(JSON.stringify({ data: { total_credits: 25, total_usage: 4.5 } }));
    } else {
      res.writeHead(404);
      res.end();
    }
  });
  await new Promise((resolve) => server.listen(0, '127.0.0.1', resolve));
  try {
    const credits = await getCredits(config(server));
    assert.deepEqual(credits, { total: 25, used: 4.5, remaining: 20.5 });
    assert.equal(server.lastAuth, 'Bearer test-key');
    // Non-OpenRouter providers have no balance endpoint
    assert.equal(await getCredits(config(server, { provider: 'nanogpt' })), null);
  } finally {
    server.close();
  }
});

test('listModels flags image-output models from OpenRouter metadata', async () => {
  const server = http.createServer((req, res) => {
    res.writeHead(200, { 'Content-Type': 'application/json' });
    res.end(JSON.stringify({ data: [
      { id: 'maker/text-model', name: 'Text', context_length: 8000, architecture: { output_modalities: ['text'] } },
      { id: 'maker/image-model', name: 'Image', context_length: 32000, architecture: { output_modalities: ['image', 'text'] } },
    ]}));
  });
  await new Promise((resolve) => server.listen(0, '127.0.0.1', resolve));
  try {
    const models = await listModels(config(server));
    assert.equal(models.find((m) => m.id === 'maker/image-model').imageOutput, true);
    assert.equal(models.find((m) => m.id === 'maker/text-model').imageOutput, false);
  } finally {
    server.close();
  }
});

test('OpenAI reasoning models get max_completion_tokens and no sampling params', async () => {
  const server = await startMockServer();
  try {
    await sendMessage([{ role: 'user', content: 'hi' }], config(server, { provider: 'openai', model: 'o3-mini' }), null);
    let body = server.lastRequest.body;
    assert.equal(body.max_completion_tokens, 128);
    assert.ok(!('max_tokens' in body));
    assert.ok(!('temperature' in body));
    assert.ok(!('top_p' in body));
    await sendMessage([{ role: 'user', content: 'hi' }], config(server, { provider: 'openai', model: 'gpt-4o' }), null);
    body = server.lastRequest.body;
    assert.equal(body.max_tokens, 128);
    assert.equal(body.temperature, 0.7);
  } finally {
    server.close();
  }
});

test('retries a 429 with Retry-After and succeeds on the second attempt', async () => {
  let requests = 0;
  const server = http.createServer((req, res) => {
    requests++;
    if (requests === 1) {
      res.writeHead(429, { 'Retry-After': '0', 'Content-Type': 'application/json' });
      res.end(JSON.stringify({ error: { message: 'rate limited' } }));
      return;
    }
    res.writeHead(200, { 'Content-Type': 'text/event-stream' });
    res.write(`data: ${JSON.stringify({ choices: [{ delta: { content: 'after retry' } }] })}\n\n`);
    res.write('data: [DONE]\n\n');
    res.end();
  });
  await new Promise((resolve) => server.listen(0, '127.0.0.1', resolve));
  try {
    const full = await sendMessage([{ role: 'user', content: 'hi' }], config(server), null);
    assert.equal(full, 'after retry');
    assert.equal(requests, 2);
  } finally {
    server.close();
  }
});

test('persistent 5xx gives up after the retry budget', async () => {
  let requests = 0;
  const server = http.createServer((req, res) => {
    requests++;
    res.writeHead(503, { 'Retry-After': '0', 'Content-Type': 'application/json' });
    res.end(JSON.stringify({ error: { message: 'overloaded' } }));
  });
  await new Promise((resolve) => server.listen(0, '127.0.0.1', resolve));
  try {
    await assert.rejects(
      sendMessage([{ role: 'user', content: 'hi' }], config(server), null),
      (err) => err instanceof LLMError && err.status === 503
    );
    assert.equal(requests, 3); // initial + 2 retries
  } finally {
    server.close();
  }
});

test('stream failures after content arrived are not retried', async () => {
  let requests = 0;
  const server = http.createServer((req, res) => {
    requests++;
    res.writeHead(200, { 'Content-Type': 'text/event-stream' });
    res.write(`data: ${JSON.stringify({ choices: [{ delta: { content: 'partial' } }] })}\n\n`);
    setTimeout(() => res.destroy(), 20);
  });
  await new Promise((resolve) => server.listen(0, '127.0.0.1', resolve));
  try {
    const chunks = [];
    await assert.rejects(
      sendMessage([{ role: 'user', content: 'hi' }], config(server), (t) => chunks.push(t))
    );
    assert.deepEqual(chunks, ['partial']);
    assert.equal(requests, 1);
  } finally {
    server.close();
  }
});

test('default models point at Gemini 3.1 Pro', () => {
  assert.equal(PROVIDERS.openrouter.defaultModel, 'google/gemini-3.1-pro-preview');
  assert.equal(PROVIDERS.nanogpt.defaultModel, 'google/gemini-3.1-pro-preview');
  assert.equal(PROVIDERS.gemini.defaultModel, 'gemini-3.1-pro-preview');
});

test('nanogpt uses the OpenAI wire format with bearer auth and sampler passthrough', async () => {
  const server = await startMockServer();
  try {
    const cfg = config(server, { provider: 'nanogpt' });
    cfg.params.min_p = 0.05;
    const full = await sendMessage([{ role: 'user', content: 'hi' }], cfg, null);
    assert.equal(full, 'Hello from the tavern!');
    assert.ok(server.lastRequest.url.endsWith('/chat/completions'));
    assert.equal(server.lastRequest.headers.authorization, 'Bearer test-key');
    assert.equal(server.lastRequest.body.max_tokens, 128);
    // Aggregator: provider-specific samplers pass straight through
    assert.equal(server.lastRequest.body.min_p, 0.05);
  } finally {
    server.close();
  }
});

test('nanogpt listModels requests the detailed catalog and maps its fields', async () => {
  const server = http.createServer((req, res) => {
    server.lastURL = req.url;
    res.writeHead(200, { 'Content-Type': 'application/json' });
    res.end(JSON.stringify({ data: [
      {
        id: 'anthropic/claude-sonnet-5',
        name: 'Claude Sonnet 5',
        context_length: 1000000,
        architecture: { output_modalities: ['text'] },
        pricing: { prompt: 2, completion: 10, currency: 'USD', unit: 'per_million_tokens' },
      },
      { id: 'bare-model' }, // basic (non-detailed) entry shape
    ]}));
  });
  await new Promise((resolve) => server.listen(0, '127.0.0.1', resolve));
  try {
    const models = await listModels(config(server, { provider: 'nanogpt' }));
    assert.equal(server.lastURL, '/models?detailed=true');
    const sonnet = models.find((m) => m.id === 'anthropic/claude-sonnet-5');
    assert.equal(sonnet.name, 'Claude Sonnet 5');
    assert.equal(sonnet.context, 1000000);
    assert.equal(sonnet.imageOutput, false);
    assert.deepEqual(sonnet.pricing, { inPerM: 2, outPerM: 10 });
    const bare = models.find((m) => m.id === 'bare-model');
    assert.equal(bare.name, 'bare-model');
    assert.equal(bare.pricing, null);
  } finally {
    server.close();
  }
});

test('every provider is hosted, keyed, and covered by fallback models', () => {
  // Key sets must match exactly — a fallback list for a removed provider is stale
  assert.deepEqual(Object.keys(PROVIDERS).sort(), Object.keys(FALLBACK_MODELS).sort());
  for (const [provider, p] of Object.entries(PROVIDERS)) {
    assert.match(p.baseURL, /^https:\/\//);
    assert.equal(p.requiresKey, true);
    assert.ok(FALLBACK_MODELS[provider].length > 0, `no fallback models for ${provider}`);
    assert.ok(FALLBACK_MODELS[provider].includes(p.defaultModel), `default model of ${provider} missing from fallbacks`);
  }
});

test('openrouter asks for usage accounting and reports it via onUsage', async () => {
  const server = await startMockServer();
  try {
    let usage = null;
    await sendMessage([{ role: 'user', content: 'hi' }], config(server), () => {}, {
      onUsage: (u) => (usage = u),
    });
    assert.deepEqual(server.lastRequest.body.usage, { include: true });
    assert.deepEqual(usage, { inTokens: 12, outTokens: 4, cachedTokens: 8, costUSD: 0.00042 });
  } finally {
    server.close();
  }
});

test('non-streaming responses also report usage', async () => {
  const server = await startMockServer();
  try {
    const cfg = config(server);
    cfg.params.stream_response = false;
    let usage = null;
    await sendMessage([{ role: 'user', content: 'hi' }], cfg, null, { onUsage: (u) => (usage = u) });
    // No cache/cost fields in this payload → the optional keys are absent
    assert.deepEqual(usage, { inTokens: 12, outTokens: 4 });
  } finally {
    server.close();
  }
});

test('anthropic models via openrouter get a cache_control breakpoint on the leading system message', async () => {
  const server = await startMockServer();
  try {
    const messages = [
      { role: 'system', content: 'CARD' },
      { role: 'user', content: 'hi' },
    ];
    await sendMessage(messages, config(server, { model: 'anthropic/claude-sonnet-4-6' }), () => {});
    assert.deepEqual(server.lastRequest.body.messages[0], {
      role: 'system',
      content: [{ type: 'text', text: 'CARD', cache_control: { type: 'ephemeral' } }],
    });
    // Non-Anthropic models keep plain string content (implicit caching)
    await sendMessage(messages, config(server, { model: 'openai/gpt-4o' }), () => {});
    assert.equal(server.lastRequest.body.messages[0].content, 'CARD');
  } finally {
    server.close();
  }
});

test('openai streams request usage via stream_options; aggregators do not', async () => {
  const server = await startMockServer();
  try {
    await sendMessage([{ role: 'user', content: 'hi' }], config(server, { provider: 'openai' }), () => {});
    assert.deepEqual(server.lastRequest.body.stream_options, { include_usage: true });
    await sendMessage([{ role: 'user', content: 'hi' }], config(server), () => {});
    assert.equal(server.lastRequest.body.stream_options, undefined);
  } finally {
    server.close();
  }
});

test('claude: leading system cached, later system messages keep their position as user turns', async () => {
  const server = await startMockServer();
  try {
    const cfg = config(server, { provider: 'claude', model: 'claude-sonnet-5' });
    cfg.params.stream_response = false;
    let usage = null;
    const text = await sendMessage(
      [
        { role: 'system', content: 'CARD' },
        { role: 'system', content: 'PERSONA' },
        { role: 'user', content: 'hi' },
        { role: 'assistant', content: 'hello' },
        { role: 'system', content: 'SUMMARY' },
        { role: 'user', content: 'go on' },
        { role: 'system', content: 'REMINDER' },
      ],
      cfg,
      null,
      { onUsage: (u) => (usage = u) }
    );
    assert.equal(text, 'Claude says hi');
    const body = server.lastRequest.body;
    // The leading run of system messages is hoisted with a cache breakpoint
    assert.deepEqual(body.system, [
      { type: 'text', text: 'CARD\n\nPERSONA', cache_control: { type: 'ephemeral' } },
    ]);
    // Later system entries ride inline as user turns, merged with neighbors
    assert.deepEqual(
      body.messages.map((m) => [m.role, m.content.map((b) => b.text).join('|')]),
      [
        ['user', 'hi'],
        ['assistant', 'hello'],
        ['user', 'SUMMARY\n\ngo on\n\nREMINDER'],
      ]
    );
    // Anthropic's input_tokens excludes cache reads/writes — inTokens sums all three
    assert.deepEqual(usage, { inTokens: 152, outTokens: 7, cachedTokens: 100, cacheWriteTokens: 10 });
  } finally {
    server.close();
  }
});

test('gemini: later system messages stay positional as user turns', async () => {
  const server = await startMockServer();
  try {
    const cfg = config(server, { provider: 'gemini', model: 'test-model' });
    cfg.params.stream_response = false;
    let usage = null;
    const text = await sendMessage(
      [
        { role: 'system', content: 'CARD' },
        { role: 'user', content: 'hi' },
        { role: 'system', content: 'NOTE' },
      ],
      cfg,
      null,
      { onUsage: (u) => (usage = u) }
    );
    assert.equal(text, 'Gemini says hi');
    const body = server.lastRequest.body;
    assert.deepEqual(body.systemInstruction, { parts: [{ text: 'CARD' }] });
    assert.deepEqual(
      body.contents.map((c) => [c.role, c.parts[0].text]),
      [
        ['user', 'hi'],
        ['user', 'NOTE'],
      ]
    );
    assert.deepEqual(usage, { inTokens: 30, outTokens: 5, cachedTokens: 20 });
  } finally {
    server.close();
  }
});

test('reasoning deltas stream via onReasoning and stay out of the content', async () => {
  const server = await startMockServer();
  try {
    const chunks = [];
    const thoughts = [];
    const full = await sendMessage(
      [{ role: 'user', content: 'hi' }],
      config(server, { model: 'reasoning-model' }),
      (text) => chunks.push(text),
      { onReasoning: (text) => thoughts.push(text) }
    );
    // Both the legacy `reasoning` string and `reasoning_details` entries arrive
    assert.deepEqual(thoughts, ['hmm, ', 'let me think']);
    assert.equal(full, 'The answer.');
    assert.deepEqual(chunks, ['The answer.']);
  } finally {
    server.close();
  }
});

test('reasoning effort setting maps to the OpenRouter reasoning param', async () => {
  const server = await startMockServer();
  try {
    const cfg = config(server);
    cfg.params.reasoning_effort = 'low';
    await sendMessage([{ role: 'user', content: 'hi' }], cfg, () => {});
    assert.deepEqual(server.lastRequest.body.reasoning, { effort: 'low' });

    cfg.params.reasoning_effort = 'none';
    await sendMessage([{ role: 'user', content: 'hi' }], cfg, () => {});
    assert.deepEqual(server.lastRequest.body.reasoning, { effort: 'none' });

    // 'auto' (and unset) leave the model at its own default
    cfg.params.reasoning_effort = 'auto';
    await sendMessage([{ role: 'user', content: 'hi' }], cfg, () => {});
    assert.equal(server.lastRequest.body.reasoning, undefined);

    // Direct-API providers don't get the OpenRouter-specific param
    const openaiCfg = config(server, { provider: 'openai' });
    openaiCfg.params.reasoning_effort = 'low';
    await sendMessage([{ role: 'user', content: 'hi' }], openaiCfg, () => {});
    assert.equal(server.lastRequest.body.reasoning, undefined);
  } finally {
    server.close();
  }
});

test('claude: never sends temperature and top_p together', async () => {
  const server = await startMockServer();
  try {
    const cfg = config(server, { provider: 'claude', model: 'claude-sonnet-4-6' });
    cfg.params.stream_response = false;
    await sendMessage([{ role: 'user', content: 'hi' }], cfg, null);
    let body = server.lastRequest.body;
    assert.equal(body.temperature, 0.7);
    assert.ok(!('top_p' in body));
    cfg.params.top_p = 0.9;
    await sendMessage([{ role: 'user', content: 'hi' }], cfg, null);
    body = server.lastRequest.body;
    assert.equal(body.top_p, 0.9);
    assert.ok(!('temperature' in body));
  } finally {
    server.close();
  }
});

test('multi-line SSE data fields are joined before parsing', async () => {
  const server = http.createServer((req, res) => {
    res.writeHead(200, { 'Content-Type': 'text/event-stream' });
    // One event whose JSON payload is split across two data: lines
    const json = JSON.stringify({ choices: [{ delta: { content: 'joined' } }] }, null, 1);
    res.write(json.split('\n').map((l) => `data: ${l}`).join('\n') + '\n\n');
    res.write(`data: ${JSON.stringify({ choices: [{ delta: { content: ' up' } }] })}\n\n`);
    res.end('data: [DONE]\n\n');
  });
  await new Promise((resolve) => server.listen(0, '127.0.0.1', resolve));
  try {
    const full = await sendMessage([{ role: 'user', content: 'hi' }], config(server), null);
    assert.equal(full, 'joined up');
  } finally {
    server.close();
  }
});

test('a malformed 200 body in non-streaming mode fails once without retrying', async () => {
  let requests = 0;
  const server = http.createServer((req, res) => {
    requests++;
    res.writeHead(200, { 'Content-Type': 'application/json' });
    res.end('{"choices": [oops');
  });
  await new Promise((resolve) => server.listen(0, '127.0.0.1', resolve));
  try {
    const cfg = config(server);
    cfg.params.stream_response = false;
    await assert.rejects(
      sendMessage([{ role: 'user', content: 'hi' }], cfg, null),
      (err) => err instanceof LLMError && /malformed JSON/.test(err.message)
    );
    assert.equal(requests, 1);
  } finally {
    server.close();
  }
});

// --- NovelAI (image-only) ---------------------------------------------------

test('novelai: newest user turn is the prompt; zipped PNGs arrive via onImage', async () => {
  const server = await startMockServer();
  try {
    const images = [];
    let finish = null;
    const text = await sendMessage(
      [
        { role: 'system', content: 'You are a helpful assistant.' },
        { role: 'user', content: 'draw a cat' },
        { role: 'assistant', content: '' },
        { role: 'user', content: '  a red fox on a mossy rock  ' },
        { role: 'system', content: '[Reply in character]' },
      ],
      config(server, { provider: 'novelai', model: 'nai-diffusion-4-5-full' }),
      () => {},
      { onImage: (u) => images.push(u), onFinishReason: (r) => (finish = r) }
    );
    assert.equal(text, '');
    assert.equal(finish, 'stop');
    assert.deepEqual(images, [`data:image/png;base64,${PNG.toString('base64')}`]);
    const { url, headers, body } = server.lastRequest;
    assert.ok(url.endsWith('/ai/generate-image'));
    assert.equal(headers.authorization, 'Bearer test-key');
    assert.equal(body.input, 'a red fox on a mossy rock');
    assert.equal(body.model, 'nai-diffusion-4-5-full');
    assert.equal(body.action, 'generate');
    assert.equal(body.parameters.v4_prompt.caption.base_caption, 'a red fox on a mossy rock');
    assert.ok(body.parameters.negative_prompt.includes('lowres'));
    assert.equal(body.parameters.v4_negative_prompt.caption.base_caption, body.parameters.negative_prompt);
    assert.equal(body.parameters.n_samples, 1);
    assert.ok(Number.isInteger(body.parameters.seed) && body.parameters.seed >= 0);
  } finally {
    server.close();
  }
});

test('novelai: V3 models get flat prompts only; a fixed seed passes through', async () => {
  const server = await startMockServer();
  try {
    const cfg = config(server, { provider: 'novelai', model: 'nai-diffusion-3' });
    cfg.params.seed = 42;
    await sendMessage([{ role: 'user', content: 'a cat' }], cfg, () => {});
    const { body } = server.lastRequest;
    assert.equal(body.input, 'a cat');
    assert.equal(body.parameters.seed, 42);
    assert.equal(body.parameters.v4_prompt, undefined);
    assert.equal(body.parameters.v4_negative_prompt, undefined);
  } finally {
    server.close();
  }
});

test('novelai: no user text to draw, and provider errors, surface as messages', async () => {
  const server = await startMockServer();
  try {
    await assert.rejects(
      sendMessage([{ role: 'system', content: 'sys' }], config(server, { provider: 'novelai', model: 'nai-diffusion-4-5-full' }), () => {}),
      (err) => err instanceof LLMError && /Nothing to draw/.test(err.message)
    );
    await assert.rejects(
      sendMessage([{ role: 'user', content: 'x' }], config(server, { provider: 'novelai', model: 'bogus-model' }), () => {}),
      (err) => err instanceof LLMError && err.status === 400 && /NovelAI error \(400\).*doesn't exist/.test(err.message)
    );
  } finally {
    server.close();
  }
});

test('novelai: listModels is the static catalog, every entry an image model', async () => {
  const server = await startMockServer();
  try {
    const models = await listModels(config(server, { provider: 'novelai' }));
    assert.deepEqual(models.map((m) => m.id), FALLBACK_MODELS.novelai);
    assert.ok(models.every((m) => m.imageOutput));
    assert.ok(models.some((m) => m.id === PROVIDERS.novelai.defaultModel));
    assert.equal(models.find((m) => m.id === 'nai-diffusion-4-5-full').name, 'NAI Diffusion V4.5 Full');
  } finally {
    server.close();
  }
});

test('novelai: credits report Anlas, connection test never generates, bad keys are flagged', async () => {
  const server = await startMockServer();
  try {
    const cfg = config(server, { provider: 'novelai' });
    assert.deepEqual(await getCredits(cfg), { unit: 'anlas', remaining: 13267 });
    const result = await testConnection(cfg);
    assert.equal(result.ok, true);
    assert.equal(result.sample, '13267 Anlas');
    assert.ok(server.lastRequest.url.endsWith('/user/subscription'));
    await assert.rejects(
      getCredits(config(server, { provider: 'novelai', apiKey: 'wrong' })),
      (err) => err instanceof LLMError && err.status === 401 && /NovelAI rejected the API key/.test(err.message)
    );
  } finally {
    server.close();
  }
});

test('novelai is image-only and hidden from chat providers; image providers include it', async () => {
  const { chatProviderIds, imageProviderIds } = await import('../src/shared/providers.js');
  assert.equal(PROVIDERS.novelai.imageOnly, true);
  assert.ok(!chatProviderIds().includes('novelai'));
  assert.ok(chatProviderIds().includes('openrouter'));
  assert.deepEqual(imageProviderIds(), ['openrouter', 'gemini', 'novelai']);
});

test('novelai: Images settings drive size, steps, guidance, sampler, and undesired content', async () => {
  const server = await startMockServer();
  try {
    const image = { size: 'landscape', steps: 40, scale: 7.5, sampler: 'k_dpmpp_2m', ucPreset: false, negativePrompt: 'text, watermark' };
    await sendMessage([{ role: 'user', content: 'a cat' }], config(server, { provider: 'novelai', model: 'nai-diffusion-4-5-full', image }), () => {});
    const p1 = server.lastRequest.body.parameters;
    assert.equal(p1.width, 1216);
    assert.equal(p1.height, 832);
    assert.equal(p1.steps, 40);
    assert.equal(p1.scale, 7.5);
    assert.equal(p1.sampler, 'k_dpmpp_2m');
    assert.equal(p1.negative_prompt, 'text, watermark'); // preset off: only the user's list
    assert.equal(p1.ucPreset, 3);
    assert.equal(server.lastRequest.body.parameters.v4_negative_prompt.caption.base_caption, 'text, watermark');

    // Out-of-range or unknown values fall back / clamp instead of a 400 mid-chat
    const bad = { size: 'huge', steps: 999, scale: -1, sampler: 'nope', ucPreset: true, negativePrompt: ' extra ' };
    await sendMessage([{ role: 'user', content: 'a cat' }], config(server, { provider: 'novelai', model: 'nai-diffusion-4-5-full', image: bad }), () => {});
    const p2 = server.lastRequest.body.parameters;
    assert.equal(p2.width, 832);
    assert.equal(p2.steps, 50);
    assert.equal(p2.scale, 0);
    assert.equal(p2.sampler, 'k_euler_ancestral');
    assert.ok(p2.negative_prompt.startsWith('blurry, lowres'));
    assert.ok(p2.negative_prompt.endsWith(', extra'));
    assert.equal(p2.ucPreset, 0);
  } finally {
    server.close();
  }
});

test('an in-stream error event before any content is retried like a socket error', async () => {
  let requests = 0;
  const server = http.createServer((req, res) => {
    requests++;
    res.writeHead(200, { 'Content-Type': 'text/event-stream' });
    if (requests === 1) {
      // No HTTP status to go on (LLMError status 0): the upstream hiccup
      // arrives inside the stream, before any token
      res.write(`data: ${JSON.stringify({ error: { message: 'upstream hiccup' } })}\n\n`);
      res.end();
      return;
    }
    res.write(`data: ${JSON.stringify({ choices: [{ delta: { content: 'after retry' } }] })}\n\n`);
    res.write('data: [DONE]\n\n');
    res.end();
  });
  await new Promise((resolve) => server.listen(0, '127.0.0.1', resolve));
  try {
    const full = await sendMessage([{ role: 'user', content: 'hi' }], config(server), null);
    assert.equal(full, 'after retry');
    assert.equal(requests, 2);
  } finally {
    server.close();
  }
});

test('a stream line that never ends is cut off at the buffer cap', async () => {
  const server = http.createServer((req, res) => {
    res.writeHead(200, { 'Content-Type': 'text/event-stream' });
    // One real token first so the failure is not retried, then 5 MB with no newline
    res.write(`data: ${JSON.stringify({ choices: [{ delta: { content: 'x' } }] })}\n\n`);
    res.write('data: ' + 'y'.repeat(5 * 1024 * 1024));
    res.end();
  });
  await new Promise((resolve) => server.listen(0, '127.0.0.1', resolve));
  try {
    await assert.rejects(
      sendMessage([{ role: 'user', content: 'hi' }], config(server), null),
      (err) => err instanceof LLMError && /without a newline/.test(err.message)
    );
  } finally {
    server.close();
  }
});

test('claude: 4.7 and later models get no sampling parameters at all', async () => {
  for (const id of ['claude-opus-4-7', 'claude-opus-4-8', 'claude-opus-5', 'claude-opus-5-5', 'claude-sonnet-5-5', 'claude-haiku-5-5', 'claude-fable-5', 'claude-mythos-preview', 'claude-opus-4-8-20260101']) {
    assert.equal(claudeRejectsSampling(id), true, id);
  }
  for (const id of ['claude-sonnet-4-6', 'claude-opus-4-6', 'claude-haiku-4-5-20251001', 'claude-sonnet-4-20250514', 'claude-opus-4-1-20250805', 'claude-3-5-haiku-20241022', '', undefined]) {
    assert.equal(claudeRejectsSampling(id), false, String(id));
  }
  const server = await startMockServer();
  try {
    const cfg = config(server, { provider: 'claude', model: 'claude-opus-4-8' });
    cfg.params.stream_response = false;
    cfg.params.top_k = 40;
    cfg.params.stop_sequences = ['END'];
    await sendMessage([{ role: 'user', content: 'hi' }], cfg, null);
    let body = server.lastRequest.body;
    assert.ok(!('temperature' in body));
    assert.ok(!('top_p' in body));
    assert.ok(!('top_k' in body));
    // Everything that is not a sampler still goes out
    assert.equal(body.max_tokens, 128);
    assert.deepEqual(body.stop_sequences, ['END']);
    assert.equal(server.lastRequest.headers['anthropic-version'], '2023-06-01');
    cfg.params.top_p = 0.9;
    await sendMessage([{ role: 'user', content: 'hi' }], cfg, null);
    assert.ok(!('top_p' in server.lastRequest.body));

    // An older id keeps its samplers, top_k included
    cfg.model = 'claude-haiku-4-5-20251001';
    await sendMessage([{ role: 'user', content: 'hi' }], cfg, null);
    body = server.lastRequest.body;
    assert.equal(body.top_p, 0.9);
    assert.equal(body.top_k, 40);
  } finally {
    server.close();
  }
});

test('the Claude fallback list holds only ids that are still served', () => {
  assert.ok(!FALLBACK_MODELS.claude.some((id) => /^claude-3-5-/.test(id)));
  assert.ok(FALLBACK_MODELS.claude.includes('claude-opus-5-5'));
});

test('a retryable error without Retry-After waits out the default backoff', async () => {
  let requests = 0;
  const server = http.createServer((req, res) => {
    requests++;
    if (requests === 1) {
      res.writeHead(503, { 'Content-Type': 'application/json' }); // no Retry-After at all
      res.end(JSON.stringify({ error: { message: 'overloaded' } }));
      return;
    }
    res.writeHead(200, { 'Content-Type': 'text/event-stream' });
    res.write(`data: ${JSON.stringify({ choices: [{ delta: { content: 'ok' } }] })}\n\n`);
    res.write('data: [DONE]\n\n');
    res.end();
  });
  await new Promise((resolve) => server.listen(0, '127.0.0.1', resolve));
  try {
    const started = Date.now();
    assert.equal(await sendMessage([{ role: 'user', content: 'hi' }], config(server), null), 'ok');
    assert.equal(requests, 2);
    // A missing header used to read as "retry after 0 seconds"
    assert.ok(Date.now() - started >= 900, 'first retry waits about a second');
  } finally {
    server.close();
  }
});

test('sseEvents reports activity for every chunk, including keep-alive comments', async () => {
  const enc = new TextEncoder();
  const chunks = [': OPENROUTER PROCESSING\n\n', ': OPENROUTER PROCESSING\n\n', 'data: {"a":', '1}\n', '\n', 'data: [DONE]\n\n'];
  const response = { body: (async function* () { for (const c of chunks) yield enc.encode(c); })() };
  let activity = 0;
  const events = [];
  for await (const data of sseEvents(response, { onActivity: () => activity++ })) events.push(data);
  assert.deepEqual(events, ['{"a":1}']);
  assert.equal(activity, chunks.length); // the comments and the split line all counted
});

test('sseEvents: the line cap is configurable and its error is never retried', async () => {
  const enc = new TextEncoder();
  const line = `data: ${'y'.repeat(3000)}`;
  // Fed in small pieces so the line spans many chunks
  const body = () => (async function* () {
    for (let i = 0; i < line.length; i += 500) yield enc.encode(line.slice(i, i + 500));
    yield enc.encode('\n\n');
  })();
  const collect = async (opts) => {
    const out = [];
    for await (const data of sseEvents({ body: body() }, opts)) out.push(data);
    return out;
  };
  assert.deepEqual(await collect({ maxLineChars: 10_000 }), ['y'.repeat(3000)]);
  await assert.rejects(collect({ maxLineChars: 1000 }), (err) => err instanceof LLMError && err.retryable === false);
});

test('image requests accept a streamed image far past the text line cap', async () => {
  const url = 'data:image/png;base64,' + 'A'.repeat(5 * 1024 * 1024);
  let requests = 0;
  const server = http.createServer((req, res) => {
    requests++;
    res.writeHead(200, { 'Content-Type': 'text/event-stream' });
    res.write(`data: ${JSON.stringify({ choices: [{ delta: { images: [{ image_url: { url } }] } }] })}\n\n`);
    res.write('data: [DONE]\n\n');
    res.end();
  });
  await new Promise((resolve) => server.listen(0, '127.0.0.1', resolve));
  try {
    const images = [];
    await sendMessage([{ role: 'user', content: 'draw' }], config(server, { requestImages: true }), null, { onImage: (u) => images.push(u) });
    assert.equal(images.length, 1);
    assert.equal(images[0].length, url.length);
    // The same line on a text request trips the cap — once, though nothing was delivered yet
    requests = 0;
    await assert.rejects(
      sendMessage([{ role: 'user', content: 'draw' }], config(server), null),
      (err) => err instanceof LLMError && /without a newline/.test(err.message)
    );
    assert.equal(requests, 1);
  } finally {
    server.close();
  }
});

test('novelai: a 200 that is not a usable archive fails once instead of re-generating', async () => {
  let requests = 0;
  const server = http.createServer((req, res) => {
    requests++;
    res.writeHead(200, { 'Content-Type': 'application/octet-stream' });
    res.end('this is not a zip archive at all');
  });
  await new Promise((resolve) => server.listen(0, '127.0.0.1', resolve));
  try {
    const cfg = config(server, { provider: 'novelai', model: 'nai-diffusion-4-5-full' });
    await assert.rejects(
      sendMessage([{ role: 'user', content: 'a cat' }], cfg, null),
      (err) => err instanceof LLMError && err.status === 200 && /malformed image archive/.test(err.message)
    );
    assert.equal(requests, 1); // every retry would have spent Anlas
  } finally {
    server.close();
  }
});

test('gemini: catalog entries carry reference pricing', () => {
  const models = mapGeminiModels({
    models: [
      { name: 'models/gemini-2.5-pro', displayName: 'Gemini 2.5 Pro', inputTokenLimit: 1048576, supportedGenerationMethods: ['generateContent'] },
      { name: 'models/embedding-001', supportedGenerationMethods: ['embedContent'] },
      { name: 'models/some-unpriced-model', supportedGenerationMethods: ['generateContent'] },
    ],
  });
  assert.deepEqual(models.map((m) => m.id), ['gemini-2.5-pro', 'some-unpriced-model']);
  assert.deepEqual(models[0].pricing, lookupModelPricing('gemini', 'gemini-2.5-pro'));
  assert.equal(models[0].context, 1048576);
  assert.equal(models[1].pricing, null);
});

test('a rejected key is recognized per provider, including the Gemini 400', () => {
  assert.equal(isKeyRejection('openai', new LLMError('x', { status: 401 })), true);
  assert.equal(isKeyRejection('claude', new LLMError('x', { status: 403 })), true);
  assert.equal(isKeyRejection('gemini', new LLMError('x', { status: 400, body: 'API key not valid. Please pass a valid API key.' })), true);
  // Any other 400, and a 400 from another provider, is not a key problem
  assert.equal(isKeyRejection('gemini', new LLMError('x', { status: 400, body: 'Invalid page size' })), false);
  assert.equal(isKeyRejection('openai', new LLMError('x', { status: 400, body: 'API key not valid' })), false);
  assert.equal(isKeyRejection('gemini', new LLMError('x', { status: 500 })), false);
  assert.equal(isKeyRejection('gemini', new Error('network')), false);
});

test('error bodies are bounded and non-string provider messages stay readable', async () => {
  let payload = '';
  const server = http.createServer((req, res) => {
    res.writeHead(400, { 'Content-Type': 'application/json' });
    res.end(payload);
  });
  await new Promise((resolve) => server.listen(0, '127.0.0.1', resolve));
  const fail = () => sendMessage([{ role: 'user', content: 'hi' }], config(server), null).then(
    () => assert.fail('expected a rejection'),
    (err) => err
  );
  try {
    payload = JSON.stringify({ error: { message: 'm'.repeat(50_000) } });
    assert.equal((await fail()).body.length, 2000);
    payload = JSON.stringify({ error: 'plain string error' });
    assert.equal((await fail()).body, 'plain string error');
    payload = JSON.stringify({ error: { message: { code: 7, detail: 'structured' } } });
    assert.match((await fail()).body, /structured/);
    payload = JSON.stringify({ unrelated: 'x'.repeat(5000) });
    assert.equal((await fail()).body.length, 500);
  } finally {
    server.close();
  }
});

test('openrouter: Claude 4.7+ and the -latest aliases get no sampling parameters; older Claude and other vendors keep them', async () => {
  for (const id of ['anthropic/claude-opus-4.8', 'anthropic/claude-opus-4.7:batch', 'anthropic/claude-sonnet-5.5', 'anthropic/claude-fable-5.2', '~anthropic/claude-sonnet-latest']) {
    assert.equal(openRouterClaudeRejectsSampling(id), true, id);
  }
  for (const id of ['anthropic/claude-sonnet-4.6', 'anthropic/claude-sonnet-4-6', 'anthropic/claude-haiku-4.5', 'openai/gpt-4o', 'claude-opus-4-8', null]) {
    assert.equal(openRouterClaudeRejectsSampling(id), false, String(id));
  }
  const server = await startMockServer();
  try {
    const params = { top_k: 40, min_p: 0.1, repetition_penalty: 1.1, stop_sequences: ['END'] };
    const withParams = (model) => {
      const c = config(server, { model });
      return { ...c, params: { ...c.params, ...params } };
    };
    await sendMessage([{ role: 'user', content: 'hi' }], withParams('anthropic/claude-opus-4.8'), () => {});
    const lean = server.lastRequest.body;
    for (const key of ['temperature', 'top_p', 'top_k', 'min_p', 'top_a', 'repetition_penalty', 'frequency_penalty', 'presence_penalty']) {
      assert.equal(key in lean, false, key);
    }
    assert.ok(lean.max_tokens > 0);
    assert.deepEqual(lean.stop, ['END']);

    await sendMessage([{ role: 'user', content: 'hi' }], withParams('anthropic/claude-sonnet-4.6'), () => {});
    const full = server.lastRequest.body;
    assert.equal(typeof full.temperature, 'number');
    assert.equal(full.top_k, 40);
    assert.equal(full.min_p, 0.1);
  } finally {
    server.close();
  }
});

/** Send `messages` non-streaming and return the request body the provider received. */
async function sentBody(server, messages, overrides, params = {}) {
  const cfg = config(server, overrides);
  Object.assign(cfg.params, { stream_response: false }, params);
  await sendMessage(messages, cfg, null);
  return server.lastRequest.body;
}

test('continue: a model that takes no prefill is asked for the rest in a user turn', async () => {
  assert.equal(claudeRejectsPrefill('claude-sonnet-4-6'), true);
  assert.equal(claudeRejectsPrefill('claude-opus-5-5'), true);
  assert.equal(claudeRejectsPrefill('claude-fable-5-2'), true);
  assert.equal(claudeRejectsPrefill('claude-haiku-4-5-20251001'), false);
  assert.equal(claudeRejectsPrefill('claude-3-5-haiku-20241022'), false);
  assert.equal(acceptsPrefill({ provider: 'gemini', model: 'gemini-2.5-pro' }), true);
  assert.equal(acceptsPrefill({ provider: 'openrouter', model: '~anthropic/claude-sonnet-latest' }), false);
  const server = await startMockServer();
  try {
    const partial = [{ role: 'user', content: 'tell me a story' }, { role: 'assistant', content: 'Once upon' }];
    // Claude 4.6+ answers a trailing assistant message with a 400
    let body = await sentBody(server, partial, { provider: 'claude', model: 'claude-sonnet-4-6' });
    assert.deepEqual(body.messages.map((m) => m.role), ['user', 'assistant', 'user']);
    assert.equal(body.messages[1].content[0].text, 'Once upon');
    assert.match(body.messages[2].content[0].text, /Continue your previous message/);
    // Older Claude models continue a prefill in place
    body = await sentBody(server, partial, { provider: 'claude', model: 'claude-haiku-4-5-20251001' });
    assert.equal(body.messages.at(-1).role, 'assistant');
    body = await sentBody(server, partial, { provider: 'openai', model: 'gpt-4o' });
    assert.equal(body.messages.at(-1).role, 'user');
    body = await sentBody(server, partial, { model: 'anthropic/claude-opus-4.8' });
    assert.equal(body.messages.at(-1).role, 'user');
    body = await sentBody(server, partial, { model: 'meta-llama/llama-3.3-70b-instruct' });
    assert.equal(body.messages.at(-1).role, 'assistant');
    // An ordinary turn is left alone
    body = await sentBody(server, partial.slice(0, 1), { provider: 'claude', model: 'claude-sonnet-4-6' });
    assert.equal(body.messages.length, 1);
  } finally {
    server.close();
  }
});

test('claude: reasoning effort and the conversation cache breakpoint', async () => {
  assert.equal(claudeSupportsEffort('claude-sonnet-5-5'), true);
  assert.equal(claudeSupportsEffort('claude-opus-4-5-20251101'), true);
  assert.equal(claudeSupportsEffort('claude-haiku-4-5-20251001'), false);
  const server = await startMockServer();
  try {
    const turns = [
      { role: 'system', content: 'be brief' },
      { role: 'user', content: 'one' },
      { role: 'assistant', content: 'two' },
      { role: 'user', content: 'three' },
    ];
    const claude = { provider: 'claude', model: 'claude-sonnet-5-5' };
    let body = await sentBody(server, turns, claude, { reasoning_effort: 'medium' });
    assert.deepEqual(body.output_config, { effort: 'medium' });
    // The system prompt and the end of the conversation are both cached
    assert.deepEqual(body.system[0].cache_control, { type: 'ephemeral' });
    assert.deepEqual(body.messages.at(-1).content.at(-1).cache_control, { type: 'ephemeral' });
    assert.equal(body.messages[0].content[0].cache_control, undefined);
    // No model-independent "off": 'none' asks for the lowest effort
    body = await sentBody(server, turns, claude, { reasoning_effort: 'none' });
    assert.deepEqual(body.output_config, { effort: 'low' });
    body = await sentBody(server, turns, claude, { reasoning_effort: 'auto' });
    assert.equal(body.output_config, undefined);
    // A model without the effort parameter is never sent one
    body = await sentBody(server, turns, { provider: 'claude', model: 'claude-haiku-4-5-20251001' }, { reasoning_effort: 'high' });
    assert.equal(body.output_config, undefined);
    // A first turn or a one-shot request writes no conversation cache
    body = await sentBody(server, turns.slice(0, 2), claude);
    assert.equal(body.messages.at(-1).content.at(-1).cache_control, undefined);
    // OpenRouter passes the same breakpoint through for Anthropic models only
    body = await sentBody(server, turns, { model: '~anthropic/claude-sonnet-latest' });
    assert.deepEqual(body.messages[0].content[0].cache_control, { type: 'ephemeral' });
    assert.deepEqual(body.messages.at(-1).content.at(-1), { type: 'text', text: 'three', cache_control: { type: 'ephemeral' } });
    body = await sentBody(server, turns, { model: 'openai/gpt-4o' });
    assert.equal(body.messages.at(-1).content, 'three');
    // The direct OpenAI API takes an effort level on its reasoning models
    body = await sentBody(server, turns, { provider: 'openai', model: 'o4-mini' }, { reasoning_effort: 'low' });
    assert.equal(body.reasoning_effort, 'low');
    body = await sentBody(server, turns, { provider: 'openai', model: 'o4-mini' }, { reasoning_effort: 'none' });
    assert.equal(body.reasoning_effort, undefined);
    body = await sentBody(server, turns, { provider: 'openai', model: 'gpt-4o' }, { reasoning_effort: 'low' });
    assert.equal(body.reasoning_effort, undefined);
  } finally {
    server.close();
  }
});

test('attached PDFs go to each provider in its own file format', async () => {
  const server = await startMockServer();
  try {
    const dataURL = 'data:application/pdf;base64,JVBERi0=';
    const messages = [{ role: 'user', content: 'summarize this', files: [{ name: 'paper.pdf', dataURL }] }];
    const filePart = { type: 'file', file: { filename: 'paper.pdf', file_data: dataURL } };
    let body = await sentBody(server, messages, {});
    assert.deepEqual(body.messages[0].content, [{ type: 'text', text: 'summarize this' }, filePart]);
    // The free extractor is named: the default would route some models to paid OCR
    assert.deepEqual(body.plugins, [{ id: 'file-parser', pdf: { engine: 'cloudflare-ai' } }]);
    body = await sentBody(server, messages, { provider: 'openai', model: 'gpt-4o' });
    assert.deepEqual(body.messages[0].content[1], filePart);
    assert.equal(body.plugins, undefined);
    body = await sentBody(server, messages, { provider: 'claude', model: 'claude-sonnet-5-5' });
    assert.deepEqual(body.messages[0].content[0], {
      type: 'document',
      source: { type: 'base64', media_type: 'application/pdf', data: 'JVBERi0=' },
    });
    body = await sentBody(server, messages, { provider: 'gemini', model: 'gemini-2.5-pro' });
    assert.deepEqual(body.contents[0].parts.at(-1), { inline_data: { mime_type: 'application/pdf', data: 'JVBERi0=' } });
    // A provider without PDF input gets the text alone
    body = await sentBody(server, messages, { provider: 'nanogpt' });
    assert.equal(body.messages[0].content, 'summarize this');
    // No PDF, no plugin
    body = await sentBody(server, [{ role: 'user', content: 'hi' }], {});
    assert.equal(body.plugins, undefined);
  } finally {
    server.close();
  }
});

test('openai: only chat models are listed', () => {
  for (const id of ['gpt-4o', 'gpt-4o-mini', 'gpt-4.1', 'o3', 'o4-mini', 'gpt-5.1', 'chatgpt-4o-latest', 'gpt-4o-search-preview']) {
    assert.equal(isOpenAIChatModel(id), true, id);
  }
  for (const id of [
    'gpt-4o-realtime-preview', 'gpt-4o-audio-preview', 'gpt-4o-transcribe', 'gpt-4o-mini-tts', 'gpt-image-1',
    'gpt-3.5-turbo-instruct', 'text-embedding-3-small', 'whisper-1', 'dall-e-3', 'gpt-5-codex', 'o3-pro', 'o3-deep-research', 'gpt-5-pro-2025-10-06',
  ]) {
    assert.equal(isOpenAIChatModel(id), false, id);
  }
});

test('openrouter: reasoning "off" on a model that cannot turn it off falls back to the model default', async () => {
  const seen = [];
  const server = http.createServer((req, res) => {
    let body = '';
    req.on('data', (c) => (body += c));
    req.on('end', () => {
      const json = JSON.parse(body);
      seen.push(json.reasoning ?? null);
      if (json.reasoning?.effort === 'none') {
        res.writeHead(400, { 'Content-Type': 'application/json' });
        res.end(JSON.stringify({ error: { message: 'Reasoning is mandatory for this endpoint and cannot be disabled.' } }));
        return;
      }
      res.writeHead(200, { 'Content-Type': 'application/json' });
      res.end(JSON.stringify({ choices: [{ message: { content: 'thought about it' }, finish_reason: 'stop' }] }));
    });
  });
  await new Promise((resolve) => server.listen(0, '127.0.0.1', resolve));
  try {
    const cfg = config(server);
    Object.assign(cfg.params, { stream_response: false, reasoning_effort: 'none' });
    assert.equal(await sendMessage([{ role: 'user', content: 'hi' }], cfg, null), 'thought about it');
    assert.deepEqual(seen, [{ effort: 'none' }, null]); // one retry, without the setting
    // Any other 400 is still an error, reported once
    seen.length = 0;
    cfg.params.reasoning_effort = 'high';
    server.removeAllListeners('request');
    server.on('request', (req, res) => {
      req.resume();
      seen.push(1);
      res.writeHead(400, { 'Content-Type': 'application/json' });
      res.end(JSON.stringify({ error: { message: 'Reasoning is mandatory for this endpoint and cannot be disabled.' } }));
    });
    await assert.rejects(sendMessage([{ role: 'user', content: 'hi' }], cfg, null), /cannot be disabled/);
    assert.equal(seen.length, 1);
  } finally {
    server.close();
  }
});

// Last: it fills the module's live catalog, which earlier pricing tests expect empty
test('model lists: Claude reports its own context window, OpenAI takes it from the catalog', async () => {
  const index = buildLivePricingIndex([{ id: 'openai/gpt-4o', context: 128000, pricing: { inPerM: 2.5, outPerM: 10 } }]);
  assert.equal(lookupLiveContext(index, 'openai', 'gpt-4o'), 128000);
  assert.equal(lookupLiveContext(index, 'openai', 'gpt-unknown'), null);
  setFetch(async (url) => {
    const target = String(url);
    if (target.startsWith('https://openrouter.ai')) {
      return Response.json({ data: [{ id: 'openai/gpt-4o', context_length: 128000, pricing: { prompt: '0.0000025', completion: '0.00001' } }] });
    }
    if (target.includes('anthropic')) {
      return Response.json({ data: [{ id: 'claude-sonnet-5-5', display_name: 'Claude Sonnet 5.5', max_input_tokens: 1000000 }] });
    }
    return Response.json({ data: [{ id: 'gpt-4o' }, { id: 'gpt-4o-realtime-preview' }, { id: 'text-embedding-3-small' }] });
  });
  try {
    const claude = await listModels({ provider: 'claude', apiKey: 'k', baseURL: '' });
    assert.equal(claude[0].context, 1000000);
    const openai = await listModels({ provider: 'openai', apiKey: 'k', baseURL: '' });
    assert.deepEqual(openai.map((m) => m.id), ['gpt-4o']);
    assert.equal(openai[0].context, 128000);
  } finally {
    setFetch(null);
  }
});

test('a volatile block does not carry the conversation cache breakpoint: the message ahead of it does', async () => {
  const server = await startMockServer();
  try {
    // What promptBuilder sends with retrieved passages: the block sits right
    // before the newest user message and will be different next turn
    const turns = [
      { role: 'system', content: 'be brief' },
      { role: 'user', content: 'one' },
      { role: 'assistant', content: 'two' },
      { role: 'system', content: 'EXCERPTS', volatile: true },
      { role: 'user', content: 'three' },
    ];
    // Direct Claude: the excerpts ride as a block of their own in the last
    // user turn, and the breakpoint is on the reply before them
    let body = await sentBody(server, turns, { provider: 'claude', model: 'claude-sonnet-5-5' });
    assert.deepEqual(body.messages.map((m) => m.role), ['user', 'assistant', 'user']);
    assert.deepEqual(body.messages[1].content, [{ type: 'text', text: 'two', cache_control: { type: 'ephemeral' } }]);
    assert.deepEqual(body.messages[2].content, [{ type: 'text', text: 'EXCERPTS\n\nthree' }]);
    // A stable inline note ahead of the excerpts keeps its own block, so the
    // breakpoint can sit between the two
    const withNote = [...turns.slice(0, 3), { role: 'system', content: 'NOTE' }, ...turns.slice(3)];
    body = await sentBody(server, withNote, { provider: 'claude', model: 'claude-sonnet-5-5' });
    assert.deepEqual(body.messages[2].content, [
      { type: 'text', text: 'NOTE', cache_control: { type: 'ephemeral' } },
      { type: 'text', text: 'EXCERPTS\n\nthree' },
    ]);
    // Excerpts on a first turn: no conversation yet, nothing to mark
    body = await sentBody(server, [turns[0], turns[3], turns[4]], { provider: 'claude', model: 'claude-sonnet-5-5' });
    assert.ok(body.messages.every((m) => m.content.every((block) => !block.cache_control)));
    // The same through OpenRouter
    body = await sentBody(server, turns, { model: 'anthropic/claude-sonnet-4.5' });
    assert.deepEqual(body.messages[2].content, [{ type: 'text', text: 'two', cache_control: { type: 'ephemeral' } }]);
    assert.equal(body.messages[3].content, 'EXCERPTS');
    assert.equal(body.messages[4].content, 'three');
    // Other models are sent the block as an ordinary message, the flag dropped
    body = await sentBody(server, turns, { model: 'openai/gpt-4o' });
    assert.deepEqual(body.messages[3], { role: 'system', content: 'EXCERPTS' });
  } finally {
    await server.close();
  }
});

test('a prompt Gemini blocks surfaces its reason, though no candidate comes back', async () => {
  const params = { max_tokens: 10, temperature: 1, top_p: 1 };
  const blocked = { promptFeedback: { blockReason: 'PROHIBITED_CONTENT' } };
  try {
    for (const stream of [true, false]) {
      setFetch(async () => new Response(stream ? `data: ${JSON.stringify(blocked)}\n\n` : JSON.stringify(blocked)));
      let reason = null;
      const text = await sendMessage(
        [{ role: 'user', content: 'q' }],
        { provider: 'gemini', model: 'm', apiKey: 'k', params: { ...params, stream_response: stream } },
        () => {},
        { onFinishReason: (r) => (reason = r) }
      );
      assert.equal(text, '');
      assert.equal(reason, 'PROHIBITED_CONTENT');
    }
  } finally {
    setFetch(null);
  }
});

test('volatile recall on turn 1 stays out of top-level system prompt for Claude and Gemini', async () => {
  const params = { max_tokens: 10, temperature: 1, top_p: 1, stream_response: false };
  const turns = [
    { role: 'system', content: 'Base system' },
    { role: 'system', content: 'RECALLED', volatile: true },
    { role: 'user', content: 'Hello' },
  ];
  let captured = null;
  try {
    setFetch(async (_url, init) => {
      captured = JSON.parse(init.body);
      return new Response(JSON.stringify({ content: [{ type: 'text', text: 'ok' }], stop_reason: 'end_turn' }));
    });
    await sendMessage(turns, { provider: 'claude', model: 'claude-sonnet-5-5', apiKey: 'k', params });
    assert.deepEqual(captured.system, [{ type: 'text', text: 'Base system', cache_control: { type: 'ephemeral' } }]);
    assert.match(captured.messages[0].content[0].text, /RECALLED/);

    setFetch(async (_url, init) => {
      captured = JSON.parse(init.body);
      return new Response(JSON.stringify({ candidates: [{ content: { parts: [{ text: 'ok' }] }, finishReason: 'STOP' }] }));
    });
    await sendMessage(turns, { provider: 'gemini', model: 'gemini-2.5-flash', apiKey: 'k', params });
    assert.deepEqual(captured.systemInstruction, { parts: [{ text: 'Base system' }] });
    assert.match(captured.contents[0].parts[0].text, /RECALLED/);
  } finally {
    setFetch(null);
  }
});

test('Gemini extractImages skips thought: true draft images, and OpenRouter negative pricing becomes null', async () => {
  const params = { max_tokens: 10, temperature: 1, top_p: 1, stream_response: false };
  try {
    setFetch(async () =>
      new Response(
        JSON.stringify({
          candidates: [
            {
              content: {
                parts: [
                  { thought: true, inlineData: { mimeType: 'image/png', data: 'RFJBRlQ=' } },
                  { inlineData: { mimeType: 'image/png', data: 'RklOQUw=' } },
                ],
              },
              finishReason: 'STOP',
            },
          ],
        })
      )
    );
    const images = [];
    await sendMessage([{ role: 'user', content: 'draw' }], { provider: 'gemini', model: 'gemini-3-image', apiKey: 'k', params }, null, {
      onImage: (img) => images.push(img),
    });
    assert.deepEqual(images, ['data:image/png;base64,RklOQUw=']);

    setFetch(async () =>
      new Response(
        JSON.stringify({
          data: [
            { id: 'openrouter/auto', name: 'Auto', pricing: { prompt: '-1', completion: '-1' } },
            { id: 'openai/gpt-4o', name: 'GPT-4o', pricing: { prompt: '0.0000025', completion: '0.00001' } },
          ],
        })
      )
    );
    const models = await listModels({ provider: 'openrouter', apiKey: 'k' });
    assert.equal(models.find((m) => m.id === 'openrouter/auto').pricing, null);
    assert.deepEqual(models.find((m) => m.id === 'openai/gpt-4o').pricing, { inPerM: 2.5, outPerM: 10 });
  } finally {
    setFetch(null);
  }
});

test('non-streaming TimeoutError is not misclassified as malformed JSON, NovelAI empty key throws LLMError, and sseEvents bounds multi-line events', async () => {
  const params = { max_tokens: 10, temperature: 1, top_p: 1, stream_response: false };
  try {
    const timeoutErr = new DOMException('timed out', 'TimeoutError');
    setFetch(async () => ({
      ok: true,
      status: 200,
      json: async () => {
        throw timeoutErr;
      },
    }));
    await assert.rejects(
      sendMessage([{ role: 'user', content: 'hi' }], { provider: 'openai', model: 'gpt-4o', apiKey: 'k', params }),
      (err) => err === timeoutErr
    );

    await assert.rejects(
      testConnection({ provider: 'novelai', apiKey: '' }),
      (err) => err instanceof LLMError && err.status === 401
    );

    // Null body yields nothing instead of throwing TypeError
    const emptyEvents = [];
    for await (const ev of sseEvents({ body: null })) emptyEvents.push(ev);
    assert.deepEqual(emptyEvents, []);

    // Repeated multi-line data: lines without a blank line respect maxLineChars
    const huge = new ReadableStream({
      start(c) {
        for (let i = 0; i < 20; i++) c.enqueue(new TextEncoder().encode(`data: ${'x'.repeat(200)}\n`));
        c.close();
      },
    });
    await assert.rejects(
      (async () => {
        for await (const ev of sseEvents({ body: huge }, { maxLineChars: 1024 })) {
          void ev;
        }
      })(),
      (err) => err instanceof LLMError && err.retryable === false
    );
  } finally {
    setFetch(null);
  }
});
