// What is sent for one reply: the conversation as messages for the model
// (promptBuilder.js does the assembling), with the passages recalled for the
// question, attachments read back from disk, and the context size the model
// allows.

import {
  ASSISTANT_CHARACTER,
  PROVIDERS,
  chatSystemPrompt,
  devLog,
  knownModelContext,
  knownModelPricing,
  rememberModelContext,
  rememberModelPricing,
  state,
  userName,
  isCliAgent,
} from '../../state.js';
import { buildMessages } from '../../promptBuilder.js';
import { estimateTokens } from '../../util.js';
import { recallQuery, recalledForPrompt } from '../../recall.js';
import { attachmentForAgent } from '../../../../shared/cliAgents.js';

// Prompt-ready upload contents, LRU-capped: image entries are base64 data
// URLs that can run tens of MB each, so an unbounded cache leaks memory over
// a long session. Map iteration order doubles as recency (see resolveAttachments).
const resolvedUploads = new Map(); // upload file -> {kind, dataURL?|text?} for prompt building

const RESOLVED_UPLOADS_MAX = 32;

/**
 * Copy history messages, resolving upload attachments into prompt-ready data
 * (images → data URLs, text files → contents). Cached per upload file.
 * Messages that cannot survive context trimming skip resolution entirely:
 * reading and base64-encoding images that will be dropped costs disk reads,
 * IPC copies, and LRU churn on every send. Twice the window is a conservative
 * bound — attachments only ever ADD tokens, so anything past it is trimmed
 * either way.
 *
 * `forAgent` is set when the reply comes from a command-line agent
 * ({ readable }: whether it may read the uploads folder). A program cannot be
 * handed an image or a PDF: those are named instead (see attachmentForAgent),
 * and only text files are read and inlined.
 */
async function resolveAttachments(messages, contextSize = 0, forAgent = null) {
  let cutoff = 0; // oldest index whose attachments still get resolved
  if (contextSize > 0) {
    let tokens = 0;
    cutoff = messages.length;
    while (cutoff > 0 && tokens < contextSize * 2) {
      tokens += estimateTokens(messages[cutoff - 1].mes ?? '');
      cutoff--;
    }
  }
  const out = [];
  for (let i = 0; i < messages.length; i++) {
    const m = messages[i];
    const attachments = m.extra?.attachments;
    if (!attachments?.length || i < cutoff) {
      out.push(m);
      continue;
    }
    const resolved = [];
    for (const a of attachments) {
      if (forAgent && a.kind !== 'text') {
        resolved.push(attachmentForAgent(a, forAgent.readable));
        continue;
      }
      let data = resolvedUploads.get(a.file);
      if (data) {
        resolvedUploads.delete(a.file); // re-insert below to mark most-recently-used
      } else {
        try {
          data = await window.tavern.files.readUpload(a.file);
        } catch {
          data = { kind: a.kind }; // missing file → name-only mention
        }
      }
      resolvedUploads.set(a.file, data);
      if (resolvedUploads.size > RESOLVED_UPLOADS_MAX) {
        resolvedUploads.delete(resolvedUploads.keys().next().value); // evict least-recently-used
      }
      resolved.push({ ...a, ...data });
    }
    out.push({ ...m, _attachments: resolved });
  }
  return out;
}

// Models whose pricing was looked up but not found this session, so an
// unpriced model (custom server) doesn't refetch the list on every send
const pricingChecked = new Set(); // "provider|model"

// Models whose context size was asked for this session. A cached 0 ("the
// provider reports none") is asked about once more per session: it may date
// from a version that could not read the size for this provider, and left
// alone it pins a 200,000-token model to the small manual context size.
const contextChecked = new Set(); // "provider|model"

/**
 * Effective context size for this request. Auto mode uses the model's
 * advertised max context; the first send with an unknown model fetches the
 * provider's model list once and the answer is cached (0 = the provider
 * doesn't report one), so later sends resolve synchronously. Falls back to
 * the manual context_size, where 0 means unlimited. The same fetch also
 * caches the model's pricing for cost estimates.
 */
export async function resolveContextSize(config) {
  const p = config.params;
  const key = `${config.provider}|${config.model}`;
  let known = knownModelContext(config.provider, config.model);
  const needContext = p.context_size_auto && (known === undefined || (known === 0 && !contextChecked.has(key)));
  const needPricing =
    state.settings.showCostEstimates &&
    !knownModelPricing(config.provider, config.model) &&
    !pricingChecked.has(key);
  if (needContext || needPricing) {
    try {
      const models = await window.tavern.llm.models(config);
      const found = models.find((m) => m.id === config.model);
      if (found || known === undefined) {
        rememberModelContext(config.provider, config.model, found?.context ?? 0);
        known = knownModelContext(config.provider, config.model) ?? 0;
      }
      contextChecked.add(key);
      if (found?.pricing) rememberModelPricing(config.provider, config.model, found.pricing);
      pricingChecked.add(key);
    } catch {
      known = known ?? 0; // offline / unlistable server — retry next send, use manual for now
    }
  }
  if (!p.context_size_auto) return p.context_size;
  return known > 0 ? known : p.context_size;
}

/**
 * Assemble the prompt for a conversation: compressed messages as their
 * summary, the verbatim tail with attachments resolved, and the system
 * prompt and conversation instructions around it.
 * `historyUpTo` bounds the history (exclusive) for regenerate/continue.
 */
export async function buildChatPrompt({ chat, config, historyUpTo = null, stats = {}, continuation = false, recall = true }) {
  const summary = chat.metadata.summary?.text ?? '';
  const summaryStart = Math.min(chat.metadata.summary?.upToIndex ?? 0, chat.messages.length);
  const fullHistory = historyUpTo === null ? chat.messages : chat.messages.slice(0, historyUpTo);
  const history = fullHistory.slice(Math.min(summaryStart, fullHistory.length));
  const forAgent = isCliAgent(config.provider) ? { readable: state.settings.cliAgents?.dataAccess === true } : null;
  const chatHistory = await resolveAttachments(history.filter((m) => !m.__streaming), config.params.context_size, forAgent);
  const passages = recall ? await recallPassages(chat, history, summaryStart) : [];
  const messages = buildMessages({
    character: ASSISTANT_CHARACTER.card.data,
    chatHistory,
    userName: userName(),
    systemPromptOverride: chatSystemPrompt(),
    authorsNote: chat.metadata.authorsNote?.text ?? '',
    authorsNoteDepth: chat.metadata.authorsNote?.depth ?? 4,
    summary,
    contextSize: config.params.context_size,
    maxResponseTokens: config.params.max_tokens,
    // History goes out as typed: "{{user}}" in a question about templates is
    // the user's own text, not a placeholder to fill in
    substituteHistory: false,
    continuation,
    pdfInput: !!PROVIDERS[config.provider]?.pdfInput,
    retrieved: passages.map((passage) => recalledForPrompt(passage, chat.file)),
    stats,
  });
  // What actually went into the prompt (a passage that did not fit is not a source)
  stats.sources = (stats.retrievedKept ?? []).map((i) => {
    const { kind, ref, title, seq } = passages[i];
    return { kind, ref, title, seq };
  });
  return messages;
}

const RECALL_LIMIT = 6;

/**
 * Passages for the conversation's newest question, best first. `history` is
 * the part of the chat the prompt carries, starting at index `historyStart`:
 * those messages are not looked up again. Recall is an extra: any failure
 * leaves the send as it was without it.
 */
async function recallPassages(chat, history, historyStart) {
  const memory = state.settings.memory;
  if (!memory?.enabled || (!memory.conversations && !memory.documents)) return [];
  const query = recallQuery(history);
  if (!query) return [];
  try {
    return await window.tavern.memory.search({
      query,
      conversations: !!memory.conversations,
      documents: !!memory.documents,
      exclude: { file: chat.file, fromSeq: historyStart },
      limit: RECALL_LIMIT,
    });
  } catch (err) {
    devLog('WARN', `recall skipped: ${err.message}`);
    return [];
  }
}
