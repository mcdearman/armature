//! Events: values that happen at moments. An event has at most one
//! occurrence in a transaction, and a transaction is one moment.

use std::cell::{Cell, RefCell};
use std::rc::{Rc, Weak};
use std::time::Duration;

use crate::behavior::{Behavior, Hold, Sample};
use crate::rt::{self, Node};

pub(crate) struct EventNode<T> {
    rank: u32,
    queued: Cell<bool>,
    value: RefCell<Option<T>>,
    compute: Box<dyn Fn() -> Option<T>>,
    children: RefCell<Vec<Weak<dyn Node>>>,
}

impl<T: Clone + 'static> Node for EventNode<T> {
    fn rank(&self) -> u32 {
        self.rank
    }

    fn mark(&self) -> bool {
        !self.queued.replace(true)
    }

    fn fire(self: Rc<Self>) {
        let Some(v) = (self.compute)() else { return };
        *self.value.borrow_mut() = Some(v);
        let mut children = self.children.borrow_mut();
        children.retain(|c| c.strong_count() > 0);
        for c in children.iter().filter_map(Weak::upgrade) {
            if c.mark() {
                rt::schedule(c);
            }
        }
    }

    fn clear(&self) {
        self.queued.set(false);
        self.value.borrow_mut().take();
    }
}

/// Values at discrete moments: a click, a message from a thread, a timer.
///
/// Its meaning is a list of `(Time, T)` in time order, at most one to a
/// moment. Combinators make new events from old; nothing is computed until
/// a source fires, and then only what depends on it.
pub struct Event<T>(pub(crate) Rc<EventNode<T>>);

impl<T> Clone for Event<T> {
    fn clone(&self) -> Self {
        Self(self.0.clone())
    }
}

impl<T: Clone + 'static> Event<T> {
    fn derived(rank: u32, compute: impl Fn() -> Option<T> + 'static) -> Self {
        Self(Rc::new(EventNode { rank, queued: Cell::new(false), value: RefCell::new(None), compute: Box::new(compute), children: RefCell::new(vec![]) }))
    }

    pub(crate) fn rank(&self) -> u32 {
        self.0.rank
    }

    /// Its occurrence in the current transaction, if it has one.
    pub fn current(&self) -> Option<T> {
        self.0.value.borrow().clone()
    }

    pub(crate) fn link(&self, child: Weak<dyn Node>) {
        self.0.children.borrow_mut().push(child);
    }

    fn child<U: Clone + 'static>(&self, f: impl Fn(T) -> Option<U> + 'static) -> Event<U> {
        let parent = self.clone();
        let e = Event::derived(self.rank() + 1, move || parent.current().and_then(&f));
        let weak: Weak<dyn Node> = Rc::downgrade(&(e.0.clone() as Rc<dyn Node>));
        self.link(weak);
        e
    }

    /// An event that never happens.
    pub fn never() -> Self {
        Event::derived(0, || None)
    }

    pub fn map<U: Clone + 'static>(&self, f: impl Fn(T) -> U + 'static) -> Event<U> {
        self.child(move |v| Some(f(v)))
    }

    pub fn filter(&self, f: impl Fn(&T) -> bool + 'static) -> Event<T> {
        self.child(move |v| f(&v).then_some(v))
    }

    pub fn filter_map<U: Clone + 'static>(&self, f: impl Fn(T) -> Option<U> + 'static) -> Event<U> {
        self.child(f)
    }

    /// Both events. When both happen at once, `f` makes one occurrence of
    /// the two.
    pub fn merge_with(&self, other: &Event<T>, f: impl Fn(T, T) -> T + 'static) -> Event<T> {
        let (a, b) = (self.clone(), other.clone());
        let e = Event::derived(self.rank().max(other.rank()) + 1, move || match (a.current(), b.current()) {
            (Some(x), Some(y)) => Some(f(x, y)),
            (x, y) => x.or(y),
        });
        let weak: Weak<dyn Node> = Rc::downgrade(&(e.0.clone() as Rc<dyn Node>));
        self.link(weak.clone());
        other.link(weak);
        e
    }

    /// Both events. When both happen at once, this one's occurrence wins.
    pub fn merge(&self, other: &Event<T>) -> Event<T> {
        self.merge_with(other, |x, _| x)
    }

    /// Each occurrence, with what `b` was just before it.
    pub fn snapshot<B: 'static, U: Clone + 'static>(&self, b: &Behavior<B>, f: impl Fn(T, B) -> U + 'static) -> Event<U> {
        let b = b.clone();
        self.child(move |v| Some(f(v, b.sample())))
    }

    /// Only the occurrences while `open` is true.
    pub fn gate(&self, open: &Behavior<bool>) -> Event<T> {
        let open = open.clone();
        self.child(move |v| open.sample().then_some(v))
    }

    /// The same occurrences, each in the transaction after its own. For
    /// feeding an event back into what makes it, as a hook's command does.
    pub fn delay(&self) -> Event<T> {
        let sink = Sink::new();
        let out = sink.event();
        let listener = self.listen(move |v| sink.send(v));
        // The delayed event keeps its listener alive.
        let keep = Rc::new(listener);
        out.filter_map(move |v| {
            let _ = &keep;
            Some(v)
        })
    }

    /// A step behavior: `init` until the first occurrence, then each
    /// occurrence's value from just after it.
    pub fn hold(&self, init: T) -> Behavior<T> {
        self.fold(init, |_, v| v)
    }

    /// A step behavior made by folding each occurrence into the last value.
    pub fn fold<S: Clone + 'static>(&self, init: S, f: impl Fn(&S, T) -> S + 'static) -> Behavior<S> {
        let node = Rc::new(Hold { rank: self.rank() + 1, queued: Cell::new(false), value: RefCell::new(init), version: Cell::new(0), source: self.clone(), step: Box::new(f) });
        let weak: Weak<dyn Node> = Rc::downgrade(&(node.clone() as Rc<dyn Node>));
        self.link(weak);
        Behavior(node as Rc<dyn Sample<S>>)
    }

    /// Calls `f` with each occurrence once its transaction has committed.
    /// Stops when the [`Listener`] is dropped.
    pub fn listen(&self, f: impl Fn(T) + 'static) -> Listener {
        let node = Rc::new(ListenNode { rank: self.rank() + 1, queued: Cell::new(false), source: self.clone(), f: Rc::new(f) });
        let weak: Weak<dyn Node> = Rc::downgrade(&(node.clone() as Rc<dyn Node>));
        self.link(weak);
        Listener(Some(node))
    }

}

impl Event<()> {
    /// An occurrence every `period`, timed by the driver.
    pub fn every(period: Duration) -> Event<()> {
        every(period)
    }

    /// An occurrence every `period` while `running` is true; see
    /// [`every_while`].
    pub fn every_while(period: Duration, running: &Behavior<bool>) -> Event<()> {
        every_while(period, running)
    }
}

/// An occurrence every `period`, timed by the driver (see [`rt::timers`]).
pub fn every(period: Duration) -> Event<()> {
    timer(period, None)
}

/// An occurrence every `period` while `running` is true, the first a whole
/// `period` after it became true: a timer that starts afresh each time its
/// condition comes to hold, as a wait or a blinking caret wants.
pub fn every_while(period: Duration, running: &Behavior<bool>) -> Event<()> {
    let running = running.clone();
    timer(period, Some(Rc::new(move || running.sample())))
}

fn timer(period: Duration, running: Option<Rc<dyn Fn() -> bool>>) -> Event<()> {
    let sink = Sink::new();
    let event = sink.event();
    let weak = Rc::downgrade(&sink.event.0);
    let pending = Rc::downgrade(&sink.pending);
    let (w2, p2) = (weak.clone(), pending.clone());
    rt::add_timer(
        period,
        Rc::new(move || match (weak.upgrade(), pending.upgrade()) {
            (Some(node), Some(pending)) => {
                Sink { event: Event(node), pending }.send(());
                true
            }
            _ => false,
        }),
        Rc::new(move || w2.strong_count() > 0 && p2.strong_count() > 0),
        running,
    );
    event
}

struct ListenNode<T> {
    rank: u32,
    queued: Cell<bool>,
    source: Event<T>,
    f: Rc<dyn Fn(T)>,
}

impl<T: Clone + 'static> Node for ListenNode<T> {
    fn rank(&self) -> u32 {
        self.rank
    }

    fn mark(&self) -> bool {
        !self.queued.replace(true)
    }

    fn fire(self: Rc<Self>) {
        if let Some(v) = self.source.current() {
            let f = self.f.clone();
            rt::on_effect(move || f(v));
        }
    }

    fn clear(&self) {
        self.queued.set(false);
    }
}

/// Keeps a [`listen`](Event::listen) going; dropping it stops it.
#[must_use = "the listener stops when this is dropped"]
pub struct Listener(Option<Rc<dyn std::any::Any>>);

impl Listener {
    /// Keeps it going for as long as the program runs.
    pub fn forever(mut self) {
        if let Some(n) = self.0.take() {
            std::mem::forget(n);
        }
    }
}

/// Where outside occurrences come in: input from the window, a message
/// from a thread passed on by the driver, a test.
pub struct Sink<T> {
    event: Event<T>,
    pending: Rc<RefCell<Option<T>>>,
}

impl<T> Clone for Sink<T> {
    fn clone(&self) -> Self {
        Self { event: self.event.clone(), pending: self.pending.clone() }
    }
}

impl<T: Clone + 'static> Default for Sink<T> {
    fn default() -> Self {
        Self::new()
    }
}

impl<T: Clone + 'static> Sink<T> {
    pub fn new() -> Self {
        let pending: Rc<RefCell<Option<T>>> = Rc::new(RefCell::new(None));
        let p = pending.clone();
        let event = Event::derived(0, move || p.borrow_mut().take());
        Self { event, pending }
    }

    pub fn event(&self) -> Event<T> {
        self.event.clone()
    }

    /// Fires the event. Outside a transaction this starts one; inside, the
    /// occurrence belongs to it, unless this sink has fired in it already,
    /// when it goes to the next transaction.
    pub fn send(&self, v: T) {
        if rt::in_effects() {
            let again = self.clone();
            rt::defer(move || again.send(v));
            return;
        }
        rt::transaction(|| {
            if self.pending.borrow().is_some() || self.event.0.queued.get() {
                let again = self.clone();
                rt::defer(move || again.send(v));
                return;
            }
            *self.pending.borrow_mut() = Some(v);
            let node: Rc<dyn Node> = self.event.0.clone();
            if node.mark() {
                rt::schedule(node);
            }
        })
    }
}
