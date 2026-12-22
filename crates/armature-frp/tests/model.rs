//! The library against its meaning. A slow, obvious model, where an event
//! is a list of `(time, value)` and a behavior a function of time, says
//! what each network should give; random inputs check that it does.

use std::cell::RefCell;
use std::rc::Rc;

use armature_frp::*;
use proptest::prelude::*;

/// An input: at `time`, which of two sources fired, with what.
#[derive(Clone, Debug)]
struct Input {
    time: u32,
    left: bool,
    value: i64,
}

fn inputs() -> impl Strategy<Value = Vec<Input>> {
    prop::collection::vec((0u32..4, any::<bool>(), -50i64..50), 0..40).prop_map(|steps| {
        // Times go forward, sometimes staying put, which makes the two
        // sources fire at the same moment.
        let mut t = 0;
        steps
            .into_iter()
            .map(|(dt, left, value)| {
                t += dt;
                Input { time: t, left, value }
            })
            .collect()
    })
}

/// The model's events: each source's occurrences, one moment at a time.
fn occurrences(ins: &[Input], left: bool) -> Vec<(u32, i64)> {
    // At most one occurrence per source per moment: a second one at the
    // same time goes to a later transaction, which the model gives as the
    // same time, in order.
    ins.iter().filter(|i| i.left == left).map(|i| (i.time, i.value)).collect()
}

proptest! {
    #[test]
    fn the_network_agrees_with_the_model(ins in inputs()) {
        let a = Sink::new();
        let b = Sink::new();
        // sum of a, sum of b, and a's occurrences paired with b's sum just
        // before them.
        let sum_a = a.event().fold(0i64, |s, v| s + v);
        let sum_b = b.event().fold(0i64, |s, v| s + v);
        let total = sum_a.zip(&sum_b, |x, y| x + y);
        let paired = a.event().snapshot(&sum_b, |v, s| (v, s));
        let doubled = a.event().map(|v| v * 2).filter(|v| v % 3 != 0);
        let log = Rc::new(RefCell::new(vec![]));
        let l = log.clone();
        let _keep = paired.listen(move |p| l.borrow_mut().push(p));
        let dlog = Rc::new(RefCell::new(vec![]));
        let d = dlog.clone();
        let _keep2 = doubled.listen(move |v| d.borrow_mut().push(v));

        // Feed it, one moment at a time: everything at one time goes in one
        // transaction, as the driver would if it came together.
        let mut i = 0;
        while i < ins.len() {
            let t = ins[i].time;
            let mut j = i;
            while j < ins.len() && ins[j].time == t { j += 1; }
            set_now(t as f64);
            let batch = ins[i..j].to_vec();
            transaction(|| for inp in &batch {
                if inp.left { a.send(inp.value) } else { b.send(inp.value) }
            });

            // After moment t, a behavior holds everything at or before t.
            let model_a: i64 = occurrences(&ins, true).iter().filter(|o| o.0 <= t).map(|o| o.1).sum();
            let model_b: i64 = occurrences(&ins, false).iter().filter(|o| o.0 <= t).map(|o| o.1).sum();
            prop_assert_eq!(sum_a.sample(), model_a);
            prop_assert_eq!(sum_b.sample(), model_b);
            prop_assert_eq!(total.sample(), model_a + model_b);
            i = j;
        }

        // map and filter are pointwise on occurrences.
        let model_doubled: Vec<i64> = occurrences(&ins, true).iter().map(|o| o.1 * 2).filter(|v| v % 3 != 0).collect();
        prop_assert_eq!(&*dlog.borrow(), &model_doubled);

        // A snapshot sees b's sum from before its own transaction commits.
        // A second send to a source in one moment goes to a later
        // transaction, after that moment's first ones have committed.
        let mut model_paired = vec![];
        let mut sum_b_now = 0;
        let mut k = 0;
        while k < ins.len() {
            let t = ins[k].time;
            let mut m = k;
            while m < ins.len() && ins[m].time == t { m += 1; }
            let moment = &ins[k..m];
            // The first transaction holds the first a and the first b.
            let first_a = moment.iter().position(|x| x.left);
            let first_b = moment.iter().position(|x| !x.left);
            if let Some(fa) = first_a { model_paired.push((moment[fa].value, sum_b_now)); }
            if let Some(fb) = first_b { sum_b_now += moment[fb].value; }
            // Then the rest, in the order they were sent, each deferred to
            // a transaction of its own.
            for (idx, x) in moment.iter().enumerate() {
                if Some(idx) == first_a || Some(idx) == first_b { continue; }
                if x.left { model_paired.push((x.value, sum_b_now)); } else { sum_b_now += x.value; }
            }
            k = m;
        }
        prop_assert_eq!(&*log.borrow(), &model_paired);
    }
}
