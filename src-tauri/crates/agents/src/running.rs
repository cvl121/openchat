//! The programs that are running, and how one is ended.
//!
//! A program runs for one reply. While it does, the way to stop it is on a list
//! ([`RunningPrograms`]), so that the app can stop every one of them when it quits
//! ([`RunningPrograms::kill_all`]). A request that is stopped or given up hands its program to
//! [`end_in_background`] and is over at once; the program is asked to end, and ended the hard
//! way if it is still there after [`KILL_GRACE`].

use crate::program::{Child, Killer, Signal};
use openchat_core::sync::lock;
use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::io::AsyncRead;

/// A program told to stop that is still running after this long is ended the hard way.
pub const KILL_GRACE: Duration = Duration::from_millis(3000);

type Live = Arc<Mutex<HashMap<u64, Arc<dyn Killer>>>>;

/// The programs that are running now: for each, the way to stop it.
#[derive(Default)]
pub(crate) struct RunningPrograms {
    live: Live,
    /// The number the next program is listed under.
    next_child: AtomicU64,
}

/// A running program's place in the list of them: taken out when this is
/// dropped, however the request that started the program ends.
pub(crate) struct LiveEntry {
    live: Live,
    id: u64,
}

impl Drop for LiveEntry {
    fn drop(&mut self) {
        lock(&self.live).remove(&self.id);
    }
}

impl RunningPrograms {
    /// List a program that has just been started. It is on the list for as long as the
    /// returned entry lives.
    pub(crate) fn add(&self, killer: Arc<dyn Killer>) -> LiveEntry {
        let id = self.next_child.fetch_add(1, Ordering::Relaxed);
        lock(&self.live).insert(id, killer);
        LiveEntry { live: self.live.clone(), id }
    }

    /// Stop every running program (called when the app quits): each is asked
    /// to end, and ended the hard way if it is still there after the grace
    /// period. The second step needs this process to still be alive by then.
    pub(crate) fn kill_all(&self) {
        let killers: Vec<Arc<dyn Killer>> = lock(&self.live).drain().map(|(_, killer)| killer).collect();
        if killers.is_empty() {
            return;
        }
        for killer in &killers {
            killer.kill(Signal::Term);
        }
        let force = move || killers.iter().for_each(|killer| killer.kill(Signal::Kill));
        match tokio::runtime::Handle::try_current() {
            Ok(runtime) => {
                runtime.spawn(async move {
                    tokio::time::sleep(KILL_GRACE).await;
                    force();
                });
            }
            // Called from outside the runtime (a quit handler): a thread keeps the time
            Err(_) => {
                std::thread::spawn(move || {
                    std::thread::sleep(KILL_GRACE);
                    force();
                });
            }
        }
    }
}

/// Read and throw away, to the end.
pub(crate) async fn drain(mut stream: Box<dyn AsyncRead + Send + Unpin>) {
    let _ = tokio::io::copy(&mut stream, &mut tokio::io::sink()).await;
}

/// The rest of a program's life after its request is over (stopped, or given
/// up): asked to end now, ended the hard way if it is still there after the
/// grace period. What it still says is read and thrown away, so that it is
/// not left stuck writing to a pipe nobody reads.
pub(crate) fn end_in_background(child: Child, entry: LiveEntry) {
    let Child { stdin, stdout, stderr, killer, mut exit } = child;
    killer.kill(Signal::Term);
    tokio::spawn(async move {
        let _entry = entry;
        drop(stdin);
        let gone = async {
            tokio::select! {
                _ = &mut exit => return,
                _ = tokio::time::sleep(KILL_GRACE) => {}
            }
            killer.kill(Signal::Kill);
            let _ = exit.await;
        };
        let reading = async {
            tokio::join!(drain(stdout), drain(stderr));
            std::future::pending::<()>().await
        };
        tokio::select! {
            _ = gone => {}
            _ = reading => {}
        }
    });
}
