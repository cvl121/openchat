//! The end-to-end harness's way into the app (tests/e2e/harness.js). Only in
//! a build made with `--features e2e`; a build that is shipped has none of
//! this.
//!
//! A loopback port, announced on stderr, that takes one JSON object per line:
//!   { "id": 1, "op": "eval", "expression": "…" }  run in the window, awaited
//!   { "id": 2, "op": "mint", "path": "…" }        accept the path as picked by the user
//!   { "id": 3, "op": "quit" }                     leave, as the menu's Quit does
//! and answers each with { "id", "ok": true, "value" } or { "id", "ok": false, "error" }.
//! The webview has no remote debugging protocol on every platform; this is
//! the part of one the tests need.

use crate::state::AppState;
use crate::window::main_window;
use serde_json::{Value, json};
use std::collections::HashMap;
use std::io::{BufRead, BufReader, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::mpsc::{Sender, channel};
use std::sync::{Mutex, OnceLock};
use tauri::{AppHandle, Manager};

/// Runs in the page before its own scripts: how an evaluated expression's
/// result finds its way back.
pub const PAGE_SCRIPT: &str = r#"
window.__e2e = async (id, run) => {
  let answer;
  try {
    const value = await run();
    answer = { id, ok: true, value: value === undefined ? null : JSON.parse(JSON.stringify(value)) };
  } catch (err) {
    answer = { id, ok: false, error: String(err && err.stack ? err.stack : err) };
  }
  window.__TAURI_INTERNALS__.invoke('e2e_result', { answer });
};
"#;

static WAITING: OnceLock<Mutex<HashMap<u64, Sender<Value>>>> = OnceLock::new();

fn waiting() -> &'static Mutex<HashMap<u64, Sender<Value>>> {
    WAITING.get_or_init(Default::default)
}

/// The page's answer to an evaluation.
#[tauri::command]
pub fn e2e_result(answer: Value) {
    let id = answer["id"].as_u64().unwrap_or(0);
    if let Some(reply) = waiting().lock().unwrap().remove(&id) {
        let _ = reply.send(answer);
    }
}

fn evaluate(app: &AppHandle, id: u64, expression: &str) -> Value {
    let Some(window) = main_window(app) else { return json!({ "id": id, "ok": false, "error": "The app has no window" }) };
    let (reply, answer) = channel();
    waiting().lock().unwrap().insert(id, reply);
    let script = format!("window.__e2e({id}, async () => ({expression}));");
    if let Err(err) = window.eval(script) {
        waiting().lock().unwrap().remove(&id);
        return json!({ "id": id, "ok": false, "error": err.to_string() });
    }
    answer.recv_timeout(std::time::Duration::from_secs(60)).unwrap_or_else(|_| {
        waiting().lock().unwrap().remove(&id);
        json!({ "id": id, "ok": false, "error": "The page did not answer" })
    })
}

fn serve(app: AppHandle, stream: TcpStream) {
    let Ok(mut out) = stream.try_clone() else { return };
    for line in BufReader::new(stream).lines() {
        let Ok(line) = line else { return };
        let Ok(request) = serde_json::from_str::<Value>(&line) else { continue };
        let id = request["id"].as_u64().unwrap_or(0);
        let answer = match request["op"].as_str() {
            Some("eval") => evaluate(&app, id, request["expression"].as_str().unwrap_or("null")),
            Some("mint") => {
                let path = request["path"].as_str().unwrap_or_default();
                app.state::<AppState>().picked.mint(std::path::Path::new(path));
                json!({ "id": id, "ok": true, "value": path })
            }
            Some("quit") => {
                crate::quit(&app);
                json!({ "id": id, "ok": true, "value": null })
            }
            _ => json!({ "id": id, "ok": false, "error": "Unknown op" }),
        };
        if writeln!(out, "{answer}").is_err() {
            return;
        }
    }
}

/// Bind the loopback control port, announce it on stderr, and spawn the accept loop.
pub fn start(app: &AppHandle) {
    let listener = TcpListener::bind("127.0.0.1:0").expect("a loopback port for the tests");
    let port = listener.local_addr().expect("the port").port();
    let app = app.clone();
    std::thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            let app = app.clone();
            std::thread::spawn(move || serve(app, stream));
        }
    });
    eprintln!("E2E listening on 127.0.0.1:{port}");
}
