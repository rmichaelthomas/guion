//! Which functions are not worth entering in machine code from the VM.
//!
//! An entry copies the arguments into an arena and the result out of it; for a function that
//! does little with what it is handed (std:merge's helpers over a large `Fugue`) that costs more
//! than machine code saves. The first `FIRST_SAMPLE` entries of a function are timed, each one
//! votes on its own, and a clear majority of light votes together with a small average amount of
//! fuel makes the function light: its calls from the VM then run in the VM, in place. One stall
//! cannot decide it (an outlier is one vote), a function with much work per entry is never light,
//! and a light function is looked at again every `RECHECK_CALLS` calls, so one whose work grows
//! goes back to machine code. Only the time changes, never a result, error, trace or charge.

use std::cell::Cell;

/// Entries timed before the first decision.
pub(crate) const FIRST_SAMPLE: u32 = 256;
/// Entries timed at each later look.
pub(crate) const RESAMPLE: u32 = 64;
/// Calls a light function stays light for before it is looked at again.
pub(crate) const RECHECK_CALLS: u32 = 4096;
/// An entry votes light when it took more than this many nanoseconds per unit of fuel. Entries
/// that lost to the interpreter in std:merge took 20 to 540 ns per unit; a function that gains
/// from machine code takes about 1 or less, and the interpreter itself takes 5 to 10, so the
/// line holds with a wide margin on a machine of half the speed.
pub(crate) const LIGHT_NANOS_PER_FUEL: u64 = 2;
/// A function averaging more fuel per entry than this is never light: a wrong answer costs it
/// at most the entry overhead per this much work.
pub(crate) const LIGHT_MAX_AVG_FUEL: u64 = 4096;
/// Light votes needed, out of every four sampled entries, to make a function light.
const MAJORITY_QUARTERS: u32 = 3;
/// List items made from record fields in one entry before the entry is looked at for them.
pub(crate) const FIELD_ITEMS_TRACKED: usize = 4096;
/// Entries dominated by those copies before a function is light, whatever the timing says: one can
/// take milliseconds, so waiting for `FIRST_SAMPLE` of them would cost more than it saves.
const COPY_ENTRIES: u32 = 8;

#[derive(Debug, Default)]
pub(crate) struct EntryWork {
    sampled: u32,
    window: u32,
    light_votes: u32,
    fuel: u64,
    light: Cell<bool>,
    calls: Cell<u32>,
    /// Set when a light function is due for another look; the next entry starts a new window.
    fresh: Cell<bool>,
    /// Entries that spent their time copying lists out of record fields.
    copy_entries: u32,
}

impl EntryWork {
    /// Whether an entry that took `nanos` for `fuel` units of fuel votes light.
    pub(crate) fn votes_light(nanos: u64, fuel: u64) -> bool {
        nanos > fuel.max(1).saturating_mul(LIGHT_NANOS_PER_FUEL)
    }

    /// The decision over a window of `sampled` entries.
    pub(crate) fn decide(light_votes: u32, sampled: u32, fuel: u64) -> bool {
        sampled > 0
            && u64::from(light_votes) * 4 >= u64::from(sampled) * u64::from(MAJORITY_QUARTERS)
            && fuel / u64::from(sampled) < LIGHT_MAX_AVG_FUEL
    }

    fn limit(&self) -> u32 {
        if self.window == 0 {
            FIRST_SAMPLE
        } else {
            self.window
        }
    }

    /// Whether the next entry should be timed.
    #[inline]
    pub(crate) fn sampling(&self) -> bool {
        self.sampled < self.limit() || self.fresh.get()
    }

    /// Whether a call from the VM may enter machine code. A light function says no, except every
    /// `RECHECK_CALLS` calls, when it says yes and starts a new window.
    #[inline]
    pub(crate) fn allows_native(&self) -> bool {
        if !self.light.get() {
            return true;
        }
        let calls = self.calls.get() + 1;
        if calls >= RECHECK_CALLS {
            self.calls.set(0);
            self.light.set(false);
            self.fresh.set(true);
            return true;
        }
        self.calls.set(calls);
        false
    }

    /// Takes one entry that made `items` list items from the lists its record arguments hold. The
    /// interpreter reads those lists where they are, so a function that keeps copying many more
    /// items than it does steps is light. After a recheck one such entry is enough to say so
    /// again.
    pub(crate) fn record_field_copies(&mut self, items: usize, fuel: u64) {
        let items = u64::try_from(items).unwrap_or(u64::MAX);
        if fuel.saturating_mul(4) >= items {
            return;
        }
        self.copy_entries += 1;
        if self.copy_entries >= COPY_ENTRIES {
            self.copy_entries = COPY_ENTRIES - 1;
            self.light.set(true);
            self.calls.set(0);
        }
    }

    /// Takes one timed entry.
    pub(crate) fn record(&mut self, nanos: u64, fuel: u64) {
        if self.fresh.get() {
            self.fresh.set(false);
            self.sampled = 0;
            self.light_votes = 0;
            self.fuel = 0;
            self.window = RESAMPLE;
        }
        if self.sampled >= self.limit() {
            return;
        }
        self.sampled += 1;
        self.fuel = self.fuel.saturating_add(fuel);
        if Self::votes_light(nanos, fuel) {
            self.light_votes += 1;
        }
        if self.sampled == self.limit() && Self::decide(self.light_votes, self.sampled, self.fuel) {
            self.light.set(true);
            self.calls.set(0);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Feeds `count` entries of `fuel` units that each took `nanos` into `work`.
    fn feed(work: &mut EntryWork, count: u32, nanos: u64, fuel: u64) {
        for _ in 0..count {
            work.record(nanos, fuel);
        }
    }

    #[test]
    fn many_light_entries_make_a_function_light() {
        let mut work = EntryWork::default();
        feed(&mut work, FIRST_SAMPLE, 500, 10);
        assert!(!work.allows_native());
    }

    #[test]
    fn outliers_do_not_flip_the_decision() {
        // A stall of 10 ms in a tenth of the entries of a heavy loop that is cheap to enter.
        let mut heavy = EntryWork::default();
        for entry in 0..FIRST_SAMPLE {
            let stalled = entry % 10 == 0;
            heavy.record(if stalled { 10_000_000 } else { 300 }, 1000);
        }
        assert!(heavy.allows_native(), "stalls are a minority of the votes");
        // And a light function with a few unusually fast entries stays light.
        let mut light = EntryWork::default();
        for entry in 0..FIRST_SAMPLE {
            light.record(if entry % 10 == 0 { 1 } else { 5_000 }, 10);
        }
        assert!(!light.allows_native());
    }

    #[test]
    fn a_function_with_much_work_per_entry_is_never_light() {
        let mut work = EntryWork::default();
        // Every entry votes light (slow per unit) but each does more than the limit of fuel.
        feed(&mut work, FIRST_SAMPLE, 100_000_000, LIGHT_MAX_AVG_FUEL * 2);
        assert!(work.allows_native());
    }

    #[test]
    fn entries_that_only_copy_fields_are_light_long_before_the_sample_is_full() {
        let mut work = EntryWork::default();
        for _ in 0..COPY_ENTRIES - 1 {
            work.record_field_copies(100_000, 50);
        }
        assert!(work.allows_native());
        // Work in proportion to what was copied is no vote.
        work.record_field_copies(100_000, 25_000);
        assert!(work.allows_native());
        work.record_field_copies(100_000, 50);
        assert!(!work.allows_native());
        while !work.allows_native() {}
        assert!(work.allows_native());
        work.record_field_copies(100_000, 50);
        assert!(!work.allows_native());
    }

    #[test]
    fn small_inputs_first_then_large_come_back_to_machine_code() {
        let mut work = EntryWork::default();
        feed(&mut work, FIRST_SAMPLE, 500, 10);
        assert!(!work.allows_native());
        // Light calls run in the VM until the recheck, which lets one entry through.
        let mut refused = 0;
        while !work.allows_native() {
            refused += 1;
            assert!(refused < RECHECK_CALLS, "a recheck must come");
        }
        // The function now does a lot per entry: the new window decides it is not light.
        assert!(work.sampling());
        feed(&mut work, RESAMPLE, 100_000, 50_000);
        assert!(work.allows_native());
        assert!(work.allows_native());
    }

    #[test]
    fn a_function_that_stays_light_goes_back_to_the_vm_after_a_recheck() {
        let mut work = EntryWork::default();
        feed(&mut work, FIRST_SAMPLE, 500, 10);
        while !work.allows_native() {}
        feed(&mut work, RESAMPLE, 500, 10);
        assert!(!work.allows_native());
    }

    #[test]
    fn the_vote_and_the_decision_do_not_read_a_clock() {
        assert!(EntryWork::votes_light(21, 10));
        assert!(!EntryWork::votes_light(20, 10));
        assert!(EntryWork::decide(192, 256, 0));
        assert!(!EntryWork::decide(191, 256, 0));
        assert!(!EntryWork::decide(256, 256, 256 * LIGHT_MAX_AVG_FUEL));
        assert!(!EntryWork::decide(0, 0, 0));
    }
}
