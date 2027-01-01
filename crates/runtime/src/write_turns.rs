//! Turns at writing to a SQLite database, for the writers of one process.
//!
//! SQLite makes a writer that finds the database locked sleep and look again, with sleeps that
//! grow to a tenth of a second. A writer that commits and begins again at once is therefore
//! nearly always there first, and where a commit is slow (a disk that takes 30 ms to confirm
//! one) the others can look for the whole busy deadline and never find it free. Writers of this
//! process instead stand in a line: each begins when the one before it has finished.

use std::collections::{HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Condvar, LazyLock, Mutex, MutexGuard};
use std::time::Instant;

/// For each database being written, the tickets in line. The first is the writer's.
static LINES: LazyLock<Mutex<HashMap<PathBuf, VecDeque<u64>>>> = LazyLock::new(Mutex::default);
static MOVED: Condvar = Condvar::new();

fn lines() -> MutexGuard<'static, HashMap<PathBuf, VecDeque<u64>>> {
    LINES.lock().unwrap_or_else(|error| error.into_inner())
}

/// The right to write to one database, given up when dropped.
#[derive(Debug)]
pub(crate) struct WriteTurn {
    database: PathBuf,
    ticket: u64,
}

impl WriteTurn {
    /// Waits in line for `database`, which is a resolved path; `None` when the deadline passes
    /// first.
    pub(crate) fn wait(database: &Path, deadline: Instant) -> Option<Self> {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let turn = Self {
            database: database.to_path_buf(),
            ticket: NEXT.fetch_add(1, Ordering::Relaxed),
        };
        let mut waiting = lines();
        waiting
            .entry(turn.database.clone())
            .or_default()
            .push_back(turn.ticket);
        loop {
            let first = waiting.get(database).and_then(VecDeque::front);
            if first == Some(&turn.ticket) {
                return Some(turn);
            }
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                // The lock is let go before `turn` is dropped, which takes it to leave the line.
                drop(waiting);
                return None;
            }
            waiting = MOVED
                .wait_timeout(waiting, left)
                .unwrap_or_else(|error| error.into_inner())
                .0;
        }
    }
}

impl Drop for WriteTurn {
    fn drop(&mut self) {
        let mut waiting = lines();
        if let Some(line) = waiting.get_mut(&self.database) {
            line.retain(|ticket| *ticket != self.ticket);
            if line.is_empty() {
                waiting.remove(&self.database);
            }
        }
        drop(waiting);
        MOVED.notify_all();
    }
}

#[cfg(test)]
mod tests {
    use super::WriteTurn;
    use std::path::Path;
    use std::time::{Duration, Instant};

    fn soon(milliseconds: u64) -> Instant {
        Instant::now() + Duration::from_millis(milliseconds)
    }

    #[test]
    fn a_second_writer_waits_and_one_that_gives_up_leaves_the_line() {
        let database = Path::new("/turns/one.db");
        let first = WriteTurn::wait(database, soon(0)).unwrap();
        assert!(WriteTurn::wait(database, soon(20)).is_none());
        assert!(WriteTurn::wait(Path::new("/turns/other.db"), soon(0)).is_some());
        let second = std::thread::spawn(move || WriteTurn::wait(database, soon(10_000)).is_some());
        std::thread::sleep(Duration::from_millis(20));
        assert!(!second.is_finished());
        drop(first);
        assert!(second.join().unwrap());
        assert!(!super::lines().contains_key(database));
    }

    #[test]
    fn a_writer_that_begins_again_goes_behind_those_that_wait() {
        let database = Path::new("/turns/fair.db");
        let order = std::sync::Mutex::new(Vec::new());
        std::thread::scope(|scope| {
            let first = WriteTurn::wait(database, soon(0)).unwrap();
            for writer in 0..3 {
                let order = &order;
                scope.spawn(move || {
                    for _ in 0..4 {
                        let turn = WriteTurn::wait(database, soon(10_000)).unwrap();
                        order.lock().unwrap().push(writer);
                        std::thread::sleep(Duration::from_millis(5));
                        drop(turn);
                    }
                });
            }
            while super::lines()[database].len() < 4 {
                std::thread::yield_now();
            }
            drop(first);
        });
        let order = order.into_inner().unwrap();
        assert_eq!(order.len(), 12);
        // All three stood in line before the first was served, so each is served once before any
        // of them again. Later rounds depend on how soon a thread is back in line.
        let mut round = order[..3].to_vec();
        round.sort_unstable();
        assert_eq!(round, [0, 1, 2], "{order:?}");
    }
}
