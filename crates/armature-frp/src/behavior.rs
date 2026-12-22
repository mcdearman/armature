//! Behaviors: values over continuous time.

use std::cell::{Cell, RefCell};
use std::rc::{Rc, Weak};

use crate::event::Event;
use crate::rt::{self, Node, Time};

/// What a behavior is underneath: a value at any time, and two facts the
/// driver uses to do no more work than it must.
pub trait Sample<T> {
    /// The value at `t`.
    fn sample_at(&self, t: Time) -> T;
    /// The number of the transaction that last changed the steps this
    /// behavior is made of. Equal versions and no motion mean an equal
    /// value.
    fn version(&self) -> u64;
    /// Whether the value can change after `t` with no event at all, as a
    /// behavior of time does. A behavior that is not moving needs no frames.
    fn moving(&self, t: Time) -> bool;
}

/// A value over continuous time: the window's width, an animated offset,
/// the app's state.
///
/// Its meaning is a function from [`Time`] to `T`. It is sampled when
/// something needs it (a frame, an event's [`snapshot`](Event::snapshot)),
/// and never otherwise.
pub struct Behavior<T>(pub(crate) Rc<dyn Sample<T>>);

impl<T> Clone for Behavior<T> {
    fn clone(&self) -> Self {
        Self(self.0.clone())
    }
}

impl<T: 'static> Behavior<T> {
    /// A behavior from its parts, for a source of one's own.
    pub fn from_sample(s: impl Sample<T> + 'static) -> Self {
        Self(Rc::new(s))
    }

    pub fn sample_at(&self, t: Time) -> T {
        self.0.sample_at(t)
    }

    /// The value now: at the current transaction's time, or the driver's.
    pub fn sample(&self) -> T {
        self.0.sample_at(rt::now())
    }

    pub fn version(&self) -> u64 {
        self.0.version()
    }

    pub fn moving(&self, t: Time) -> bool {
        self.0.moving(t)
    }

    pub fn map<U: 'static>(&self, f: impl Fn(T) -> U + 'static) -> Behavior<U> {
        Behavior::from_sample(Map { inner: self.clone(), f })
    }

    /// Two behaviors combined pointwise.
    pub fn zip<B: 'static, U: 'static>(&self, other: &Behavior<B>, f: impl Fn(T, B) -> U + 'static) -> Behavior<U> {
        Behavior::from_sample(Zip { a: self.clone(), b: other.clone(), f })
    }
}

impl<T: Clone + 'static> Behavior<T> {
    /// The same value at every time.
    pub fn constant(v: T) -> Self {
        Behavior::from_sample(Constant(v))
    }

    /// The same behavior, worked out again only when its version changes or
    /// while it moves: for values that cost something to make, such as a
    /// settings file read from disk.
    pub fn cached(&self) -> Behavior<T> {
        Behavior::from_sample(Cached { inner: self.clone(), last: RefCell::new(None) })
    }
}

struct Cached<T> {
    inner: Behavior<T>,
    last: RefCell<Option<(u64, T)>>,
}

impl<T: Clone + 'static> Sample<T> for Cached<T> {
    fn sample_at(&self, t: Time) -> T {
        let version = self.inner.version();
        if !self.inner.moving(t)
            && let Some((v, value)) = &*self.last.borrow()
            && *v == version
        {
            return value.clone();
        }
        let value = self.inner.sample_at(t);
        *self.last.borrow_mut() = Some((version, value.clone()));
        value
    }
    fn version(&self) -> u64 {
        self.inner.version()
    }
    fn moving(&self, t: Time) -> bool {
        self.inner.moving(t)
    }
}

impl<T: 'static> Behavior<Behavior<T>> {
    /// Follows whichever behavior this one holds at the time.
    pub fn switch(&self) -> Behavior<T> {
        Behavior::from_sample(Switch { outer: self.clone() })
    }
}

impl Behavior<f64> {
    /// Moves toward this behavior's value at a fixed speed, a whole step of
    /// 1.0 taking `seconds`, starting from `init`. While it is on its way
    /// it is moving; once there it is still until the target changes.
    pub fn approach(&self, init: f64, seconds: f64) -> Behavior<f64> {
        Behavior::from_sample(Approach { target: self.clone(), speed: if seconds > 0.0 { 1.0 / seconds } else { f64::INFINITY }, state: Cell::new((init, None, self.version())) })
    }

    /// The integral from the time it is first sampled, by the trapezium
    /// rule between samples. Samples should come in time order, as the
    /// driver's do.
    pub fn integral(&self) -> Behavior<f64> {
        Behavior::from_sample(Integral { rate: self.clone(), state: Cell::new(None) })
    }
}

/// Time itself, in seconds.
pub fn time() -> Behavior<Time> {
    Behavior::from_sample(TimeB)
}

struct Constant<T>(T);

impl<T: Clone> Sample<T> for Constant<T> {
    fn sample_at(&self, _: Time) -> T {
        self.0.clone()
    }
    fn version(&self) -> u64 {
        0
    }
    fn moving(&self, _: Time) -> bool {
        false
    }
}

struct TimeB;

impl Sample<Time> for TimeB {
    fn sample_at(&self, t: Time) -> Time {
        t
    }
    fn version(&self) -> u64 {
        0
    }
    fn moving(&self, _: Time) -> bool {
        true
    }
}

struct Map<A, F> {
    inner: Behavior<A>,
    f: F,
}

impl<A: 'static, B, F: Fn(A) -> B> Sample<B> for Map<A, F> {
    fn sample_at(&self, t: Time) -> B {
        (self.f)(self.inner.sample_at(t))
    }
    fn version(&self) -> u64 {
        self.inner.version()
    }
    fn moving(&self, t: Time) -> bool {
        self.inner.moving(t)
    }
}

struct Zip<A, B, F> {
    a: Behavior<A>,
    b: Behavior<B>,
    f: F,
}

impl<A: 'static, B: 'static, C, F: Fn(A, B) -> C> Sample<C> for Zip<A, B, F> {
    fn sample_at(&self, t: Time) -> C {
        (self.f)(self.a.sample_at(t), self.b.sample_at(t))
    }
    fn version(&self) -> u64 {
        self.a.version().max(self.b.version())
    }
    fn moving(&self, t: Time) -> bool {
        self.a.moving(t) || self.b.moving(t)
    }
}

struct Switch<T> {
    outer: Behavior<Behavior<T>>,
}

impl<T: 'static> Sample<T> for Switch<T> {
    fn sample_at(&self, t: Time) -> T {
        self.outer.sample_at(t).sample_at(t)
    }
    fn version(&self) -> u64 {
        self.outer.version().max(self.outer.sample().version())
    }
    fn moving(&self, t: Time) -> bool {
        self.outer.moving(t) || self.outer.sample_at(t).moving(t)
    }
}

struct Approach {
    target: Behavior<f64>,
    speed: f64,
    /// Where it was, when that was, and the target's version then.
    state: Cell<(f64, Option<Time>, u64)>,
}

impl Approach {
    fn at(&self, t: Time) -> f64 {
        let goal = self.target.sample_at(t);
        if self.speed.is_infinite() {
            return goal;
        }
        let (value, last, seen) = self.state.get();
        let version = self.target.version();
        // A new target starts the move from when it changed, not from when
        // this was last looked at.
        let from = if version != seen { rt::time_of(version).or(last).map(|c| c.max(last.unwrap_or(c))) } else { last };
        match from {
            Some(from) if t > from => {
                let step = (t - from) * self.speed;
                if (goal - value).abs() <= step { goal } else { value + step * (goal - value).signum() }
            }
            _ => value,
        }
    }
}

impl Sample<f64> for Approach {
    fn sample_at(&self, t: Time) -> f64 {
        let value = self.at(t);
        let (_, last, _) = self.state.get();
        self.state.set((value, Some(last.map_or(t, |l| l.max(t))), self.target.version()));
        value
    }
    fn version(&self) -> u64 {
        self.target.version()
    }
    fn moving(&self, t: Time) -> bool {
        let (value, _, seen) = self.state.get();
        self.target.moving(t) || seen != self.target.version() || (self.target.sample_at(t) - value).abs() > f64::EPSILON
    }
}

struct Integral {
    rate: Behavior<f64>,
    /// When it was last sampled, the rate then, and the sum so far.
    state: Cell<Option<(Time, f64, f64)>>,
}

impl Sample<f64> for Integral {
    fn sample_at(&self, t: Time) -> f64 {
        let r = self.rate.sample_at(t);
        let sum = match self.state.get() {
            Some((last, r0, sum)) if t > last => sum + (t - last) * (r0 + r) / 2.0,
            Some((_, _, sum)) => sum,
            None => 0.0,
        };
        let last = self.state.get().map_or(t, |(l, _, _)| l.max(t));
        self.state.set(Some((last, r, sum)));
        sum
    }
    fn version(&self) -> u64 {
        self.rate.version()
    }
    fn moving(&self, t: Time) -> bool {
        self.rate.moving(t) || self.rate.sample_at(t) != 0.0
    }
}

/// A step behavior made by [`Event::fold`] or [`Event::hold`]: it changes
/// when the transaction of an occurrence commits.
pub(crate) struct Hold<S, T> {
    pub rank: u32,
    pub queued: Cell<bool>,
    pub value: RefCell<S>,
    pub version: Cell<u64>,
    pub source: Event<T>,
    pub step: Box<dyn Fn(&S, T) -> S>,
}

impl<S: Clone + 'static, T: Clone + 'static> Node for Hold<S, T> {
    fn rank(&self) -> u32 {
        self.rank
    }
    fn mark(&self) -> bool {
        !self.queued.replace(true)
    }
    fn fire(self: Rc<Self>) {
        let Some(v) = self.source.current() else { return };
        // Worked out now, from the value before the transaction; set when
        // it commits.
        let next = (self.step)(&self.value.borrow(), v);
        let me = self.clone();
        rt::on_commit(move || {
            *me.value.borrow_mut() = next;
            me.version.set(rt::tick());
        });
    }
    fn clear(&self) {
        self.queued.set(false);
    }
}

impl<S: Clone + 'static, T: Clone + 'static> Sample<S> for Hold<S, T> {
    fn sample_at(&self, _: Time) -> S {
        self.value.borrow().clone()
    }
    fn version(&self) -> u64 {
        self.version.get()
    }
    fn moving(&self, _: Time) -> bool {
        false
    }
}

/// State changed in place by events: for values that cannot be cloned, such
/// as an app holding a terminal or threads. It is a step behavior like a
/// [`fold`](Event::fold), but read through borrows: [`Mut::map`] makes a
/// behavior of what is read from it.
pub struct Mut<S>(Rc<MutNode<S>>);

impl<S> Clone for Mut<S> {
    fn clone(&self) -> Self {
        Self(self.0.clone())
    }
}

struct MutNode<S> {
    value: RefCell<S>,
    version: Cell<u64>,
    /// One listener for each event that changes it.
    inputs: RefCell<Vec<Rc<dyn Node>>>,
}

struct MutInput<S, T> {
    rank: u32,
    queued: Cell<bool>,
    target: Weak<MutNode<S>>,
    source: Event<T>,
    step: Rc<dyn Fn(&mut S, T) -> bool>,
}

impl<S: 'static, T: Clone + 'static> Node for MutInput<S, T> {
    fn rank(&self) -> u32 {
        self.rank
    }
    fn mark(&self) -> bool {
        !self.queued.replace(true)
    }
    fn fire(self: Rc<Self>) {
        let (Some(v), Some(target)) = (self.source.current(), self.target.upgrade()) else { return };
        let step = self.step.clone();
        rt::on_commit(move || {
            let changed = step(&mut target.value.borrow_mut(), v);
            if changed {
                target.version.set(rt::tick());
            }
        });
    }
    fn clear(&self) {
        self.queued.set(false);
    }
}

impl<S: 'static> Mut<S> {
    pub fn new(init: S) -> Self {
        Self(Rc::new(MutNode { value: RefCell::new(init), version: Cell::new(0), inputs: RefCell::new(vec![]) }))
    }

    /// Changes it with `step` at each occurrence of `event`, when the
    /// occurrence's transaction commits. `step` says whether anything a
    /// reader could see changed. Several events can change one `Mut`; at the
    /// same moment they apply in the order they were added.
    pub fn on<T: Clone + 'static>(&self, event: &Event<T>, step: impl Fn(&mut S, T) -> bool + 'static) -> &Self {
        let node = Rc::new(MutInput { rank: event.rank() + 1, queued: Cell::new(false), target: Rc::downgrade(&self.0), source: event.clone(), step: Rc::new(step) });
        let as_node: Rc<dyn Node> = node;
        event.link(Rc::downgrade(&as_node));
        self.0.inputs.borrow_mut().push(as_node);
        self
    }

    /// A behavior of what `f` reads from the state.
    pub fn map<U: 'static>(&self, f: impl Fn(&S) -> U + 'static) -> Behavior<U> {
        Behavior::from_sample(MutMap { state: self.clone(), f })
    }

    /// A behavior of what `f` reads from the state and `other`.
    pub fn map_with<B: 'static, U: 'static>(&self, other: &Behavior<B>, f: impl Fn(&S, B) -> U + 'static) -> Behavior<U> {
        let state = self.clone();
        self.map(|_| ()).zip(other, move |(), b| f(&state.0.value.borrow(), b))
    }

    /// Reads the state now.
    pub fn with<R>(&self, f: impl FnOnce(&S) -> R) -> R {
        f(&self.0.value.borrow())
    }

    /// Changes the state now, outside any event, as a test or a driver does
    /// to a value it owns. Counts as a change.
    pub fn with_mut<R>(&self, f: impl FnOnce(&mut S) -> R) -> R {
        let r = f(&mut self.0.value.borrow_mut());
        self.0.version.set(rt::bump());
        r
    }

    pub fn version(&self) -> u64 {
        self.0.version.get()
    }

    /// The state, borrowed for as long as `self` is.
    ///
    /// # Safety
    /// Nothing may change the state while the reference lives: no
    /// transaction may run and [`with_mut`](Self::with_mut) may not be
    /// called. A driver that only runs transactions from `&mut self`
    /// methods can lend it from `&self`.
    pub unsafe fn get_unguarded(&self) -> &S {
        unsafe { self.0.value.try_borrow_unguarded().expect("the state is not being changed") }
    }
}

impl<S: 'static> Mut<S> {
    /// The state, borrowed mutably for as long as `self` is. Counts as a
    /// change.
    ///
    /// # Safety
    /// As for [`get_unguarded`](Self::get_unguarded), and nothing else may
    /// borrow the state while the reference lives.
    #[allow(clippy::mut_from_ref)]
    pub unsafe fn get_mut_unguarded(&self) -> &mut S {
        self.0.version.set(rt::bump());
        unsafe { &mut *self.0.value.as_ptr() }
    }
}

struct MutMap<S, F> {
    state: Mut<S>,
    f: F,
}

impl<S: 'static, U, F: Fn(&S) -> U> Sample<U> for MutMap<S, F> {
    fn sample_at(&self, _: Time) -> U {
        (self.f)(&self.state.0.value.borrow())
    }
    fn version(&self) -> u64 {
        self.state.version()
    }
    fn moving(&self, _: Time) -> bool {
        false
    }
}

/// A step behavior set from outside the network, between transactions:
/// the system's light or dark scheme, read when the window asks.
pub struct Var<T>(Rc<(RefCell<T>, Cell<u64>)>);

impl<T> Clone for Var<T> {
    fn clone(&self) -> Self {
        Self(self.0.clone())
    }
}

impl<T: Clone + PartialEq + 'static> Var<T> {
    pub fn new(v: T) -> Self {
        Self(Rc::new((RefCell::new(v), Cell::new(0))))
    }

    /// Sets it; a different value counts as a change.
    pub fn set(&self, v: T) {
        if *self.0.0.borrow() != v {
            *self.0.0.borrow_mut() = v;
            self.0.1.set(rt::bump());
        }
    }

    pub fn behavior(&self) -> Behavior<T> {
        Behavior::from_sample(self.clone())
    }
}

impl<T: Clone> Sample<T> for Var<T> {
    fn sample_at(&self, _: Time) -> T {
        self.0.0.borrow().clone()
    }
    fn version(&self) -> u64 {
        self.0.1.get()
    }
    fn moving(&self, _: Time) -> bool {
        false
    }
}
