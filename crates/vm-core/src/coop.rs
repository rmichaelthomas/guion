//! Tasks, channels, `first_ready` and `parallel_map` on one thread: the browser VM's answer to
//! the threads the native runtime uses (`crates/runtime/src/tasks.rs` and `parallel_map`).
//!
//! A task is a call stack kept in the host. Nothing runs concurrently: a task runs when the
//! program is blocked (in `wait`, `receive`, `send` on a full channel, `first_ready`,
//! `sleep_ms`), one task at a time, in the order they were started, until it finishes or blocks
//! itself. A blocking instruction that cannot finish leaves its operands where they are and
//! asks the frame loop to come back to it; the host then runs another task or moves the clock.
//!
//! Time is virtual. The clock moves only when every context is blocked, and then to the next
//! deadline, so `sleep_ms(200)` in one task and `wait_within(task, 50)` in another resolve as
//! they do on the wall clock without anyone waiting, and compute takes no time. The one place
//! compute is timed is an item of `try_parallel_map` with `each_ms` or `all_ms`, which is cut off
//! after `STEPS_PER_MS` instructions per millisecond it was allowed.
//!
//! `parallel_map` and `try_parallel_map` run their items one after the other in index order,
//! each against what the items before it left of the allocation and instruction budgets. That is
//! what the native runtime's exact path does and what its other paths are checked to agree with
//! (known issue 51), so the results, errors, charges and output order are the same.

use super::*;
use std::collections::{BTreeMap, VecDeque};

/// The `external` index a blocked instruction reports through `VmStep::HostCall`.
pub(crate) const BLOCKED: usize = usize::MAX;

/// The `external` index of a run that stopped so the page can run the items of a `parallel_map`
/// on Web Workers; see [`OffloadRequest`].
pub(crate) const OFFLOAD: usize = usize::MAX - 1;

/// Instructions that count as one millisecond of compute when an item has a time limit.
pub const STEPS_PER_MS: u64 = 100_000;

/// The most tasks one `together:` block starts and the most workers a parallel call may ask for.
const MAX_PARALLELISM: usize = 64;
const MAX_CHANNEL_CAPACITY: usize = 65_536;
const MAX_SLEEP_MS: i64 = 86_400_000;

/// How a context that has to wait is handled.
pub enum BlockAction {
    /// Run the instruction again.
    Retry,
    /// Stop here and hand the frames back to the scheduler.
    Suspend,
}

/// What a task run until it blocked or ended.
pub enum TaskExit {
    Finished(Value),
    Blocked(Vec<VmFrame>),
}

/// What the allocation pool of one item went through, against the allowance it was given.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ItemUsage {
    pub start: usize,
    pub low: usize,
    pub end: usize,
    pub refused: bool,
}

/// One item of a `parallel_map` run by a worker VM: its outcome, what it printed and what it used.
#[derive(Clone, Debug)]
pub struct OffloadItem {
    pub result: Result<Value, RuntimeError>,
    pub output: String,
    pub steps_used: u64,
    pub usage: ItemUsage,
}

/// The items of a `parallel_map` or `try_parallel_map` whose function cannot reach an outside
/// effect, handed to the page to run on workers when the run is paused at the call. Every item
/// runs with the whole allowance the call may use; the VM then combines the outcomes in index
/// order against what the items before each one left, and runs any item that does not fit itself.
#[derive(Clone, Debug)]
pub struct OffloadRequest {
    pub function: usize,
    pub captured: Vec<Value>,
    pub items: Vec<Value>,
    pub depth: usize,
    pub step_allowance: u64,
    pub instruction_limit: u64,
    pub allocation: usize,
    pub allocation_limit: usize,
    pub allocation_floor: usize,
    pub limits: VmLimits,
}

/// What the call had reserved when it paused, kept for the second pass.
struct Prepared {
    started_alloc: usize,
    floor: usize,
    step_allowance: u64,
}

enum Outcome {
    Value(Value),
    Fault(TaskErrorValue),
}

enum TaskState {
    Fresh(Vec<VmFrame>),
    Parked(Vec<VmFrame>),
    Running,
    Done,
}

struct CTask {
    state: TaskState,
    ordinal: usize,
    budget: Arc<Budget>,
    /// The epoch the task was parked in; it runs again once something has changed.
    seen_epoch: u64,
    output: String,
    /// How it ended, until the program asks for it.
    report: Option<Result<Value, RuntimeError>>,
    outcome: Option<Outcome>,
}

struct CScope {
    first_task: usize,
    budget: Arc<Budget>,
    parent: Arc<Budget>,
    channels: Vec<usize>,
}

struct CChannel {
    queue: VecDeque<Value>,
    capacity: usize,
    closed: bool,
}

/// The scheduler's state for one invocation.
#[derive(Default)]
pub(crate) struct Coop {
    scopes: Vec<CScope>,
    tasks: Vec<CTask>,
    channels: Vec<CChannel>,
    /// Bumped whenever something a blocked context may be waiting for could have changed.
    epoch: u64,
    /// Virtual milliseconds.
    clock: u64,
    /// The task being run, or none for the program's own stack.
    current: Option<usize>,
    /// Set by an instruction that cannot finish yet; read by the frame loop.
    block: bool,
    /// The absolute deadline of the blocked instruction of each context, set when it first blocks.
    pending: BTreeMap<Option<usize>, u64>,
    /// The deadline of the `try_parallel_map` item being run, in absolute virtual milliseconds.
    item_deadline: Option<u64>,
    /// The page can run the items of a `parallel_map` on workers.
    pub(crate) offload: bool,
    /// Runs the host is inside of that cannot pause (callbacks, `parallel_map` items).
    pub(crate) nest: u32,
    /// What a blocked instruction asked for: `BLOCKED`, or `OFFLOAD`.
    block_kind: usize,
    prepared: Option<Prepared>,
    request: Option<OffloadRequest>,
    results: Option<Vec<OffloadItem>>,
}

impl Coop {
    pub(crate) fn offload_enabled(&self) -> bool {
        self.offload
    }
}

impl std::fmt::Debug for Coop {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            formatter,
            "Coop({} blocks, {} tasks)",
            self.scopes.len(),
            self.tasks.len()
        )
    }
}

fn task_error(index: usize, error: RuntimeError, span: Span) -> TaskErrorValue {
    let mut trace = error.trace;
    trace.push(span);
    TaskErrorValue {
        index: BigInt::from_usize(index),
        code: error.code,
        message: error.message,
        trace,
    }
}

fn fault(index: usize, code: &str, message: &str, span: Span) -> TaskErrorValue {
    TaskErrorValue {
        index: BigInt::from_usize(index),
        code: code.into(),
        message: message.into(),
        trace: vec![span],
    }
}

/// Whether a value is, or holds, a function value, which the wire cannot carry.
fn holds_function(value: &Value) -> bool {
    match value {
        Value::Function(_) | Value::Closure(..) => true,
        Value::Record(_, fields) => fields.iter().any(holds_function),
        Value::List(items) => items.first().is_some_and(holds_function),
        Value::OptionSome(inner) | Value::ResultOk(inner) | Value::ResultErr(inner) => {
            holds_function(inner)
        }
        Value::Map(map) => map.iter_unordered().any(|(_, item)| holds_function(item)),
        _ => false,
    }
}

fn cannot_cross_threads(value: &Value) -> bool {
    match value {
        Value::NativeResource(_) | Value::Task(_) | Value::Channel(_) => true,
        Value::Record(_, fields) | Value::Closure(_, fields) => {
            fields.iter().any(cannot_cross_threads)
        }
        Value::List(items) => items.first().is_some_and(cannot_cross_threads),
        Value::OptionSome(inner) | Value::ResultOk(inner) | Value::ResultErr(inner) => {
            cannot_cross_threads(inner)
        }
        _ => false,
    }
}

/// What one item of a parallel call did, against the allowance it was given.
struct ItemRun {
    result: Result<Value, RuntimeError>,
    output: String,
    start_alloc: usize,
    low: usize,
    end_alloc: usize,
    steps_used: u64,
    refused: bool,
    /// Virtual milliseconds it took: time it slept plus its instructions at `STEPS_PER_MS`.
    duration_ms: u64,
}

impl ItemRun {
    fn net(&self) -> usize {
        self.start_alloc.saturating_sub(self.end_alloc)
    }
}

enum ParallelOutcome {
    /// The run pauses so the page can run the items; the call runs again when it resumes.
    Deferred,
    Items(Vec<Result<Value, TaskErrorValue>>),
    Whole(Result<Vec<Value>, TaskErrorValue>),
}

impl PortableHost {
    pub(crate) fn coop_key(&self) -> Option<usize> {
        self.coop.current
    }

    /// Ask the frame loop to come back to this instruction once something has changed.
    fn coop_block(&mut self) -> Result<bool, RuntimeError> {
        self.coop.block = true;
        self.coop.block_kind = BLOCKED;
        Ok(true)
    }

    pub(crate) fn coop_take_block(&mut self) -> Option<usize> {
        std::mem::take(&mut self.coop.block).then_some(self.coop.block_kind)
    }

    /// Let the page run the items of `parallel_map` and `try_parallel_map` on workers: a call
    /// whose items cannot reach an outside effect pauses the run with an [`OffloadRequest`].
    pub fn enable_parallel_offload(&mut self) {
        self.coop.offload = true;
    }

    /// The request the run paused with, taken once.
    pub fn take_offload_request(&mut self) -> Option<OffloadRequest> {
        self.coop.request.take()
    }

    /// Continue a run paused for workers. `results` are the items' outcomes in index order, or
    /// `None` when the page cannot run them (then the VM runs every item itself).
    pub fn resume_offload(
        &mut self,
        suspension: Suspension,
        results: Option<Vec<OffloadItem>>,
    ) -> Result<RunOutcome, RuntimeError> {
        self.coop.results = results;
        let budget = Arc::clone(suspension.budget());
        let outcome = suspension.resume_offload(self);
        self.steps_used = self
            .run_max_steps
            .saturating_sub(budget.remaining.load(Ordering::Relaxed));
        outcome
    }

    /// One item of an offloaded call, run in a worker's own VM against the whole allowance.
    pub fn run_parallel_item(
        &mut self,
        function: usize,
        arguments: Vec<Value>,
        depth: usize,
        request: &OffloadRequest,
    ) -> OffloadItem {
        let artifact = Arc::clone(&self.artifact);
        let (result, output, steps_used, _slept, usage) = self.run_one_item(
            function,
            arguments,
            depth,
            request.step_allowance,
            request.allocation,
            request.allocation_limit,
            request.allocation_floor,
            request.instruction_limit,
            &CancellationToken::new(),
            None,
        );
        let _ = artifact;
        OffloadItem {
            result,
            output,
            steps_used,
            usage,
        }
    }

    /// Run one item with a budget of `steps` instructions and `owed_alloc` bytes.
    #[allow(clippy::too_many_arguments)]
    fn run_one_item(
        &mut self,
        function: usize,
        arguments: Vec<Value>,
        depth: usize,
        steps: u64,
        owed_alloc: usize,
        allocation_limit: usize,
        floor: usize,
        instruction_limit: u64,
        cancellation: &CancellationToken,
        profile: Option<Arc<RuntimeProfileCounters>>,
    ) -> (Result<Value, RuntimeError>, String, u64, u64, ItemUsage) {
        let item_budget = Arc::new(Budget {
            remaining: CachePadded::new(std::sync::atomic::AtomicU64::new(steps)),
            instruction_limit,
            allocation: Arc::new(AllocationPool::with_remaining(allocation_limit, owed_alloc)),
            allocation_floor: floor,
            cancellation: cancellation.clone(),
            local_cancellation: Some(Arc::new(std::sync::atomic::AtomicBool::new(false))),
            runtime_profile: profile,
        });
        let clock_before = self.coop.clock;
        let held_output = std::mem::take(&mut self.output);
        let result = self
            .invoke_inner(function, arguments, depth, Arc::clone(&item_budget))
            .map_err(|mut error| {
                error.trace.pop();
                error
            });
        let output = std::mem::replace(&mut self.output, held_output);
        let slept = self.coop.clock - clock_before;
        self.coop.clock = clock_before;
        let pool = &item_budget.allocation;
        let steps_used = steps.saturating_sub(
            item_budget
                .remaining
                .load(std::sync::atomic::Ordering::Relaxed),
        );
        let limit_fault = matches!(
            &result,
            Err(error) if error.code == "R_STEP_LIMIT" || error.code == "R_ALLOCATION_LIMIT"
        );
        let usage = ItemUsage {
            start: owed_alloc,
            low: pool.low_water(),
            end: pool.remaining(),
            refused: pool.was_refused() || limit_fault,
        };
        (result, output, steps_used, slept, usage)
    }

    /// Whether a call can pause so the page runs its items on workers.
    fn offload_possible(
        &self,
        function: usize,
        captured: &Captured,
        values: &[Value],
        deadlines: Option<(u64, u64)>,
    ) -> bool {
        if !self.coop.offload
            || self.coop.current.is_some()
            || self.coop.nest != 0
            || values.len() < 2
            || deadlines.is_some_and(|(each, all)| each != 0 || all != 0)
        {
            return false;
        }
        let transferable = |value: &Value| !cannot_cross_threads(value) && !holds_function(value);
        if captured
            .as_ref()
            .is_some_and(|values| !values.iter().all(transferable))
            || !values.iter().all(transferable)
        {
            return false;
        }
        !guion_model::reaches_instruction(&self.artifact, &[function], |op| {
            guion_model::is_outside_effect(op)
                || matches!(op, Op::Sleep | Op::FirstReady(_) | Op::FirstValue(_))
        })
    }

    /// The absolute deadline of the instruction that is waiting, fixed when it first blocks.
    fn coop_deadline(&mut self, milliseconds: Option<u64>) -> Option<u64> {
        let key = self.coop_key();
        let milliseconds = milliseconds?;
        let clock = self.coop.clock;
        Some(*self.coop.pending.entry(key).or_insert(clock + milliseconds))
    }

    fn coop_clear(&mut self) {
        let key = self.coop_key();
        self.coop.pending.remove(&key);
    }

    fn coop_reached(&self, deadline: Option<u64>) -> bool {
        deadline.is_some_and(|deadline| self.coop.clock >= deadline)
    }

    /// Output written by whoever is running: a task keeps its own until it is waited for.
    pub(crate) fn coop_write(&mut self, text: &str, span: Span) -> Result<(), RuntimeError> {
        let limit = self.limits.output_limit_bytes;
        let held = self.output.len();
        match self.coop.current {
            Some(index) => {
                let task = &mut self.coop.tasks[index];
                if held
                    .saturating_add(task.output.len())
                    .saturating_add(text.len())
                    > limit
                {
                    return Err(RuntimeError::new(
                        "R_OUTPUT_LIMIT",
                        "task output exceeds the configured limit",
                        span,
                    ));
                }
                task.output.push_str(text);
            }
            None => self.output.push_str(text),
        }
        Ok(())
    }

    fn coop_append(&mut self, text: &str, span: Span) -> Result<(), RuntimeError> {
        if self.program_output_bytes().saturating_add(text.len()) > self.limits.output_limit_bytes {
            return Err(RuntimeError::new(
                "R_OUTPUT_LIMIT",
                "task output exceeds the configured limit",
                span,
            ));
        }
        self.coop_write(text, span)
    }

    pub(crate) fn coop_program_bytes(&self) -> usize {
        self.output.len()
            + self
                .coop
                .tasks
                .iter()
                .map(|task| task.output.len())
                .sum::<usize>()
    }

    /// The scheduler's turn for a context that cannot go on: run the next task that can, or
    /// move the clock to the next deadline, or report that nothing can ever happen.
    pub(crate) fn coop_on_blocked(
        &mut self,
        suspendable: bool,
        span: Span,
    ) -> Result<BlockAction, RuntimeError> {
        if suspendable {
            return Ok(BlockAction::Suspend);
        }
        let epoch = self.coop.epoch;
        let runnable = (0..self.coop.tasks.len()).find(|index| {
            Some(*index) != self.coop.current
                && match self.coop.tasks[*index].state {
                    TaskState::Fresh(_) => true,
                    TaskState::Parked(_) => self.coop.tasks[*index].seen_epoch != epoch,
                    _ => false,
                }
        });
        if let Some(index) = runnable {
            self.coop_run_task(index)?;
            return Ok(BlockAction::Retry);
        }
        let clock = self.coop.clock;
        if let Some(due) = self
            .coop
            .pending
            .values()
            .copied()
            .filter(|deadline| *deadline > clock)
            .min()
        {
            self.coop.clock = due;
            self.coop.epoch += 1;
            return Ok(BlockAction::Retry);
        }
        if self
            .coop
            .pending
            .values()
            .any(|deadline| *deadline <= clock)
            && self
                .coop
                .tasks
                .iter()
                .any(|task| matches!(task.state, TaskState::Parked(_)) && task.seen_epoch == epoch)
        {
            // A parked task's deadline has passed: let it see that.
            self.coop.epoch += 1;
            return Ok(BlockAction::Retry);
        }
        Err(RuntimeError::new(
            "R_DEADLOCK",
            format!(
                "every task is waiting and nothing can wake one ({} tasks, {} channels); the native runtime would wait forever here",
                self.coop.tasks.len(),
                self.coop.channels.len()
            ),
            span,
        ))
    }

    fn coop_run_task(&mut self, index: usize) -> Result<(), RuntimeError> {
        let state = std::mem::replace(&mut self.coop.tasks[index].state, TaskState::Running);
        let frames = match state {
            TaskState::Fresh(frames) | TaskState::Parked(frames) => frames,
            other => {
                self.coop.tasks[index].state = other;
                return Ok(());
            }
        };
        let budget = Arc::clone(&self.coop.tasks[index].budget);
        let before = self.coop.current.replace(index);
        let exit = run_task_frames(self, frames, budget);
        self.coop.current = before;
        let epoch = self.coop.epoch;
        let task = &mut self.coop.tasks[index];
        match exit {
            Ok(TaskExit::Blocked(frames)) => {
                task.seen_epoch = epoch;
                task.state = TaskState::Parked(frames);
            }
            Ok(TaskExit::Finished(value)) => {
                task.report = Some(Ok(value));
                task.state = TaskState::Done;
                self.coop.epoch += 1;
            }
            Err(error) => {
                task.report = Some(Err(error));
                task.state = TaskState::Done;
                self.coop.epoch += 1;
            }
        }
        Ok(())
    }

    fn coop_task_slot(&self, value: &Value, span: Span) -> Result<usize, RuntimeError> {
        match value {
            Value::Task(index) if *index < self.coop.tasks.len() => Ok(*index),
            _ => Err(RuntimeError::new(
                "R_TASK_INVALID",
                "that task does not belong to a together: block that is still running",
                span,
            )),
        }
    }

    fn coop_channel_slot(&self, value: &Value, span: Span) -> Result<usize, RuntimeError> {
        match value {
            Value::Channel(index) if *index < self.coop.channels.len() => Ok(*index),
            _ => Err(RuntimeError::new(
                "R_TASK_INVALID",
                "that channel does not belong to a together: block that is still running",
                span,
            )),
        }
    }

    /// Whether the task has ended and its result can be taken.
    fn coop_task_done(&self, index: usize) -> bool {
        let task = &self.coop.tasks[index];
        task.outcome.is_some() || matches!(task.state, TaskState::Done)
    }

    /// Settles a finished task: its output joins the waiter's and its result becomes its outcome.
    fn coop_settle(&mut self, index: usize, span: Span) -> Result<Value, RuntimeError> {
        if self.coop.tasks[index].outcome.is_none() {
            let report = self.coop.tasks[index].report.take();
            let output = std::mem::take(&mut self.coop.tasks[index].output);
            self.coop_append(&output, span)?;
            let ordinal = self.coop.tasks[index].ordinal;
            self.coop.tasks[index].outcome = Some(match report {
                Some(Ok(value)) => Outcome::Value(value),
                Some(Err(error)) => Outcome::Fault(task_error(ordinal, error, span)),
                None => Outcome::Fault(fault(ordinal, "R_CANCELLED", "the task was stopped", span)),
            });
        }
        Ok(match &self.coop.tasks[index].outcome {
            Some(Outcome::Value(value)) => Value::ResultOk(Box::new(value.clone())),
            Some(Outcome::Fault(error)) => {
                Value::ResultErr(Box::new(Value::TaskError(Box::new(TaskErrorValue {
                    index: error.index.clone(),
                    code: error.code.clone(),
                    message: error.message.clone(),
                    trace: error.trace.clone(),
                }))))
            }
            None => unreachable!("settled above"),
        })
    }

    /// A task that ran out of time: it stops and its result is `R_DEADLINE`.
    fn coop_expire(&mut self, index: usize, span: Span) -> Value {
        let ordinal = self.coop.tasks[index].ordinal;
        let task = &mut self.coop.tasks[index];
        task.state = TaskState::Done;
        task.report = None;
        task.output.clear();
        let error = fault(ordinal, "R_DEADLINE", "the task was not done in time", span);
        task.outcome = Some(Outcome::Fault(fault(
            ordinal,
            "R_DEADLINE",
            "the task was not done in time",
            span,
        )));
        self.coop.epoch += 1;
        Value::ResultErr(Box::new(Value::TaskError(Box::new(error))))
    }

    /// The cooperative operations; `Ok(false)` when `context.instruction` is not one of them.
    pub(crate) fn coop_op(
        &mut self,
        context: &mut HostOpContext<'_>,
    ) -> Result<bool, RuntimeError> {
        use guion_model::HigherOrderKind as Kind;
        let span = context.instruction.span;
        let op = context.instruction.op.clone();
        match op {
            Op::TogetherEnter => {
                let budget = context.budget;
                let cancel = Arc::new(std::sync::atomic::AtomicBool::new(false));
                let scope_budget = Arc::new(Budget {
                    remaining: CachePadded::new(std::sync::atomic::AtomicU64::new(
                        budget.reserve_parallel(),
                    )),
                    instruction_limit: budget.instruction_limit,
                    allocation: budget.allocation.clone(),
                    allocation_floor: budget.parallel_allocation_floor(),
                    cancellation: budget.cancellation.clone(),
                    local_cancellation: Some(cancel),
                    runtime_profile: budget.runtime_profile.clone(),
                });
                budget.allocation.begin_sharing();
                let first_task = self.coop.tasks.len();
                self.coop.scopes.push(CScope {
                    first_task,
                    budget: scope_budget,
                    parent: Arc::clone(budget),
                    channels: Vec::new(),
                });
            }
            Op::TogetherExit => {
                let Some(scope) = self.coop.scopes.pop() else {
                    return Err(RuntimeError::new(
                        "R_TASK_INVALID",
                        "a together: block ended that was never begun",
                        span,
                    ));
                };
                for index in &scope.channels {
                    self.coop.channels[*index].closed = true;
                }
                // Nothing outlives its block: a task not waited for is dropped where it stands.
                for index in scope.first_task..self.coop.tasks.len() {
                    self.coop.pending.remove(&Some(index));
                }
                self.coop.tasks.truncate(scope.first_task);
                scope.parent.remaining.fetch_add(
                    scope
                        .budget
                        .remaining
                        .load(std::sync::atomic::Ordering::Relaxed),
                    std::sync::atomic::Ordering::Relaxed,
                );
                scope.parent.allocation.end_sharing();
                self.coop.epoch += 1;
                if scope.budget.cancellation.is_cancelled() {
                    return Err(RuntimeError::new(
                        "R_CANCELLED",
                        "invocation was cancelled while tasks were running",
                        span,
                    ));
                }
            }
            Op::HigherOrder(Kind::StartTask) => {
                let (function, captured) = match context.stack.pop() {
                    Some(Value::Function(index)) => (index, Vec::new()),
                    Some(Value::Closure(index, values)) => {
                        if values.iter().any(cannot_cross_threads) {
                            return Err(RuntimeError::new(
                                "R_FN_CLOSURE",
                                "a task cannot capture a native resource, task or channel; it cannot be sent to another thread",
                                span,
                            ));
                        }
                        (index, values.as_ref().clone())
                    }
                    _ => {
                        return Err(RuntimeError::new(
                            "R_FN_INVALID",
                            "function value does not name a function of this program",
                            span,
                        ));
                    }
                };
                let argument = Self::pop_value(context)?;
                let Some(scope) = self.coop.scopes.last() else {
                    return Err(RuntimeError::new(
                        "R_START_OUTSIDE_TOGETHER",
                        "start was reached outside a together: block",
                        span,
                    ));
                };
                let (first_task, budget) = (scope.first_task, Arc::clone(&scope.budget));
                let ordinal = self.coop.tasks.len() - first_task;
                if ordinal >= MAX_PARALLELISM {
                    return Err(RuntimeError::new(
                        "R_PARALLEL_LIMIT",
                        format!(
                            "a together: block started more than {MAX_PARALLELISM} tasks (the browser VM's limit)"
                        ),
                        span,
                    ));
                }
                let mut arguments = captured;
                arguments.push(argument);
                check_call_depth(&self.artifact, &self.limits, function, context.depth + 1)?;
                let frame = new_vm_frame(
                    &self.artifact,
                    function,
                    arguments,
                    context.depth + 1,
                    Some(span),
                );
                let index = self.coop.tasks.len();
                self.coop.tasks.push(CTask {
                    state: TaskState::Fresh(vec![frame]),
                    ordinal,
                    budget,
                    seen_epoch: 0,
                    output: String::new(),
                    report: None,
                    outcome: None,
                });
                context.stack.push(Value::Task(index));
            }
            Op::TaskWait | Op::TaskWaitWithin => {
                let within = matches!(op, Op::TaskWaitWithin);
                let len = context.stack.len();
                let needed = if within { 2 } else { 1 };
                if len < needed {
                    return Err(RuntimeError::new(
                        "R_STACK_UNDERFLOW",
                        "operand stack is empty",
                        span,
                    ));
                }
                let milliseconds = if within {
                    match &context.stack[len - 1] {
                        Value::Int(value) => Some(value.to_i64().unwrap_or(0).max(0) as u64),
                        _ => Some(0),
                    }
                } else {
                    None
                };
                let index = self.coop_task_slot(&context.stack[len - needed], span)?;
                let result = if self.coop_task_done(index) {
                    Some(self.coop_settle(index, span)?)
                } else {
                    let deadline = self.coop_deadline(milliseconds);
                    if self.coop_reached(deadline) {
                        Some(self.coop_expire(index, span))
                    } else {
                        None
                    }
                };
                match result {
                    Some(value) => {
                        self.coop_clear();
                        context.stack.truncate(len - needed);
                        context.stack.push(value);
                    }
                    None => {
                        self.coop_block()?;
                    }
                }
            }
            Op::ChannelNew(_) => {
                let capacity = match Self::pop_value(context)? {
                    Value::Int(value) => value.to_usize(),
                    _ => None,
                }
                .filter(|capacity| (1..=MAX_CHANNEL_CAPACITY).contains(capacity))
                .ok_or_else(|| {
                    RuntimeError::new(
                        "R_CHANNEL_CAPACITY",
                        format!("a channel holds 1 to {MAX_CHANNEL_CAPACITY} values"),
                        span,
                    )
                })?;
                let Some(scope) = self.coop.scopes.last_mut() else {
                    return Err(RuntimeError::new(
                        "R_TASK_INVALID",
                        "a channel was made outside a together: block",
                        span,
                    ));
                };
                self.coop.channels.push(CChannel {
                    queue: VecDeque::new(),
                    capacity,
                    closed: false,
                });
                let index = self.coop.channels.len() - 1;
                scope.channels.push(index);
                context.stack.push(Value::Channel(index));
            }
            Op::ChannelSend => {
                let len = context.stack.len();
                if len < 2 {
                    return Err(RuntimeError::new(
                        "R_STACK_UNDERFLOW",
                        "operand stack is empty",
                        span,
                    ));
                }
                let index = self.coop_channel_slot(&context.stack[len - 2], span)?;
                let channel = &mut self.coop.channels[index];
                if channel.closed {
                    context.stack.truncate(len - 2);
                    context
                        .stack
                        .push(Value::ResultErr(Box::new(Value::TaskError(Box::new(
                            fault(0, "R_CHANNEL_CLOSED", "the channel was closed", span),
                        )))));
                } else if channel.queue.len() < channel.capacity {
                    let value = context.stack.pop().expect("checked");
                    context.stack.pop();
                    channel.queue.push_back(value);
                    self.coop.epoch += 1;
                    context.stack.push(Value::ResultOk(Box::new(Value::Unit)));
                } else {
                    self.coop_block()?;
                }
            }
            Op::ChannelReceive => {
                let Some(top) = context.stack.last() else {
                    return Err(RuntimeError::new(
                        "R_STACK_UNDERFLOW",
                        "operand stack is empty",
                        span,
                    ));
                };
                let index = self.coop_channel_slot(top, span)?;
                let channel = &mut self.coop.channels[index];
                if let Some(value) = channel.queue.pop_front() {
                    context.stack.pop();
                    context.stack.push(Value::OptionSome(Box::new(value)));
                    self.coop.epoch += 1;
                } else if channel.closed {
                    context.stack.pop();
                    context.stack.push(Value::OptionNone);
                } else {
                    self.coop_block()?;
                }
            }
            Op::ChannelClose => {
                let channel = Self::pop_value(context)?;
                let index = self.coop_channel_slot(&channel, span)?;
                self.coop.channels[index].closed = true;
                self.coop.epoch += 1;
                context.stack.push(Value::Unit);
            }
            Op::FirstReady(record) | Op::FirstValue(record) => {
                let tasks = matches!(op, Op::FirstReady(_));
                let len = context.stack.len();
                if len < 2 {
                    return Err(RuntimeError::new(
                        "R_STACK_UNDERFLOW",
                        "operand stack is empty",
                        span,
                    ));
                }
                let milliseconds = match &context.stack[len - 1] {
                    Value::Int(value) => value.to_i64().filter(|value| *value >= 0),
                    _ => None,
                }
                .map(|value| value as u64);
                let name = self
                    .artifact
                    .records
                    .get(record)
                    .map(|record| record.name.clone())
                    .ok_or_else(|| {
                        RuntimeError::new(
                            "R_ARTIFACT_INVALID",
                            "first_ready references a missing record definition",
                            span,
                        )
                    })?;
                let items: Vec<Value> = match &context.stack[len - 2] {
                    Value::List(values) => values.as_ref().clone(),
                    _ => Vec::new(),
                };
                if items.is_empty() {
                    return Err(RuntimeError::new(
                        "R_TASK_INVALID",
                        "there is nothing to wait for in an empty list",
                        span,
                    ));
                }
                let mut ready: Option<(usize, Value)> = None;
                for (position, item) in items.iter().enumerate() {
                    if tasks {
                        let index = self.coop_task_slot(item, span)?;
                        if self.coop_task_done(index) {
                            ready = Some((position, self.coop_settle(index, span)?));
                            break;
                        }
                    } else {
                        let index = self.coop_channel_slot(item, span)?;
                        let channel = &mut self.coop.channels[index];
                        if let Some(value) = channel.queue.pop_front() {
                            self.coop.epoch += 1;
                            ready = Some((position, Value::OptionSome(Box::new(value))));
                            break;
                        } else if channel.closed {
                            ready = Some((position, Value::OptionNone));
                            break;
                        }
                    }
                }
                let result = match ready {
                    Some((position, payload)) => Some(Value::OptionSome(Box::new(Value::Record(
                        name,
                        Shared::new(vec![Value::Int(BigInt::from_usize(position)), payload]),
                    )))),
                    None => {
                        let deadline = self.coop_deadline(milliseconds);
                        self.coop_reached(deadline).then_some(Value::OptionNone)
                    }
                };
                match result {
                    Some(value) => {
                        self.coop_clear();
                        context.stack.truncate(len - 2);
                        context.stack.push(value);
                    }
                    None => {
                        self.coop_block()?;
                    }
                }
            }
            Op::Sleep => {
                let Some(top) = context.stack.last() else {
                    return Err(RuntimeError::new(
                        "R_STACK_UNDERFLOW",
                        "operand stack is empty",
                        span,
                    ));
                };
                let Value::Int(requested) = top else {
                    return Err(RuntimeError::new(
                        "R_TYPE_INVALID",
                        "sleep_ms requires an Int",
                        span,
                    ));
                };
                let milliseconds = match requested.to_i64() {
                    Some(ms) if (0..=MAX_SLEEP_MS).contains(&ms) => ms as u64,
                    _ => {
                        return Err(RuntimeError::new(
                            "R_SLEEP_RANGE",
                            format!("sleep_ms takes 0 to {MAX_SLEEP_MS} milliseconds"),
                            span,
                        ));
                    }
                };
                let deadline = self.coop_deadline(Some(milliseconds));
                if let (Some(wake), Some(limit)) = (deadline, self.coop.item_deadline) {
                    if wake > limit {
                        self.coop_clear();
                        return Err(RuntimeError::new(
                            "R_DEADLINE",
                            "the item ran out of time while it slept",
                            span,
                        ));
                    }
                }
                if self.coop_reached(deadline) {
                    self.coop_clear();
                    context.stack.pop();
                    context.stack.push(Value::Unit);
                } else {
                    self.coop_block()?;
                }
            }
            Op::ParallelMap(target) => {
                let saved = self.save_operands(context, 2);
                let limit = match Self::pop_value(context)? {
                    Value::Int(n) => n.to_usize(),
                    _ => None,
                }
                .filter(|n| *n > 0)
                .ok_or_else(|| {
                    RuntimeError::new(
                        "R_PARALLEL_LIMIT",
                        "parallel_map worker limit must be a positive machine-sized integer",
                        span,
                    )
                })?;
                let values = list_items(Self::pop_value(context)?, "parallel_map", span)?;
                self.coop_parallel_finish(context, target, None, values, limit, None, saved, span)?;
            }
            Op::HigherOrder(Kind::ParallelMap) => {
                let saved = self.save_operands(context, 3);
                let limit = match Self::pop_value(context)? {
                    Value::Int(n) => n.to_usize(),
                    _ => None,
                }
                .filter(|n| *n > 0)
                .ok_or_else(|| {
                    RuntimeError::new(
                        "R_PARALLEL_LIMIT",
                        "parallel_map worker limit must be a positive machine-sized integer",
                        span,
                    )
                })?;
                let (target, captured) = self.pop_function(context, 1)?;
                let values = list_items(Self::pop_value(context)?, "parallel_map", span)?;
                self.coop_parallel_finish(
                    context, target, captured, values, limit, None, saved, span,
                )?;
            }
            Op::HigherOrder(Kind::TryParallelMap) => {
                let saved = self.save_operands(context, 3);
                let numbers = match Self::pop_value(context)? {
                    Value::Record(name, fields) if name == "Workers" && fields.len() == 3 => {
                        let mut numbers = [0i64; 3];
                        for (slot, field) in numbers.iter_mut().zip(fields.iter()) {
                            *slot = match field {
                                Value::Int(value) => value.to_i64().unwrap_or(-1),
                                _ => -1,
                            };
                        }
                        numbers
                    }
                    _ => {
                        return Err(RuntimeError::new(
                            "R_TYPE_INVALID",
                            "try_parallel_map limits must be Workers",
                            span,
                        ));
                    }
                };
                let [at_once, each_ms, all_ms] = numbers;
                if at_once < 1 || each_ms < 0 || all_ms < 0 {
                    return Err(RuntimeError::new(
                        "R_PARALLEL_LIMIT",
                        "Workers needs at_once of at least 1, and each_ms and all_ms of 0 (no limit) or more",
                        span,
                    ));
                }
                let (target, captured) = self.pop_function(context, 1)?;
                let values = list_items(Self::pop_value(context)?, "try_parallel_map", span)?;
                self.coop_parallel_finish(
                    context,
                    target,
                    captured,
                    values,
                    at_once as usize,
                    Some((each_ms as u64, all_ms as u64)),
                    saved,
                    span,
                )?;
            }
            _ => return Ok(false),
        }
        Ok(true)
    }

    /// The top `count` operands, to put back if the call pauses before it has done anything.
    fn save_operands(&self, context: &HostOpContext<'_>, count: usize) -> Vec<Value> {
        let len = context.stack.len();
        context.stack[len.saturating_sub(count)..].to_vec()
    }

    #[allow(clippy::too_many_arguments)]
    fn coop_parallel_finish(
        &mut self,
        context: &mut HostOpContext<'_>,
        target: usize,
        captured: Captured,
        values: Vec<Value>,
        limit: usize,
        deadlines: Option<(u64, u64)>,
        saved: Vec<Value>,
        span: Span,
    ) -> Result<(), RuntimeError> {
        if limit > MAX_PARALLELISM {
            return Err(RuntimeError::new(
                "R_PARALLEL_LIMIT",
                format!(
                    "worker limit {limit} is above the browser VM's limit of {MAX_PARALLELISM}"
                ),
                span,
            ));
        }
        let input_copy_bytes = size_of::<Vec<Value>>()
            .saturating_add(values.len().saturating_mul(size_of::<Value>()))
            .saturating_add(
                values
                    .iter()
                    .map(cloned_value_allocation)
                    .fold(0usize, usize::saturating_add),
            );
        // On the second pass of a call that paused, the charges are already made.
        if self.coop.prepared.is_none() {
            charge_allocation(context.budget.as_ref(), input_copy_bytes, span)?;
        }
        let outcome = self.coop_parallel(context, target, captured, values, limit, deadlines, span);
        match outcome {
            Ok(ParallelOutcome::Deferred) => {
                context.stack.extend(saved);
                self.coop.block = true;
                self.coop.block_kind = OFFLOAD;
            }
            Ok(ParallelOutcome::Items(items)) => {
                let outcomes = items
                    .into_iter()
                    .map(|item| match item {
                        Ok(value) => Value::ResultOk(Box::new(value)),
                        Err(error) => Value::ResultErr(Box::new(Value::TaskError(Box::new(error)))),
                    })
                    .collect::<Vec<_>>();
                context.stack.push(Value::List(Shared::new(outcomes)));
            }
            Ok(ParallelOutcome::Whole(Ok(results))) => {
                context
                    .stack
                    .push(Value::ResultOk(Box::new(Value::from_list_items(results))));
            }
            Ok(ParallelOutcome::Whole(Err(error))) => {
                context
                    .stack
                    .push(Value::ResultErr(Box::new(Value::TaskError(Box::new(
                        error,
                    )))));
            }
            Err(mut error) => {
                error.trace.push(span);
                return Err(error);
            }
        }
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    fn coop_parallel(
        &mut self,
        context: &HostOpContext<'_>,
        function: usize,
        captured: Captured,
        values: Vec<Value>,
        limit: usize,
        deadlines: Option<(u64, u64)>,
        span: Span,
    ) -> Result<ParallelOutcome, RuntimeError> {
        let budget = Arc::clone(context.budget);
        let depth = context.depth + 1;
        let held = captured.as_ref().map_or(0, |values| values.len());
        let try_mode = deadlines.is_some();
        if captured
            .as_ref()
            .is_some_and(|values| values.iter().any(cannot_cross_threads))
        {
            return Err(RuntimeError::new(
                "R_FN_CLOSURE",
                "a parallel worker cannot capture a native resource, task or channel; it cannot be sent to a worker thread",
                span,
            ));
        }
        if values.len() > self.limits.max_collection_items {
            return Err(RuntimeError::new(
                "R_COLLECTION_LIMIT",
                "parallel input exceeds the configured item limit",
                span,
            ));
        }
        if values.is_empty() {
            return Ok(if try_mode {
                ParallelOutcome::Items(Vec::new())
            } else {
                ParallelOutcome::Whole(Ok(Vec::new()))
            });
        }
        let artifact = Arc::clone(&self.artifact);
        if function >= artifact.functions.len() {
            return Err(RuntimeError::new(
                "R_ARTIFACT_INVALID",
                "parallel_map references a missing function",
                span,
            ));
        }
        let expected = artifact.functions[function]
            .parameters
            .get(held)
            .ok_or_else(|| {
                RuntimeError::new(
                    "R_ARTIFACT_INVALID",
                    "parallel worker must accept one argument",
                    span,
                )
            })?;
        if artifact.functions[function].parameters.len() != 1 + held
            || values
                .iter()
                .any(|value| !value_matches(value, expected, &artifact.records))
        {
            return Err(RuntimeError::new(
                "R_CALL_TYPE",
                "parallel_map input does not match worker parameter type",
                span,
            ));
        }
        let nested = budget.local_cancellation.is_some();
        let (started_alloc, floor, step_allowance) = match self.coop.prepared.take() {
            Some(prepared) => (
                prepared.started_alloc,
                prepared.floor,
                prepared.step_allowance,
            ),
            None => {
                let worker_input_copies = values
                    .iter()
                    .map(cloned_value_allocation)
                    .fold(0usize, usize::saturating_add);
                charge_allocation(budget.as_ref(), worker_input_copies, span)?;
                charge_allocation(
                    budget.as_ref(),
                    size_of::<Vec<Value>>()
                        .saturating_add(values.len().saturating_mul(size_of::<Value>()))
                        .saturating_add(values.len().saturating_mul(size_of::<
                            Option<(Result<Value, RuntimeError>, String)>,
                        >())),
                    span,
                )?;
                budget.allocation.drop_kept();
                let started_alloc = budget.allocation.remaining();
                let (floor, step_allowance) = if nested {
                    budget.allocation.note_nested();
                    (budget.allocation_floor, budget.reserve(u64::MAX))
                } else {
                    (
                        budget.parallel_allocation_floor(),
                        budget.reserve_parallel(),
                    )
                };
                if self.offload_possible(function, &captured, &values, deadlines) {
                    self.coop.request = Some(OffloadRequest {
                        function,
                        captured: captured
                            .as_ref()
                            .map(|values| values.as_ref().clone())
                            .unwrap_or_default(),
                        items: values.clone(),
                        depth,
                        step_allowance,
                        instruction_limit: budget.instruction_limit,
                        allocation: started_alloc,
                        allocation_limit: budget.allocation.limit(),
                        allocation_floor: floor,
                        limits: self.limits,
                    });
                    self.coop.prepared = Some(Prepared {
                        started_alloc,
                        floor,
                        step_allowance,
                    });
                    return Ok(ParallelOutcome::Deferred);
                }
                (started_alloc, floor, step_allowance)
            }
        };
        let entry = artifact.functions[function]
            .code
            .first()
            .map(|instruction| instruction.span)
            .unwrap_or(span);
        let len = values.len();
        let workers = limit.min(len);
        // Virtual time: when each worker is next free, and where the call began.
        let base = self.coop.clock;
        let mut free_at = vec![0u64; workers];
        let (each_ms, all_ms) = deadlines.unwrap_or((0, 0));
        let mut committed = (0usize, 0u64, 0usize, false);
        let mut ordered: Vec<ItemRun> = Vec::with_capacity(len);
        let mut makespan = 0u64;
        let before_deadline = self.coop.item_deadline.take();
        let offered = self.coop.results.take();
        let mut trusted = offered.is_some();
        for (index, value) in values.into_iter().enumerate() {
            let owed_alloc = started_alloc.saturating_sub(committed.0);
            let owed_steps = step_allowance.saturating_sub(committed.1);
            // The worker that is free first takes the next item, as the native workers do.
            let worker = (0..workers)
                .min_by_key(|worker| free_at[*worker])
                .unwrap_or(0);
            let start_ms = free_at[worker];
            // An outcome from a worker stands when it fits what the items before it left; the first
            // that does not, and every item after it, run here in index order.
            let from_worker = offered
                .as_ref()
                .filter(|_| trusted)
                .and_then(|offered| offered.get(index))
                .and_then(|item| {
                    let need = item.usage.start.saturating_sub(item.usage.low);
                    let faulted = matches!(
                        &item.result,
                        Err(error) if matches!(
                            error.code.as_str(),
                            "R_STEP_LIMIT" | "R_ALLOCATION_LIMIT" | "R_CANCELLED"
                        )
                    );
                    (!faulted
                        && !item.usage.refused
                        && item.steps_used <= owed_steps
                        // Every charge must still leave the floor the call keeps back.
                        && need.saturating_add(floor) <= owed_alloc)
                        .then(|| ItemRun {
                            result: item.result.clone(),
                            output: item.output.clone(),
                            start_alloc: owed_alloc,
                            low: owed_alloc - need,
                            end_alloc: owed_alloc
                                .saturating_sub(item.usage.start.saturating_sub(item.usage.end)),
                            steps_used: item.steps_used,
                            refused: false,
                            duration_ms: item.steps_used / STEPS_PER_MS,
                        })
                });
            if from_worker.is_none() {
                trusted = false;
            }
            let mut run = if let Some(run) = from_worker {
                run
            } else if all_ms > 0 && start_ms >= all_ms {
                ItemRun {
                    result: Err(RuntimeError::new(
                        "R_DEADLINE",
                        "the item did not start before all_ms passed",
                        span,
                    )),
                    output: String::new(),
                    start_alloc: owed_alloc,
                    low: owed_alloc,
                    end_alloc: owed_alloc,
                    steps_used: 0,
                    refused: false,
                    duration_ms: 0,
                }
            } else {
                // How long this item may take, in virtual milliseconds.
                let allowed = [
                    (each_ms > 0).then_some(each_ms),
                    (all_ms > 0).then(|| all_ms - start_ms),
                ]
                .into_iter()
                .flatten()
                .min();
                let mut arguments = captured
                    .as_ref()
                    .map(|values| values.as_ref().clone())
                    .unwrap_or_default();
                arguments.push(value);
                let cap_steps = allowed.map(|ms| ms.saturating_mul(STEPS_PER_MS));
                let steps = cap_steps.map_or(owed_steps, |cap| cap.min(owed_steps));
                self.coop.item_deadline = allowed.map(|ms| self.coop.clock + ms);
                let (result, mut output, steps_used, slept, usage) = self.run_one_item(
                    function,
                    arguments,
                    depth,
                    steps,
                    owed_alloc,
                    budget.allocation.limit(),
                    floor,
                    budget.instruction_limit,
                    &budget.cancellation,
                    budget.runtime_profile.clone(),
                );
                self.coop.item_deadline = None;
                let duration_ms = slept + steps_used / STEPS_PER_MS;
                let mut result = result;
                let timed_out = try_mode
                    && match &result {
                        Err(error) if error.code == "R_DEADLINE" => true,
                        Err(error) if error.code == "R_STEP_LIMIT" => {
                            cap_steps.is_some_and(|cap| cap < owed_steps)
                        }
                        _ => false,
                    };
                if timed_out {
                    output.clear();
                    let name = if each_ms > 0 && allowed == Some(each_ms) {
                        "each_ms"
                    } else {
                        "all_ms"
                    };
                    result = Err(RuntimeError::new(
                        "R_DEADLINE",
                        format!("the item ran out of time ({name})"),
                        span,
                    ));
                }
                let _ = &mut output;
                ItemRun {
                    result,
                    output,
                    start_alloc: owed_alloc,
                    low: usage.low,
                    end_alloc: usage.end,
                    steps_used,
                    refused: usage.refused,
                    duration_ms: if timed_out {
                        allowed.unwrap_or(duration_ms)
                    } else {
                        duration_ms
                    },
                }
            };
            free_at[worker] = start_ms + run.duration_ms;
            makespan = makespan.max(free_at[worker]);
            let need = run.start_alloc.saturating_sub(run.low);
            committed.2 = committed.2.max(committed.0.saturating_add(need));
            committed.0 = committed.0.saturating_add(run.net());
            committed.1 = committed.1.saturating_add(run.steps_used);
            committed.3 |= run.refused;
            let stops =
                !try_mode && matches!(&run.result, Err(error) if error.code != "R_CANCELLED");
            let text = std::mem::take(&mut run.output);
            if self.program_output_bytes().saturating_add(text.len())
                > self.limits.output_limit_bytes
            {
                return Err(RuntimeError::new(
                    "R_OUTPUT_LIMIT",
                    "parallel worker output exceeds the configured limit",
                    span,
                ));
            }
            self.coop_write(&text, span)?;
            ordered.push(run);
            if stops {
                break;
            }
        }
        self.coop.item_deadline = before_deadline;
        self.coop.clock = base + makespan;
        self.coop.epoch += 1;
        let _ = entry;
        budget
            .allocation
            .commit_parallel(started_alloc, committed.0, committed.2, committed.3);
        budget.refund(step_allowance.saturating_sub(committed.1));
        if budget.cancellation.is_cancelled() {
            return Err(RuntimeError::new(
                "R_CANCELLED",
                "invocation was cancelled while parallel workers were running",
                span,
            ));
        }
        if try_mode {
            let mut outcomes = Vec::with_capacity(len);
            let mut ordered = ordered.into_iter();
            for index in 0..len {
                let result = match ordered.next() {
                    Some(run) => run.result,
                    None => Err(RuntimeError::new(
                        "R_CANCELLED",
                        "the item did not run because a sibling used up the instruction budget",
                        span,
                    )),
                };
                outcomes.push(result.map_err(|error| {
                    let mut trace = error.trace;
                    trace.push(span);
                    TaskErrorValue {
                        index: BigInt::from_usize(index),
                        code: error.code,
                        message: error.message,
                        trace,
                    }
                }));
            }
            return Ok(ParallelOutcome::Items(outcomes));
        }
        let mut results = Vec::with_capacity(len);
        let mut first_error = None;
        for (index, run) in ordered.into_iter().enumerate() {
            match run.result {
                Ok(value) => results.push(value),
                Err(error) => {
                    if error.code != "R_CANCELLED" && first_error.is_none() {
                        first_error = Some((index, error));
                    }
                }
            }
        }
        if let Some((index, error)) = first_error {
            let mut trace = error.trace;
            trace.push(span);
            return Ok(ParallelOutcome::Whole(Err(TaskErrorValue {
                index: BigInt::from_usize(index),
                code: error.code,
                message: error.message,
                trace,
            })));
        }
        if results.len() != len {
            return Err(RuntimeError::new(
                "R_WORKER_CANCELLED",
                "parallel work ended before every input completed",
                span,
            ));
        }
        Ok(ParallelOutcome::Whole(Ok(results)))
    }
}
