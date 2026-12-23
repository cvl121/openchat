// Prints, as one JSON object, the tables that the page and the Rust side both use. build.rs runs
// this with Node and writes the result where src/shared.rs reads it, so each table keeps one
// home (the JavaScript module the page imports) and the two sides cannot drift apart.
//
// What is exported, and the function of src/shared.rs that hands it out:
//   locales    LOCALES of src/shared/i18n.js              locales(), for src/i18n.rs
//   providers  PROVIDERS of src/shared/providers.js       providers(), provider()
//   novelai    the NOVELAI_* tables of providers.js       novelai()
//   cliAgents  CLI_AGENTS of src/shared/cliAgents.js      cli_agents(), cli_agent()
//   names      plain strings, each with the doc comment   the constants of shared::names
//              its Rust constant gets
//
// To add a table: import it here and give it a key below, then give `Tables` in src/shared.rs a
// field of the same name (camelCase here, snake_case there), a type that matches the table's
// rows, and an accessor. To add a name: one more line under `names`, and its name in the
// `pub use shared::names::{…}` list of src/lib.rs.

import { LOCALES } from '../../../src/shared/i18n.js';
import {
  PROVIDERS,
  NOVELAI_SIZES,
  NOVELAI_SAMPLERS,
  NOVELAI_STEPS,
  NOVELAI_SCALE,
  NOVELAI_DEFAULTS,
} from '../../../src/shared/providers.js';
import { CLI_AGENTS } from '../../../src/shared/cliAgents.js';
import { APP_NAME, GITHUB_REPO } from '../../../src/shared/appInfo.js';
import { ASSISTANT_NAME } from '../../../src/shared/assistant.js';

// A name and the doc comment of the Rust constant it becomes.
const name = (value, doc) => ({ value, doc });

process.stdout.write(
  JSON.stringify({
    locales: LOCALES,
    providers: PROVIDERS,
    novelai: {
      sizes: NOVELAI_SIZES,
      samplers: NOVELAI_SAMPLERS,
      steps: NOVELAI_STEPS,
      scale: NOVELAI_SCALE,
      defaults: NOVELAI_DEFAULTS,
    },
    cliAgents: CLI_AGENTS,
    names: {
      APP_NAME: name(
        APP_NAME,
        'The product name, as it is shown to the user and sent to providers (`src/shared/appInfo.js`).'
      ),
      GITHUB_REPO: name(
        GITHUB_REPO,
        'The GitHub repository (`owner/name`) that releases are published from (`src/shared/appInfo.js`).'
      ),
      ASSISTANT_NAME: name(
        ASSISTANT_NAME,
        'The name of the built-in assistant, which is also the name of the folder under `chats/` that ' +
          'holds every conversation (`src/shared/assistant.js`).'
      ),
    },
  })
);
