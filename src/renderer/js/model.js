// The shapes the page works with, and the words for them. No code: this file
// holds JSDoc typedefs, which other modules point at with
// `@typedef {import('./model.js').Message} Message`, and a glossary. Nothing
// here is checked at run time: the page sends and receives loosely typed JSON,
// and a conversation file can come from elsewhere, so code that reads these
// shapes still guards for a missing field.
//
// ## Three vocabularies
//
// A conversation is stored in SillyTavern's chat format: a .jsonl file whose
// first line is a header and whose other lines are one message each. The
// format fixes the field names, and files written by other programs, and by
// every version of this app, have to keep reading the same. The interface
// uses its own words for the same things, and the code uses both: the stored
// name where it touches a stored field, the interface's word elsewhere.
//
//   in the file              in the interface             in the code
//   ---------------------    -------------------------    ------------------------------------
//   `mes`                    a message's text             `msg.mes`
//   `is_user`                (which side it is shown on)  `msg.is_user`
//   `send_date`              the time under a message     `msg.send_date`
//   `swipes`, `swipe_id`     alternatives of a reply,     `msg.swipes`, `swipeAt()`, `pushedSwipe`,
//                            "2 / 3", "response"          the `.swipe-bar` element
//   `authorsNote`            Conversation Instructions    `chat.metadata.authorsNote`; `instructions`
//     `{text, depth}`                                     in promptBuilder.js
//   `summary`                Compressed History           `chat.metadata.summary`
//   `character_name`         (not shown)                  always the assistant's name, which is also
//                                                         the folder: chats/Assistant/
//   `user_name`              (not shown)                  `userName()` in state.js: the `userName`
//                                                         setting, which has no control
//   `chat_metadata`          (not shown)                  kept because the format has it; never read
//
// Other pairs of words that mean one thing:
//   - "conversation" and "chat". The interface says both ("New Chat", "Delete
//     this conversation?"). In the code a `chat` is usually a loaded
//     conversation object (`state.currentChat`, `run.chat`), and `conversation`
//     the thing in the list (`state.conversations`, `openConversation(file)`);
//     the Rust side's commands are all `chats_*`.
//   - a `convo` is one entry of the conversation list (`ConversationListEntry`:
//     the header, a count, a preview), as opposed to a `chat`, which has the
//     messages.
//   - "the page" is this JavaScript, running in the window's webview; "the
//     Rust side" is everything else (src-tauri/). The page reaches it only
//     through `window.tavern` (bridge.js), and shows uploaded files from
//     `tavern://` addresses.
//   - a conversation is named by its `file`: the name of its .jsonl file in
//     chats/Assistant/, never a path. Per-conversation state in the page is
//     keyed by `convKey(file)` (state.js).

/**
 * One message of a conversation: one line of its file.
 *
 * Stored fields:
 * @typedef {object} Message
 * @property {string} name        who wrote it: the user's name at the time, or the assistant's.
 *   Read out by screen readers and written into exports; which side a message is on comes from `is_user`.
 * @property {boolean} is_user    true for the user's messages, false for the assistant's
 * @property {string} send_date   when it was sent or last regenerated, ISO 8601 (util.js `nowISO`).
 *   An imported message may have any text here, or ''.
 * @property {string} mes         the text, as Markdown. For a reply with alternatives: the one shown.
 * @property {string[]} [swipes]  the alternatives of a reply, in the order they were generated. Absent
 *   until a second one is asked for. Invariant: `mes === swipes[swipe_id]`, so whoever sets one sets both:
 *   the functions of messages.js do.
 * @property {number} [swipe_id]  the index in `swipes` of the alternative shown
 * @property {MessageExtra} [extra]  what the app keeps with a message besides its text
 * @property {boolean} [is_system]  never set by this app. A file from elsewhere may mark a line that is
 *   not part of the exchange: it is shown, but it is not sent to the model.
 *
 * In memory only (never written: messages.js `withoutStreamingFlag`, used by store.js):
 * @property {true} [__streaming]  a run is writing into this message right now
 *
 * On the copies made for a prompt only (views/chat/prompt.js `resolveAttachments`):
 * @property {ResolvedAttachment[]} [_attachments]  `extra.attachments` with their contents read back
 */

/**
 * @typedef {object} MessageExtra
 * @property {Attachment[]} [attachments]  files sent with a user message; images a reply came with
 * @property {Source[]} [sources]  on a reply: the recalled passages its prompt carried (shown under it)
 * @property {Cost} [cost]         on a reply: what it used, when cost estimates are on
 */

/**
 * A file in uploads/ that a message carries, or that is staged for the next
 * one: what `window.tavern.files.importUpload` and `saveUpload` resolve to.
 * @typedef {object} Attachment
 * @property {string} file   its name in uploads/ (made by the Rust side; never a path)
 * @property {string} name   the name the user's file had, for display
 * @property {string} mime
 * @property {'image'|'text'|'file'} kind  'image': a format providers accept as image input;
 *   'text': sent inline; 'file': anything else, PDFs included
 * @property {number} [size] in bytes (absent on an image a model generated)
 */

/**
 * An attachment as promptBuilder.js takes it: the record plus its contents,
 * as `window.tavern.files.readUpload` returns them. For a command-line agent,
 * which cannot be handed a file, images and other files are replaced by
 * `{kind: 'file', name}` (src/shared/cliAgents.js `attachmentForAgent`).
 * @typedef {object} ResolvedAttachment
 * @property {'image'|'text'|'pdf'|'file'} kind
 * @property {string} name
 * @property {string} [dataURL]  an image or a PDF, as a `data:` URL
 * @property {string} [text]     a text file's contents
 */

/**
 * A recalled passage that went into a reply's prompt (what
 * `window.tavern.memory.search` found, without its text).
 * @typedef {object} Source
 * @property {'chat'|'doc'} kind
 * @property {string} ref     the conversation's file, or the document's
 * @property {string} title
 * @property {number} seq     the message's index in its conversation, or the passage's number in its document
 */

/**
 * What a reply used (views/chat/generation.js `replyCost`).
 * @typedef {object} Cost
 * @property {string} model
 * @property {number} inTokens   prompt tokens: the provider's count, else the page's estimate
 * @property {number} outTokens
 * @property {number} [cachedTokens]      the part of `inTokens` read from the provider's prompt cache
 * @property {number} [cacheWriteTokens]  the part written to it
 * @property {number} [usd]      absent when the model's price is not known
 * @property {true} [exact]      `usd` is the provider's own charge, not an estimate
 */

/**
 * A conversation in memory: what `window.tavern.chats.load` and `create`
 * resolve to, and what `state.currentChat` and a run's `chat` are. One object
 * per opened conversation: opening it again makes a new one, unless a run is
 * writing into it, which keeps its object in use (views/chat/conversations.js).
 * @typedef {object} Conversation
 * @property {string} file              the name of its .jsonl file
 * @property {ConversationMetadata} metadata  the file's header line
 * @property {Message[]} messages       every message, oldest first; indexes into it are what a
 *   summary's `upToIndex`, a search hit and a recalled source's `seq` refer to
 * @property {number} [badLines]        on a loaded one: lines of the file that were no messages and were left out
 */

/**
 * The header line of a conversation file. The first four keys are the
 * format's and are written when the file is created; the rest are this app's
 * and are absent until used. Keys this app does not know are kept as they are.
 * @typedef {object} ConversationMetadata
 * @property {string} [user_name]       the user's name (state.js `userName`) when the conversation was started
 * @property {string} character_name    the assistant's name (the folder the file is in)
 * @property {string} create_date       ISO 8601
 * @property {object} chat_metadata     empty; part of the format
 * @property {string} [title]           absent on a new conversation: the list then shows the start of
 *   its last message. Set to the first message's opening words on the first send, then to a
 *   model-written title (views/chat/background.js), or by Rename.
 * @property {{text: string, depth: number}} [authorsNote]  the conversation's instructions: `text` is sent
 *   as a system message `depth` messages from the end (promptBuilder.js). The interface has no control
 *   for `depth`: it is 4 unless an imported file says otherwise.
 * @property {{provider: string, model: string}} [model]  the model this conversation uses, once one was
 *   picked in it; otherwise the one chosen in Settings (config.js `apiConfig`)
 * @property {{text: string, upToIndex: number}} [summary]  `text` stands in for messages [0, upToIndex)
 *   in the prompt. The messages themselves stay in the file and on screen.
 * @property {{file: string, index: number}} [branchedFrom]  the conversation and message this one was
 *   branched from
 */

/**
 * One row of the conversation list: what `window.tavern.chats.list` resolves
 * to a list of, newest first, and what `state.conversations` holds.
 * @typedef {object} ConversationListEntry
 * @property {string} file
 * @property {ConversationMetadata} metadata
 * @property {number} messageCount
 * @property {number} mtime     when the file last changed, in milliseconds since 1970
 * @property {string} preview   the start of the last message's text
 */

/**
 * What the chat view shows about a conversation's last request besides its
 * messages. Kept per conversation in memory (views/chat/session.js
 * `setNotice`), so that it shows in the conversation it is about.
 * @typedef {object} Notice
 * @property {string|null} [error]         the red banner with Retry: why the last request failed or came back empty
 * @property {string|null} [finishReason]  why the provider stopped, as it reported it; one of generation.js's
 *   `LENGTH_REASONS` shows the "cut off at the token limit" banner with Continue
 * @property {number} [trimmed]            how many messages the last prompt left out to fit the context size
 * @property {boolean} [imageTurn]         the last request went to the image model, so Retry goes there too
 */

/**
 * A reply being generated: one request to a model, from the moment the user
 * asks for it until its message is saved. A run owns its conversation object,
 * so a conversation in the background keeps receiving its reply after the
 * user has opened another. `state.runs` (state.js) holds the runs under way;
 * a conversation has at most one, and runs.js is how a run is found.
 *
 * Lifecycle (all in views/chat/generation.js):
 *   1. `generateResponse` registers the run before its first await, so that a
 *      second Send sees the conversation as busy. `msg` is the message to write
 *      into (regenerate, continue, a new alternative) or null (a new reply).
 *   2. The prompt is built. Then `msg` is set (a new reply's message is added
 *      to the conversation here) and marked `__streaming`.
 *   3. `sent` becomes true and the request leaves. From here on Stop cancels
 *      the request; before, it only has to remove the run.
 *   4. Stream events (`llm:chunk`, `llm:reasoning`, `llm:image`) find the run
 *      by `requestId` and write into `msg`; streaming.js paints what arrives.
 *   5. The run is finished exactly once, by `finishGeneration`: the request
 *      ends with an `llm:done` or `llm:error` event and, when it failed, with
 *      a rejected `send` as well; whichever comes first removes the run from
 *      `state.runs`, and the other finds it gone.
 * A run can also end without being finished: stopped or failed before its
 * message existed, its conversation deleted, or handed over to a second run
 * for the same message (a reply that was only an image placeholder is asked
 * of the image model instead).
 *
 * @typedef {object} Run
 * @property {string} requestId   the id its stream events carry
 * @property {string} file        the conversation's file
 * @property {Conversation} chat  the conversation object it writes into
 * @property {Message|null} msg   the message being written into (in `chat.messages`); null until step 2
 *   for a new reply
 * @property {object|null} configOverride  the image model's request config on an image turn, else null
 * @property {string} provider    what is asked, for the cost estimate
 * @property {string} model
 * @property {number} promptTokens  estimated size of the prompt (0 until it is built)
 * @property {boolean} [sent]     the request has left (a failure before that sent nothing)
 * @property {{inTokens?: number, outTokens?: number, cachedTokens?: number, cacheWriteTokens?: number, costUSD?: number}} [usage]
 *   what the provider reported with `llm:done`
 * @property {Promise[]} [imageTasks]  images of this reply still being saved to uploads/; the finish waits for them
 *
 * What the message was before this run, to tell what the run added and to put
 * the message back if nothing comes (`undoEmptyAttempt`):
 * @property {boolean} pushedSwipe     the run writes a new alternative, in a slot added for it
 * @property {string|null} prevMes     the text it replaced (regenerate) or continues (continue)
 * @property {string|null} prevDate    the `send_date` it replaced
 * @property {Source[]|undefined} prevSources  the `extra.sources` it replaced
 * @property {number} baseAttachments  how many attachments the message already had: a count, so that
 *   "did this run produce an image" is `attachments.length > baseAttachments`
 * @property {number} baseLength       how many characters of `mes` were already there (a continued
 *   reply's own text; 0 otherwise)
 */

export {};
