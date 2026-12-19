// Recall, renderer side: what to look up for a conversation's newest
// question, and how a passage that was found reads in the prompt. The search
// itself runs on the Rust side (src-tauri/crates/memory). No DOM in here.

/** Below this many characters a question is searched together with the one before it. */
export const SHORT_QUESTION = 60;

/**
 * The text to search for, given the part of the chat the prompt carries
 * ([{ is_user, is_system, mes }]): the newest user message, and, when that
 * one is short, the user message before it as well. "And for Python?" names
 * its subject in the question before it. Empty when there is nothing to ask
 * about.
 */
export function recallQuery(history) {
  const questions = history.filter((m) => m.is_user && !m.is_system && typeof m.mes === 'string' && m.mes.trim());
  const question = questions.at(-1)?.mes.trim();
  if (!question) return '';
  return question.length < SHORT_QUESTION && questions.length > 1 ? `${questions.at(-2).mes.trim()}\n${question}` : question;
}

/**
 * A recalled passage as the model reads it: { label, text }. The label says
 * where it is from; a conversation passage is laid out as the exchange it
 * was part of, question first. These lines go to the model, so they are
 * English whatever the UI language.
 */
export function recalledForPrompt(passage, currentFile) {
  if (passage.kind === 'doc') return { label: `From the document "${passage.title}"`, text: passage.text };
  const day = passage.date ? ` (${passage.date.slice(0, 10)})` : '';
  const label =
    passage.ref === currentFile
      ? `Earlier in this conversation${day}`
      : `From the earlier conversation "${passage.title}"${day}`;
  const said = (role, text) => `${role === 'user' ? 'User' : 'Assistant'}: ${text}`;
  const lines = [said(passage.role, passage.text)];
  if (passage.context) {
    const other = said(passage.context.role, passage.context.text);
    if (passage.context.role === 'user') lines.unshift(other);
    else lines.push(other);
  }
  return { label, text: lines.join('\n') };
}

/** The sources of a reply as shown under it: one entry per conversation or document. */
export function distinctSources(sources) {
  const seen = new Set();
  const out = [];
  for (const source of Array.isArray(sources) ? sources : []) {
    if (!source || typeof source.ref !== 'string') continue;
    const key = `${source.kind}:${source.ref}`;
    if (seen.has(key)) continue;
    seen.add(key);
    out.push(source);
  }
  return out;
}
