//! The transaction machinery every node shares: one per thread.
//!
//! A transaction happens at one instant. Events fired in it are pushed
//! through the graph in rank order, so a node runs only once everything it
//! reads has run (no glitches). State that changes because of an event
//! (`hold`, `accum`, [`Mut`](crate::Mut)) changes when the transaction
//! commits, so everything in the transaction sees the value from before
//! it. Effects run after the commit, and anything they send starts a
//! transaction of its own.

use std::cell::{Cell, RefCell};
use std::cmp::Ordering;
use std::collections::{BinaryHeap, VecDeque};
use std::rc::Rc;
use std::time::Duration;

/// A moment, in seconds since the program's clock began.
pub type Time = f64;

/// Something in the push graph: an event, or a node that listens to one.
pub(crate) trait Node {
    /// One more than the highest rank of what it reads; sources are 0.
    fn rank(&self) -> u32;
    /// Marks it queued for this transaction. False if it already was.
    fn mark(&self) -> bool;
    /// Works out its occurrence, if any, from its inputs' occurrences.
    fn fire(self: Rc<Self>);
    /// Forgets this transaction's occurrence.
    fn clear(&self);
}

struct Queued {
    rank: u32,
    seq: u64,
    node: Rc<dyn Node>,
}

impl PartialEq for Queued {
    fn eq(&self, other: &Self) -> bool {
        self.rank == other.rank && self.seq == other.seq
    }
}

impl Eq for Queued {}

impl PartialOrd for Queued {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for Queued {
    // The heap is a max-heap: the lowest rank, then the earliest queued,
    // comes out first.
    fn cmp(&self, other: &Self) -> Ordering {
        other.rank.cmp(&self.rank).then(other.seq.cmp(&self.seq))
    }
}

pub(crate) struct Timer {
    pub id: u64,
    pub period: Duration,
    /// Fires the timer's event; false once nothing listens to it.
    pub fire: Rc<dyn Fn() -> bool>,
    /// Whether anything still listens to it.
    pub alive: Rc<dyn Fn() -> bool>,
    /// Whether it runs now; a timer that does not is left out of
    /// [`timers`], so the driver stops it and starts it afresh.
    pub running: Option<Rc<dyn Fn() -> bool>>,
}

#[derive(Default)]
pub(crate) struct Rt {
    in_tx: Cell<bool>,
    in_effects: Cell<bool>,
    /// When recent transactions happened, by number.
    times: RefCell<VecDeque<(u64, Time)>>,
    queue: RefCell<BinaryHeap<Queued>>,
    seq: Cell<u64>,
    touched: RefCell<Vec<Rc<dyn Node>>>,
    commits: RefCell<Vec<Box<dyn FnOnce()>>>,
    effects: RefCell<Vec<Box<dyn FnOnce()>>>,
    later: RefCell<VecDeque<Box<dyn FnOnce()>>>,
    tick: Cell<u64>,
    now: Cell<Time>,
    next_timer: Cell<u64>,
    pub timers: RefCell<Vec<Timer>>,
}

thread_local! {
    static RT: Rt = Rt::default();
}

pub(crate) fn with<R>(f: impl FnOnce(&Rt) -> R) -> R {
    RT.with(f)
}

/// The time transactions and samples happen at, as the driver last set it.
pub fn now() -> Time {
    with(|rt| rt.now.get())
}

/// Sets the time. The driver calls this before each transaction and each
/// frame; tests call it to move virtual time on.
pub fn set_now(t: Time) {
    with(|rt| rt.now.set(t));
}

/// The number of the current or last transaction. A behavior's version is
/// the number of the transaction that last changed it.
pub(crate) fn tick() -> u64 {
    with(|rt| rt.tick.get())
}

/// A new version number for a change made outside any transaction.
pub(crate) fn bump() -> u64 {
    with(|rt| {
        let t = rt.tick.get() + 1;
        rt.tick.set(t);
        rt.stamp(t);
        t
    })
}

impl Rt {
    fn stamp(&self, tick: u64) {
        let mut times = self.times.borrow_mut();
        times.push_back((tick, self.now.get()));
        if times.len() > 1024 {
            times.pop_front();
        }
    }
}

/// When the transaction numbered `tick` happened, if it was recent.
pub(crate) fn time_of(tick: u64) -> Option<Time> {
    with(|rt| rt.times.borrow().iter().rev().find(|(t, _)| *t == tick).map(|(_, time)| *time))
}

/// Whether a transaction is committing or running its effects: what is sent
/// then waits for its own transaction, after the rest of them.
pub(crate) fn in_effects() -> bool {
    with(|rt| rt.in_effects.get())
}

pub(crate) fn in_transaction() -> bool {
    with(|rt| rt.in_tx.get())
}

pub(crate) fn schedule(node: Rc<dyn Node>) {
    with(|rt| {
        let seq = rt.seq.get() + 1;
        rt.seq.set(seq);
        rt.touched.borrow_mut().push(node.clone());
        rt.queue.borrow_mut().push(Queued { rank: node.rank(), seq, node });
    });
}

pub(crate) fn on_commit(f: impl FnOnce() + 'static) {
    with(|rt| rt.commits.borrow_mut().push(Box::new(f)));
}

pub(crate) fn on_effect(f: impl FnOnce() + 'static) {
    with(|rt| rt.effects.borrow_mut().push(Box::new(f)));
}

pub(crate) fn defer(f: impl FnOnce() + 'static) {
    with(|rt| rt.later.borrow_mut().push_back(Box::new(f)));
}

/// Runs `f` as one transaction: everything it sends happens at the same
/// instant. Inside a transaction already, `f` joins it.
pub fn transaction<R>(f: impl FnOnce() -> R) -> R {
    if in_transaction() {
        return f();
    }
    let result = run_one(f);
    // What was sent while that transaction ran, from effects or from a
    // second send to the same source, happens next, one after another.
    loop {
        let Some(next) = with(|rt| rt.later.borrow_mut().pop_front()) else { break };
        run_one(next);
    }
    result
}

fn run_one<R>(f: impl FnOnce() -> R) -> R {
    with(|rt| {
        rt.in_tx.set(true);
        rt.tick.set(rt.tick.get() + 1);
        rt.stamp(rt.tick.get());
    });
    let result = f();
    while let Some(q) = with(|rt| rt.queue.borrow_mut().pop()) {
        q.node.fire();
    }
    // From here until the effects have run, what is sent waits for a
    // transaction of its own: this one's events have all been worked out.
    let commits = with(|rt| {
        rt.in_effects.set(true);
        std::mem::take(&mut *rt.commits.borrow_mut())
    });
    for c in commits {
        c();
    }
    let touched = with(|rt| std::mem::take(&mut *rt.touched.borrow_mut()));
    for n in touched {
        n.clear();
    }
    let effects = with(|rt| {
        rt.in_tx.set(false);
        std::mem::take(&mut *rt.effects.borrow_mut())
    });
    for e in effects {
        e();
    }
    with(|rt| rt.in_effects.set(false));
    result
}

pub(crate) fn add_timer(period: Duration, fire: Rc<dyn Fn() -> bool>, alive: Rc<dyn Fn() -> bool>, running: Option<Rc<dyn Fn() -> bool>>) -> u64 {
    with(|rt| {
        let id = rt.next_timer.get() + 1;
        rt.next_timer.set(id);
        rt.timers.borrow_mut().push(Timer { id, period, fire, alive, running });
        id
    })
}

/// The timers the network has asked for, as `(id, period)`, for the driver
/// to run. Timers nothing listens to any more are forgotten, and those
/// whose condition does not hold now are left out.
pub fn timers() -> Vec<(u64, Duration)> {
    let all: Vec<(u64, Duration, Rc<dyn Fn() -> bool>, Option<Rc<dyn Fn() -> bool>>)> = with(|rt| rt.timers.borrow().iter().map(|t| (t.id, t.period, t.alive.clone(), t.running.clone())).collect());
    let mut dead = vec![];
    let mut live = vec![];
    for (id, period, alive, running) in all {
        if !alive() {
            dead.push(id);
        } else if running.is_none_or(|r| r()) {
            live.push((id, period));
        }
    }
    if !dead.is_empty() {
        with(|rt| rt.timers.borrow_mut().retain(|t| !dead.contains(&t.id)));
    }
    live
}

/// Fires the timer `id`, made by [`Event::every`](crate::Event::every), in a
/// transaction of its own. Forgets it if nothing listens to it any more.
pub fn fire_timer(id: u64) {
    let fire = with(|rt| rt.timers.borrow().iter().find(|t| t.id == id).map(|t| t.fire.clone()));
    let alive = fire.map(|f| f());
    if alive == Some(false) {
        with(|rt| rt.timers.borrow_mut().retain(|t| t.id != id));
    }
}
