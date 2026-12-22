//! # Functional reactive programming for Armature
//!
//! Conal Elliott's model, run push-pull. A [`Behavior<T>`] is a value over
//! continuous time, `Time -> T`; an [`Event<T>`] is a list of values at
//! moments, `[(Time, T)]`. An app is a network of them, built once when it
//! starts: inputs come in through [`Sink`]s and [`Var`]s, and outputs are
//! behaviors (the view, the title) and events (effects).
//!
//! Events are pushed: when a source fires, a [`transaction`] carries the
//! occurrence through everything that depends on it, in rank order, so no
//! node sees half an update. Behaviors are pulled: they are worked out only
//! when sampled, at a frame or at an event. A behavior knows whether it is
//! [`moving`](Behavior::moving), so a driver draws frames only while
//! something on screen depends on time.
//!
//! ```
//! use armature_frp::{Sink, transaction};
//!
//! let clicks = Sink::<()>::new();
//! let count = clicks.event().fold(0, |n, ()| n + 1);
//! let label = count.map(|n| format!("{n} clicks"));
//! clicks.send(());
//! clicks.send(());
//! assert_eq!(label.sample(), "2 clicks");
//! # let _ = transaction(|| ());
//! ```
//!
//! State changes when the transaction it happens in commits: everything in
//! that transaction sees the value from before it, which is what
//! [`Event::snapshot`] reads.

mod behavior;
mod event;
mod rt;

pub use behavior::{time, Behavior, Mut, Sample, Var};
pub use event::{every, every_while, Event, Listener, Sink};
pub use rt::{fire_timer, now, set_now, timers, transaction, Time};
