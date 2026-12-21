// Prints, as JSON, what the page's modules and the Rust side both need: the
// locales, the provider table, the command-line agent table and a few names. build.rs runs this, so those tables keep one home (the JavaScript
// modules the page imports) and the two sides cannot drift apart.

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
    names: { APP_NAME, GITHUB_REPO, ASSISTANT_NAME },
  })
);
