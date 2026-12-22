//! The worker: the one thread that brings the index up to date, and how the rest of the
//! crate asks it to and waits for it.
//!
//! Syncing runs on a thread of its own so that `Memory::schedule_sync` returns at once, and
//! so that `Memory::recall` can stop waiting for a long catch-up and search what there is.
//! The thread is started at the first request and ends at `Memory::close`; one that has ended
//! is started again by the next request.
//!
//! # The protocol
//!
//! Everything is in [`Jobs`], behind the lock `Inner::jobs`; `Inner::changed` is signalled at
//! every change.
//!
//! - **Asking.** A caller counts itself in: `requested` goes up by one for a sync, `rebuilds`
//!   for a rebuild. The new value of the counter is its [`Ticket`].
//! - **Running.** The worker runs while `requested > served` or `rebuilds > rebuilds_served`.
//!   A run is one pass over the files (`sync_pass`), after deleting the index when a rebuild
//!   is owed. It does not hold the lock while it runs, so requests keep coming in.
//! - **Folding.** A request made during a run may be about a file the run had already passed,
//!   so the run cannot answer it. But one more run answers all such requests together, however
//!   many there are: that is the follow-up run. The worker repeats it until a run ends with
//!   no new request.
//! - **Answering.** Then `served` moves up to the requests the runs covered, and an
//!   [`Answer`] is added with the outcome. A ticket is answered once the counter it belongs
//!   to has reached its number, and its outcome is that of the first answer that reached it.
//!   The last 16 answers are kept, because several runs can finish between the moment a
//!   caller is woken and the moment it looks, and it must get the outcome of its own run.
//! - **Two counters.** A sync and a rebuild are counted apart because a sync cannot answer a
//!   rebuild, and because a rebuild asked for during a run is not folded into a follow-up
//!   run: it starts over with an empty index. The syncs the finished runs covered are
//!   answered then; those requested during the last run are left for the rebuild to answer.
//! - **The timer.** `Memory::schedule_sync` sets `due`. When that time comes the worker
//!   counts one more request itself, marked `timed`: nobody waits for it, so its failure is
//!   written to the log instead of being returned.
//! - **Stopping.** `Memory::close` sets the worker's `stop` flag and answers everyone who is
//!   waiting with "Memory was closed". The worker looks at the flag after every wait, between
//!   two files and after every run, and once it is set it answers nobody.
//!
//! The lock on `jobs` is never held together with the lock on the index (`state.rs`).

use crate::Memory;
use crate::error::{IndexError, IndexResult};
use crate::state::Inner;
use openchat_core::sync::lock;
use std::collections::VecDeque;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, PoisonError};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

/// The thread that syncs, and the flag that tells it to end.
struct Worker {
    handle: JoinHandle<()>,
    stop: Arc<AtomicBool>,
}

/// What has been asked of the worker, and what it has answered.
#[derive(Default)]
pub(crate) struct Jobs {
    /// Calls for a sync so far, and how many of them a finished run has answered.
    requested: u64,
    served: u64,
    /// The same for rebuilds.
    rebuilds: u64,
    rebuilds_served: u64,
    /// A sync is under way.
    running: bool,
    /// When the scheduled sync is to start.
    due: Option<Instant>,
    /// The timer asked for the run: nobody waits for it, so its failure is logged.
    timed: bool,
    /// How the last few runs went, oldest first.
    answers: VecDeque<Answer>,
    worker: Option<Worker>,
}

/// How a run went, and which calls it answers: those up to these numbers.
struct Answer {
    served: u64,
    rebuilds_served: u64,
    outcome: IndexResult<usize>,
}

impl Jobs {
    /// Whether a sync is under way, or has been asked for and is about to be.
    fn pending(&self) -> bool {
        self.running || self.requested > self.served || self.rebuilds > self.rebuilds_served
    }

    /// Everything asked for so far, a rebuild included, is answered with `outcome`.
    fn answer_all(&mut self, outcome: IndexResult<usize>) {
        self.served = self.requested;
        self.rebuilds_served = self.rebuilds;
        self.answer(outcome);
    }

    /// Note how the run went that brought `served` and `rebuilds_served` to where they are.
    fn answer(&mut self, outcome: IndexResult<usize>) {
        // A caller reads its answer as soon as it wakes: a few are plenty to keep
        if self.answers.len() >= 16 {
            self.answers.pop_front();
        }
        self.answers.push_back(Answer { served: self.served, rebuilds_served: self.rebuilds_served, outcome });
    }

    /// The outcome of the run that answered `ticket`, once there is one. (`Ok(0)` for a
    /// ticket answered so long ago that its answer is no longer kept.)
    fn answer_to(&self, ticket: Ticket) -> Option<IndexResult<usize>> {
        let (answered, by) = match ticket {
            Ticket::Sync(number) => (self.served >= number, self.answers.iter().find(|answer| answer.served >= number)),
            Ticket::Rebuild(number) => {
                (self.rebuilds_served >= number, self.answers.iter().find(|answer| answer.rebuilds_served >= number))
            }
        };
        answered.then(|| by.map_or(Ok(0), |answer| answer.outcome.clone()))
    }
}

/// A request made of the worker, to wait for: which counter it was counted in, and the
/// number it got there.
#[derive(Clone, Copy)]
pub(crate) enum Ticket {
    /// The n-th call for a sync.
    Sync(u64),
    /// The n-th call for a rebuild.
    Rebuild(u64),
}

impl Memory {
    /// Ask the worker for a sync (or a rebuild), starting it if need be.
    pub(crate) fn ask(&self, rebuild: bool) -> Ticket {
        let mut jobs = lock(&self.inner.jobs);
        let ticket = if rebuild {
            // A rebuild syncs everything anyway
            jobs.due = None;
            jobs.rebuilds += 1;
            Ticket::Rebuild(jobs.rebuilds)
        } else {
            jobs.requested += 1;
            Ticket::Sync(jobs.requested)
        };
        self.ensure_worker(&mut jobs);
        self.inner.changed.notify_all();
        ticket
    }

    /// Wait until the worker has answered `ticket`, for `limit` at most. None
    /// when it has not by then: the run goes on in the background.
    pub(crate) fn wait(&self, ticket: Ticket, limit: Option<Duration>) -> Option<IndexResult<usize>> {
        let deadline = limit.map(|limit| Instant::now() + limit);
        let mut jobs = lock(&self.inner.jobs);
        loop {
            if let Some(outcome) = jobs.answer_to(ticket) {
                return Some(outcome);
            }
            jobs = match deadline {
                None => self.inner.changed.wait(jobs).unwrap_or_else(PoisonError::into_inner),
                Some(deadline) => {
                    let left = deadline.saturating_duration_since(Instant::now());
                    if left.is_zero() {
                        return None;
                    }
                    self.inner.changed.wait_timeout(jobs, left).unwrap_or_else(PoisonError::into_inner).0
                }
            };
        }
    }

    /// Have the worker sync in `delay` from now, with nobody waiting for it. A call replaces
    /// the one before it.
    pub(crate) fn schedule(&self, delay: Duration) {
        let mut jobs = lock(&self.inner.jobs);
        jobs.due = Some(Instant::now() + delay);
        self.ensure_worker(&mut jobs);
        self.inner.changed.notify_all();
    }

    /// End the worker thread and wait until it has ended. A sync under way stops after the
    /// file it is on; whoever waits for one is told it did not finish.
    pub(crate) fn stop_worker(&self) {
        let worker = {
            let mut jobs = lock(&self.inner.jobs);
            let worker = jobs.worker.take();
            if let Some(worker) = &worker {
                worker.stop.store(true, Ordering::SeqCst);
            }
            // Whoever waits for a run is answered here: the worker, once told to stop, answers nobody
            if jobs.pending() {
                jobs.answer_all(Err(IndexError::closed()));
            }
            jobs.running = false;
            jobs.due = None;
            jobs.timed = false;
            self.inner.changed.notify_all();
            worker
        };
        if let Some(worker) = worker {
            let _ = worker.handle.join();
        }
    }

    /// Start the worker thread unless it is running. When it cannot be started, everything
    /// asked for is answered with that failure.
    fn ensure_worker(&self, jobs: &mut Jobs) {
        if jobs.worker.as_ref().is_some_and(|worker| !worker.handle.is_finished()) {
            return;
        }
        let stop = Arc::new(AtomicBool::new(false));
        let (inner, flag) = (self.inner.clone(), stop.clone());
        match thread::Builder::new().name("openchat-memory".to_owned()).spawn(move || work(&inner, &flag)) {
            Ok(handle) => jobs.worker = Some(Worker { handle, stop }),
            Err(err) => {
                // Nobody will run what was asked for: say so instead of letting the callers wait
                jobs.answer_all(Err(IndexError::new(err.to_string())));
                jobs.due = None;
            }
        }
    }
}

impl Inner {
    /// Whether a sync is under way, or has been asked for and is about to be.
    pub(crate) fn is_indexing(&self) -> bool {
        lock(&self.jobs).pending()
    }
}

/// The syncing thread: waits for a call (or for the scheduled time), runs,
/// answers, and waits again, until `stop`.
fn work(inner: &Inner, stop: &AtomicBool) {
    let mut jobs = lock(&inner.jobs);
    loop {
        loop {
            if stop.load(Ordering::SeqCst) {
                return;
            }
            if jobs.due.is_some_and(|due| Instant::now() >= due) {
                // The scheduled time has come: one more call for a sync, from nobody who waits
                jobs.due = None;
                jobs.requested += 1;
                jobs.timed = true;
            }
            if jobs.requested > jobs.served || jobs.rebuilds > jobs.rebuilds_served {
                break;
            }
            jobs = match jobs.due {
                Some(due) => {
                    inner
                        .changed
                        .wait_timeout(jobs, due.saturating_duration_since(Instant::now()))
                        .unwrap_or_else(PoisonError::into_inner)
                        .0
                }
                None => inner.changed.wait(jobs).unwrap_or_else(PoisonError::into_inner),
            };
        }

        jobs.running = true;
        let rebuilds = jobs.rebuilds;
        let mut wipe = rebuilds > jobs.rebuilds_served;
        let rebuilding = wipe;
        let mut total: IndexResult<usize> = Ok(0);
        let mut upto;
        loop {
            upto = jobs.requested;
            drop(jobs);
            let run = catch_unwind(AssertUnwindSafe(|| inner.run(wipe, stop))).unwrap_or_else(|_| {
                // Whatever it was in the middle of, the index is opened afresh
                // the next time, and whoever waits is told instead of left waiting
                *lock(&inner.db) = None;
                Err(IndexError::new("indexing stopped unexpectedly"))
            });
            wipe = false;
            jobs = lock(&inner.jobs);
            if stop.load(Ordering::SeqCst) {
                // close() has answered whoever was waiting
                return;
            }
            total = total.and_then(|sum| run.map(|changed| sum + changed));
            // Calls made while a run was under way are folded into one
            // follow-up run. A rebuild is not: it starts over, below.
            if total.is_err() || jobs.requested == upto || jobs.rebuilds > rebuilds {
                break;
            }
        }
        jobs.running = false;
        // A failure is everyone's who was waiting. Otherwise, when a rebuild has
        // been asked for meanwhile, the calls that came in during the last run
        // are left to the rebuild.
        jobs.served = if total.is_ok() && jobs.rebuilds > rebuilds { upto } else { jobs.requested };
        if rebuilding {
            jobs.rebuilds_served = rebuilds;
        }
        if std::mem::take(&mut jobs.timed)
            && let Err(err) = &total
        {
            eprintln!("[memory] sync failed: {err}");
        }
        jobs.answer(total);
        inner.changed.notify_all();
    }
}
