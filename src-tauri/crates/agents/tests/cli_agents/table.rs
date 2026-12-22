//! The agent table (`src/shared/cliAgents.js`), as this side reads it.

use openchat_core::shared::{cli_agents, is_cli_agent, providers};

#[test]
fn the_agent_table_shares_no_id_with_a_provider_and_every_row_is_complete() {
    for (id, agent) in cli_agents() {
        assert!(!providers().contains_key(id), "{id} is also an API provider");
        assert!(!agent.requires_key);
        assert!(
            !agent.label.is_empty() && !agent.command.is_empty() && !agent.sign_in.is_empty() && agent.home_url.starts_with("https://")
        );
        assert!(agent.context > 0);
    }
}

#[test]
fn is_cli_agent_knows_the_ids_of_the_table_and_no_other() {
    assert!(is_cli_agent("claude-code"));
    assert!(is_cli_agent("codex-cli"));
    assert!(!is_cli_agent("claude"));
    assert!(!is_cli_agent("toString"));
    // An id is text on this side; one that is not text never gets this far (see
    // `send_message_a_provider_that_is_not_text_is_not_an_agent`)
    assert!(!is_cli_agent(""));
}
