//! The laws the library keeps, each checked on a small network.

use std::cell::RefCell;
use std::rc::Rc;
use std::time::Duration;

use armature_frp::*;

fn record<T: Clone + 'static>(e: &Event<T>) -> (Rc<RefCell<Vec<T>>>, Listener) {
    let log = Rc::new(RefCell::new(vec![]));
    let l = log.clone();
    let listener = e.listen(move |v| l.borrow_mut().push(v));
    (log, listener)
}

#[test]
fn map_and_filter_follow_the_source() {
    let s = Sink::new();
    let evens = s.event().filter(|n: &i32| n % 2 == 0).map(|n| n * 10);
    let (log, _l) = record(&evens);
    for n in 1..=4 {
        s.send(n);
    }
    assert_eq!(*log.borrow(), vec![20, 40]);
}

#[test]
fn a_diamond_fires_once_with_both_sides_updated() {
    // e feeds a and b, which meet again in c: c must see both of this
    // transaction's values, once, never one new and one old.
    let s = Sink::new();
    let a = s.event().map(|n: i32| n + 1);
    let b = s.event().map(|n| n * 2);
    let c = a.merge_with(&b, |x, y| x * 1000 + y);
    let (log, _l) = record(&c);
    s.send(3);
    s.send(5);
    assert_eq!(*log.borrow(), vec![4006, 6010]);
}

#[test]
fn a_hold_changes_after_its_transaction() {
    let s = Sink::new();
    let held = s.event().hold(0);
    // In the transaction of an occurrence, a snapshot sees the value from
    // before it.
    let seen = s.event().snapshot(&held, |new, old| (old, new));
    let (log, _l) = record(&seen);
    s.send(1);
    s.send(2);
    assert_eq!(*log.borrow(), vec![(0, 1), (1, 2)]);
    assert_eq!(held.sample(), 2);
}

#[test]
fn sends_in_one_transaction_are_simultaneous() {
    let a = Sink::new();
    let b = Sink::new();
    let both = a.event().merge(&b.event());
    let (log, _l) = record(&both);
    transaction(|| {
        a.send("a");
        b.send("b");
    });
    // One moment, one occurrence, and the left one wins.
    assert_eq!(*log.borrow(), vec!["a"]);
}

#[test]
fn a_second_send_to_one_source_goes_to_the_next_transaction() {
    let s = Sink::new();
    let count = s.event().fold(0, |n, _: ()| n + 1);
    let (log, _l) = record(&s.event());
    transaction(|| {
        s.send(());
        s.send(());
    });
    assert_eq!(log.borrow().len(), 2);
    assert_eq!(count.sample(), 2);
}

#[test]
fn what_an_effect_sends_happens_in_a_later_transaction() {
    let s = Sink::new();
    let echo = Sink::new();
    let e2 = echo.clone();
    let _l = s.event().listen(move |n: i32| {
        if n < 3 {
            e2.send(n + 1);
        }
    });
    let all = s.event().merge(&echo.event());
    let (log, _l2) = record(&all);
    s.send(1);
    assert_eq!(*log.borrow(), vec![1, 2]);
}

#[test]
fn delay_feeds_back_without_looping_forever_in_one_moment() {
    // A hook that runs a command on an event that the command makes:
    // delayed, it happens once per transaction.
    let input = Sink::new();
    let looped: Rc<RefCell<Option<Event<i32>>>> = Rc::new(RefCell::new(None));
    let out = input.event().map(|n: i32| n + 1);
    let fed = out.filter(|n| *n < 5).delay();
    let total = out.merge(&fed.map(|n| n + 1));
    *looped.borrow_mut() = Some(total.clone());
    let (log, _l) = record(&total);
    input.send(1);
    assert_eq!(*log.borrow(), vec![2, 3]);
}

#[test]
fn a_mut_changes_in_place_and_counts_only_real_changes() {
    let s = Sink::new();
    let state = Mut::new(vec![1]);
    state.on(&s.event(), |v: &mut Vec<i32>, n: i32| {
        if n == 0 {
            return false;
        }
        v.push(n);
        true
    });
    let len = state.map(|v| v.len());
    let v0 = len.version();
    s.send(0);
    assert_eq!(len.version(), v0, "a step that changed nothing keeps the version");
    s.send(7);
    assert!(len.version() > v0);
    assert_eq!(len.sample(), 2);
}

#[test]
fn only_time_and_animations_move() {
    set_now(0.0);
    let s = Sink::new();
    let target = s.event().hold(0.0);
    assert!(!target.moving(0.0));
    assert!(time().moving(0.0));
    let x = target.approach(0.0, 0.5);
    assert_eq!(x.sample_at(0.0), 0.0);
    assert!(!x.moving(0.0));
    set_now(1.0);
    s.send(1.0);
    assert!(x.moving(1.0));
    assert_eq!(x.sample_at(1.0), 0.0);
    assert!((x.sample_at(1.25) - 0.5).abs() < 1e-9);
    assert_eq!(x.sample_at(2.0), 1.0);
    assert!(!x.moving(2.0), "settled, so no more frames");
}

#[test]
fn the_integral_of_a_constant_rate_is_a_line() {
    let rate = Behavior::constant(2.0);
    let pos = rate.integral();
    assert_eq!(pos.sample_at(1.0), 0.0);
    assert!((pos.sample_at(1.5) - 1.0).abs() < 1e-9);
    assert!((pos.sample_at(3.0) - 4.0).abs() < 1e-9);
}

#[test]
fn switch_follows_the_held_behavior() {
    let s = Sink::new();
    let a = Behavior::constant(1);
    let b = Behavior::constant(2);
    let which = s.event().map(move |pick: bool| if pick { b.clone() } else { a.clone() }).hold(Behavior::constant(0));
    let v = which.switch();
    assert_eq!(v.sample(), 0);
    s.send(false);
    assert_eq!(v.sample(), 1);
    s.send(true);
    assert_eq!(v.sample(), 2);
}

#[test]
fn versions_change_with_vars_and_transactions() {
    let var = Var::new(1);
    let s = Sink::new();
    let held = s.event().hold(0);
    let both = var.behavior().zip(&held, |a, b| a + b);
    let v0 = both.version();
    var.set(1);
    assert_eq!(both.version(), v0, "setting the same value is no change");
    var.set(2);
    let v1 = both.version();
    assert!(v1 > v0);
    s.send(5);
    assert!(both.version() > v1);
    assert_eq!(both.sample(), 7);
}

#[test]
fn timers_fire_their_events_and_go_when_unheard() {
    let tick = Event::every(Duration::from_millis(250));
    let count = tick.fold(0, |n, ()| n + 1);
    let mine = timers().into_iter().find(|t| t.1 == Duration::from_millis(250)).expect("asked for").0;
    fire_timer(mine);
    fire_timer(mine);
    assert_eq!(count.sample(), 2);
    drop(count);
    drop(tick);
    fire_timer(mine);
    assert!(timers().iter().all(|t| t.0 != mine));
}

#[test]
fn a_dropped_listener_hears_nothing() {
    let s = Sink::new();
    let (log, l) = record(&s.event());
    s.send(1);
    drop(l);
    s.send(2);
    assert_eq!(*log.borrow(), vec![1]);
}

#[test]
fn a_cached_behavior_is_worked_out_once_per_change() {
    let s = Sink::new();
    let made = Rc::new(std::cell::Cell::new(0));
    let m = made.clone();
    let b = s.event().hold(1).map(move |n| {
        m.set(m.get() + 1);
        n * 10
    });
    let c = b.cached();
    assert_eq!((c.sample(), c.sample()), (10, 10));
    assert_eq!(made.get(), 1);
    s.send(2);
    assert_eq!((c.sample(), c.sample()), (20, 20));
    assert_eq!(made.get(), 2);
}

#[test]
fn what_a_commit_sends_happens_in_the_next_transaction() {
    // A state change that says something happened, as an app's `Mut` step
    // may: the send waits for its own transaction rather than being lost.
    let input = Sink::new();
    let said = Sink::new();
    let state = Mut::new(0);
    let s2 = said.clone();
    state.on(&input.event(), move |n: &mut i32, v: i32| {
        *n += v;
        s2.send(*n);
        true
    });
    let (log, _l) = record(&said.event());
    input.send(2);
    input.send(3);
    assert_eq!(*log.borrow(), vec![2, 5]);
}

#[test]
fn a_timer_runs_only_while_its_condition_holds() {
    let on = Sink::new();
    let running = on.event().hold(false);
    let tick = Event::every_while(Duration::from_millis(333), &running);
    let count = tick.fold(0, |n, ()| n + 1);
    let mine = || timers().into_iter().find(|t| t.1 == Duration::from_millis(333)).map(|t| t.0);
    assert_eq!(mine(), None, "not while it does not hold");
    on.send(true);
    let id = mine().expect("listed once it holds");
    fire_timer(id);
    assert_eq!(count.sample(), 1);
    on.send(false);
    assert_eq!(mine(), None);
    drop(count);
    drop(tick);
    on.send(true);
    assert!(timers().iter().all(|t| t.0 != id), "forgotten once nothing listens");
}
