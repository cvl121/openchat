//! The two switches and `configure`, the one way they change.
//!
//! That a save of the settings from the page cannot change them, and which provider the app
//! falls back to when the agents go off, are the settings store's rules and tested in its
//! crate. What is this crate's: the switches start off, they read and write as
//! `{ enabled, dataAccess }`, and switching one on asks the user first.

use crate::support::{OFF, ON, ON_WITH_DATA, bench};
use openchat_agents::{Question, SwitchState, Switches};
use serde_json::{Value, json};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use tokio::sync::oneshot;

type Asked = Arc<Mutex<Vec<Question>>>;

/// A `confirm` that answers every question with `answer` and keeps what was asked.
fn answering(asked: &Asked, answer: bool) -> impl Fn(Question) -> std::future::Ready<bool> {
    let asked = asked.clone();
    move |what: Question| {
        asked.lock().unwrap().push(what);
        std::future::ready(answer)
    }
}

#[test]
fn the_switches_are_off_at_first() {
    assert_eq!(SwitchState::default(), SwitchState { enabled: false, data_access: false });
    assert_eq!(bench().switches.state(), SwitchState { enabled: false, data_access: false });
}

#[test]
fn the_switches_read_and_write_as_enabled_and_data_access() {
    assert_eq!(serde_json::to_value(SwitchState::default()).unwrap(), json!({ "enabled": false, "dataAccess": false }));
    let stored: SwitchState = serde_json::from_value(json!({ "enabled": true, "dataAccess": true })).unwrap();
    assert_eq!(stored, SwitchState { enabled: true, data_access: true });
}

#[test]
fn question_reaches_the_app_as_enable_or_data_access() {
    assert_eq!(serde_json::to_value(Question::DataAccess).unwrap(), json!("dataAccess"));
    assert_eq!(serde_json::to_value(Question::Enable).unwrap(), json!("enable"));
}

#[tokio::test]
async fn configure_switching_the_agents_on_asks_the_user_and_a_no_leaves_them_off() {
    let bench = bench();
    let (agents, switches) = (&bench.agents, &bench.switches);
    let asked = Asked::default();
    assert_eq!(agents.configure(&json!({ "enabled": true }), answering(&asked, false)).await.unwrap(), OFF);
    assert_eq!(*asked.lock().unwrap(), [Question::Enable]);
    assert_eq!(switches.state(), OFF);

    assert_eq!(agents.configure(&json!({ "enabled": true }), answering(&asked, true)).await.unwrap(), ON);
    assert_eq!(switches.state(), ON);
}

#[tokio::test]
async fn configure_data_access_is_a_question_of_its_own_and_a_no_leaves_the_agents_on_and_the_data_closed() {
    let bench = bench();
    let (agents, switches) = (&bench.agents, &bench.switches);
    bench.switch(true, false);
    let asked = Asked::default();
    assert_eq!(agents.configure(&json!({ "enabled": true, "dataAccess": true }), answering(&asked, false)).await.unwrap(), ON);
    assert_eq!(*asked.lock().unwrap(), [Question::DataAccess]);
    assert_eq!(agents.configure(&json!({ "enabled": true, "dataAccess": true }), answering(&asked, true)).await.unwrap(), ON_WITH_DATA);
    assert_eq!(switches.state(), ON_WITH_DATA);
}

#[tokio::test]
async fn configure_switching_off_asks_nothing_and_takes_data_access_with_it() {
    let bench = bench();
    let (agents, switches) = (&bench.agents, &bench.switches);
    bench.switch(true, true);
    let asked = Asked::default();
    assert_eq!(agents.configure(&json!({ "enabled": false, "dataAccess": true }), answering(&asked, true)).await.unwrap(), OFF);
    assert!(asked.lock().unwrap().is_empty());
    assert_eq!(switches.state(), OFF);
}

#[tokio::test]
async fn configure_only_the_value_true_switches_something_on() {
    let bench = bench();
    let agents = &bench.agents;
    let asked = Asked::default();
    // What the page sends is not trusted to be a boolean
    assert_eq!(agents.configure(&json!({ "enabled": "true", "dataAccess": 1 }), answering(&asked, true)).await.unwrap(), OFF);
    assert_eq!(agents.configure(&Value::Null, answering(&asked, true)).await.unwrap(), OFF);
    assert!(asked.lock().unwrap().is_empty());
}

#[tokio::test]
async fn configure_calls_take_turns_so_a_disable_is_not_overwritten_by_an_earlier_question_still_open() {
    let bench = bench();
    let (agents, switches) = (&bench.agents, &bench.switches);
    // Start enabled, dataAccess off
    agents.configure(&json!({ "enabled": true, "dataAccess": false }), |_| async { true }).await.unwrap();
    let (release_confirm, first_confirm) = oneshot::channel::<bool>();
    let first_confirm = Arc::new(Mutex::new(Some(first_confirm)));
    let asked = Asked::default();
    let asking = AtomicBool::new(false);
    let request = json!({ "enabled": true, "dataAccess": true });
    let enable_data = agents.configure(&request, |what: Question| {
        asked.lock().unwrap().push(what);
        asking.store(true, Ordering::SeqCst);
        let answer = first_confirm.lock().unwrap().take().expect("asked once");
        async move { answer.await.unwrap() }
    });
    // Queue a disable while the first call is waiting on confirm
    let off = json!({ "enabled": false });
    let disable = agents.configure(&off, |_| async { true });
    let release = async {
        while !asking.load(Ordering::SeqCst) {
            tokio::task::yield_now().await;
        }
        // The disable has had its chance to run by now, and has not: it is behind the dialog
        tokio::task::yield_now().await;
        assert_eq!(switches.state(), ON);
        release_confirm.send(true).unwrap();
    };
    let (enabled, final_state, ()) = tokio::join!(enable_data, disable, release);
    assert_eq!(enabled.unwrap(), ON_WITH_DATA);
    assert_eq!(final_state.unwrap(), OFF);
    assert_eq!(switches.state(), OFF);
    assert_eq!(*asked.lock().unwrap(), [Question::DataAccess]);
}
