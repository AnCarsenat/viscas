//! Background work (plot rendering, feature analysis) on a small pool of
//! std threads.
//!
//! Tasks carry the [`CancelToken`] of the job they belong to. The queue is
//! a mutex-protected deque: submitting drops every queued task whose job
//! was cancelled (so superseded jobs never pile up), workers skip
//! cancelled tasks, and shutdown stops workers before their next task.
//! Results travel on `mpsc` channels the UI thread drains without blocking
//! — no async runtime, no glib.

use std::collections::VecDeque;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::{Arc, Condvar, Mutex, PoisonError};
use std::thread::JoinHandle;

use viscas_plot::CancelToken;

use crate::plot::{PlotLayer, ViewportId};

/// A finished node of a plot job.
#[derive(Clone, Debug)]
pub struct PlotResult {
    pub viewport: ViewportId,
    pub generation: u64,
    /// Revision of the node the layer was compiled at.
    pub revision: u64,
    pub view: viscas_plot::View,
    pub layer: PlotLayer,
}

type Task = Box<dyn FnOnce() + Send>;

#[derive(Default)]
struct Queue {
    tasks: VecDeque<(CancelToken, Task)>,
    shutdown: bool,
}

#[derive(Default)]
struct Shared {
    queue: Mutex<Queue>,
    wake: Condvar,
    /// Token of the task each worker is running (cancelled on drop).
    running: Mutex<Vec<Option<CancelToken>>>,
}

/// How long dropping the pool waits for running tasks to stop before
/// detaching their threads (app exit must not block on a slow sample).
const DROP_WAIT: std::time::Duration = std::time::Duration::from_millis(250);

/// Fixed-size worker pool. Dropping it stops the workers: queued tasks
/// are dropped, running ones cancelled, and threads still busy after
/// [`DROP_WAIT`] are detached.
pub struct PlotPool {
    shared: Arc<Shared>,
    workers: Vec<JoinHandle<()>>,
}

impl PlotPool {
    /// A pool of `threads` workers (at least one).
    pub fn new(threads: usize) -> PlotPool {
        let threads = threads.max(1);
        let shared = Arc::new(Shared {
            running: Mutex::new(vec![None; threads]),
            ..Shared::default()
        });
        let workers = (0..threads)
            .map(|i| {
                let shared = shared.clone();
                std::thread::Builder::new()
                    .name(format!("viscas-plot-{i}"))
                    .stack_size(8 << 20)
                    .spawn(move || worker(&shared, i))
                    .expect("spawn plot worker")
            })
            .collect();
        PlotPool { shared, workers }
    }

    /// Default size: available cores minus one (for the UI), 1 to 4.
    pub fn default_threads() -> usize {
        std::thread::available_parallelism()
            .map_or(2, |n| n.get())
            .saturating_sub(1)
            .clamp(1, 4)
    }

    pub fn threads(&self) -> usize {
        self.workers.len()
    }

    /// Queue `task` unless `cancel` is already set; queued tasks of
    /// cancelled jobs are dropped.
    pub fn spawn(&self, cancel: CancelToken, task: impl FnOnce() + Send + 'static) {
        let mut q = self.lock();
        q.tasks.retain(|(c, _)| !c.is_cancelled());
        if q.shutdown || cancel.is_cancelled() {
            return;
        }
        q.tasks.push_back((cancel, Box::new(task)));
        drop(q);
        self.shared.wake.notify_one();
    }

    /// Tasks waiting in the queue.
    pub fn queued(&self) -> usize {
        self.lock().tasks.len()
    }

    fn running_slots(&self) -> std::sync::MutexGuard<'_, Vec<Option<CancelToken>>> {
        self.shared
            .running
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Queue> {
        self.shared
            .queue
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }
}

impl Drop for PlotPool {
    fn drop(&mut self) {
        {
            let mut q = self.lock();
            q.shutdown = true;
            q.tasks.clear();
        }
        // Workers register their task under the queue lock, so every
        // task taken before `shutdown` was set is cancelled here.
        for token in self.running_slots().iter().flatten() {
            token.cancel();
        }
        self.shared.wake.notify_all();
        let deadline = std::time::Instant::now() + DROP_WAIT;
        while self.workers.iter().any(|w| !w.is_finished()) && std::time::Instant::now() < deadline
        {
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
        for w in self.workers.drain(..) {
            if w.is_finished() {
                let _ = w.join();
            }
            // Else detached: it stops at its next cancellation check.
        }
    }
}

fn worker(shared: &Shared, index: usize) {
    loop {
        let task = {
            let mut q = shared.queue.lock().unwrap_or_else(PoisonError::into_inner);
            loop {
                if q.shutdown {
                    return;
                }
                if let Some(t) = q.tasks.pop_front() {
                    set_running(shared, index, Some(t.0.clone()));
                    break t;
                }
                q = shared.wake.wait(q).unwrap_or_else(PoisonError::into_inner);
            }
        };
        let (cancel, task) = task;
        if cancel.is_cancelled() {
            set_running(shared, index, None);
            continue;
        }
        // Tasks report their own panics; this only keeps the worker alive.
        let _ = catch_unwind(AssertUnwindSafe(task));
        set_running(shared, index, None);
    }
}

fn set_running(shared: &Shared, index: usize, token: Option<CancelToken>) {
    let mut slots = shared
        .running
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    if let Some(slot) = slots.get_mut(index) {
        *slot = token;
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::{Arc, mpsc};
    use std::time::{Duration, Instant};

    use viscas_plot::CancelToken;

    use super::PlotPool;

    /// Dropping the pool cancels the running task (it then ends and is
    /// joined) instead of waiting for it to finish on its own.
    #[test]
    fn drop_cancels_running_tasks() {
        let pool = PlotPool::new(1);
        let (started, wait) = mpsc::channel();
        let stopped = Arc::new(AtomicBool::new(false));
        let token = CancelToken::new();
        let (t, s) = (token.clone(), stopped.clone());
        pool.spawn(token, move || {
            started.send(()).unwrap();
            while !t.is_cancelled() {
                std::thread::sleep(Duration::from_millis(1));
            }
            s.store(true, Ordering::SeqCst);
        });
        wait.recv().unwrap();
        drop(pool);
        assert!(stopped.load(Ordering::SeqCst));
    }

    /// A task that ignores cancellation cannot block the drop (app exit).
    #[test]
    fn drop_does_not_block_on_a_stuck_task() {
        let pool = PlotPool::new(1);
        let (started, wait) = mpsc::channel();
        pool.spawn(CancelToken::new(), move || {
            started.send(()).unwrap();
            std::thread::sleep(Duration::from_secs(5));
        });
        wait.recv().unwrap();
        let t = Instant::now();
        drop(pool);
        assert!(t.elapsed() < Duration::from_secs(2));
    }
}
