//! The app shares one `CliAgents` between the threads of its runtime.

use crate::support::{bench, hi, messages};
use openchat_agents::{CliAgents, SendError};
use openchat_core::{CancellationToken, ReplyCallbacks};
use serde_json::json;

#[test]
fn the_agents_can_be_shared_between_threads_and_a_request_awaited_on_any_of_them() {
    fn shared<T: Send + Sync>() {}
    shared::<CliAgents>();
    shared::<SendError>();
    // A request can be awaited on any thread of the runtime
    fn sendable<T: Send>(_: T) {}
    let bench = bench();
    let (messages, config, callbacks, cancel) = (messages(hi()), json!({}), ReplyCallbacks::default(), CancellationToken::new());
    sendable(bench.agents.send_message(&messages, &config, &callbacks, &cancel));
    sendable(bench.agents.status());
    sendable(bench.agents.test_connection(&config));
    sendable(bench.agents.configure(&config, |_| async { true }));
}
