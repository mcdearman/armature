//! Fingers on a touch screen, as the pointer that widgets know.
//!
//! One finger is the pointer: it arrives where it lands, presses, moves
//! and lets go, and then leaves, so nothing stays hovered after it. A
//! second finger turns the touch into a pinch: the first finger's press is
//! taken back (let go far from anything, so nothing it was on is clicked)
//! and the two fingers spreading or closing zoom about the point between
//! them, until every finger is lifted. Scrolling by dragging is left to
//! the scrolling widgets, which know whether they can scroll: see
//! [`Cx::touch`](crate::Cx::touch).

use armature_render::Point;

use crate::event::{Event, PointerButton};

/// Where a press is let go when it is taken back: far from every widget.
pub(crate) const AWAY: Point = Point { x: f32::MIN, y: f32::MIN };

fn distance(a: Point, b: Point) -> f32 {
    (a.x - b.x).hypot(a.y - b.y)
}

/// What a finger did, as the platform reports it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Phase {
    Started,
    Moved,
    Ended,
    /// The system took the touch over, as for a gesture of its own.
    Cancelled,
}

/// The fingers on the screen, turned into pointer events.
#[derive(Debug, Default)]
pub(crate) struct Fingers {
    /// The finger that is the pointer, and where it is.
    pointer: Option<(u64, Point)>,
    /// The second finger of a pinch, and where it is.
    second: Option<(u64, Point)>,
    /// How far apart the two fingers of a pinch were at the last event.
    spread: f32,
    /// The pointer's press has been let go already, by a pinch or a cancel.
    let_go: bool,
    /// Fingers still down from a touch that is over as far as widgets know:
    /// a pinch's, after one of its two has lifted. Nothing more is heard
    /// until they are all up.
    lingering: Vec<u64>,
}

impl Fingers {
    /// The events for one finger's change, in logical pixels.
    pub(crate) fn touch(&mut self, id: u64, phase: Phase, pos: Point) -> Vec<Event> {
        if self.lingering.contains(&id) {
            if matches!(phase, Phase::Ended | Phase::Cancelled) {
                self.lingering.retain(|&f| f != id);
            }
            return vec![];
        }
        match phase {
            Phase::Started => {
                if self.pointer.is_none() && self.lingering.is_empty() {
                    self.pointer = Some((id, pos));
                    self.let_go = false;
                    return vec![Event::PointerMoved { pos }, Event::PointerPressed { pos, button: PointerButton::Primary }];
                }
                match (self.pointer, self.second) {
                    (Some((_, first)), None) => {
                        self.second = Some((id, pos));
                        self.spread = distance(first, pos);
                        self.take_back()
                    }
                    // A third finger, or one landing as a pinch ends, plays no part.
                    _ => {
                        self.lingering.push(id);
                        vec![]
                    }
                }
            }
            Phase::Moved => {
                if let Some((first, at)) = &mut self.pointer
                    && *first == id
                {
                    if *at == pos {
                        return vec![];
                    }
                    *at = pos;
                } else if let Some((second, at)) = &mut self.second
                    && *second == id
                {
                    if *at == pos {
                        return vec![];
                    }
                    *at = pos;
                } else {
                    return vec![];
                }
                match (self.pointer, self.second) {
                    (Some((_, a)), Some((_, b))) => {
                        let spread = distance(a, b);
                        let factor = if self.spread > 1.0 { spread / self.spread } else { 1.0 };
                        self.spread = spread;
                        vec![Event::Pinch { pos: Point::new((a.x + b.x) * 0.5, (a.y + b.y) * 0.5), factor }]
                    }
                    _ if self.let_go => vec![],
                    _ => vec![Event::PointerMoved { pos }],
                }
            }
            Phase::Ended | Phase::Cancelled => {
                let pointer = self.pointer.is_some_and(|(f, _)| f == id);
                let second = self.second.is_some_and(|(f, _)| f == id);
                if !pointer && !second {
                    return vec![];
                }
                if self.second.is_some() {
                    // One of a pinch's two lifts: the pinch is over, and the other
                    // finger is heard no more.
                    let other = if pointer { self.second } else { self.pointer };
                    self.lingering.extend(other.map(|(f, _)| f));
                    self.pointer = None;
                    self.second = None;
                    return vec![];
                }
                self.pointer = None;
                if self.let_go {
                    vec![]
                } else if phase == Phase::Cancelled {
                    vec![Event::PointerReleased { pos: AWAY, button: PointerButton::Primary }, Event::PointerLeft]
                } else {
                    vec![Event::PointerReleased { pos, button: PointerButton::Primary }, Event::PointerLeft]
                }
            }
        }
    }

    /// Lets go of the pointer's press without a click.
    fn take_back(&mut self) -> Vec<Event> {
        if std::mem::replace(&mut self.let_go, true) {
            return vec![];
        }
        vec![Event::PointerReleased { pos: AWAY, button: PointerButton::Primary }, Event::PointerLeft]
    }

    /// Whether a finger is down.
    #[cfg(test)]
    fn any_down(&self) -> bool {
        self.pointer.is_some() || self.second.is_some() || !self.lingering.is_empty()
    }

    /// Forgets every finger, as when the app is put away with fingers down.
    pub(crate) fn clear(&mut self) -> Vec<Event> {
        let events = if self.pointer.is_some() && !self.let_go { self.take_back() } else { vec![] };
        *self = Self::default();
        events
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(x: f32, y: f32) -> Point {
        Point::new(x, y)
    }

    #[test]
    fn a_tap_is_a_click_and_then_the_pointer_leaves() {
        let mut f = Fingers::default();
        assert_eq!(f.touch(7, Phase::Started, p(10.0, 20.0)), vec![
            Event::PointerMoved { pos: p(10.0, 20.0) },
            Event::PointerPressed { pos: p(10.0, 20.0), button: PointerButton::Primary }
        ]);
        assert_eq!(f.touch(7, Phase::Ended, p(10.0, 20.0)), vec![
            Event::PointerReleased { pos: p(10.0, 20.0), button: PointerButton::Primary },
            Event::PointerLeft
        ]);
        assert!(!f.any_down());
    }

    #[test]
    fn a_drag_moves_the_pointer_with_the_button_held() {
        let mut f = Fingers::default();
        f.touch(1, Phase::Started, p(0.0, 0.0));
        assert_eq!(f.touch(1, Phase::Moved, p(0.0, 30.0)), vec![Event::PointerMoved { pos: p(0.0, 30.0) }]);
        assert_eq!(f.touch(1, Phase::Moved, p(0.0, 30.0)), vec![], "no movement, no event");
        assert_eq!(f.touch(1, Phase::Ended, p(0.0, 40.0))[0], Event::PointerReleased { pos: p(0.0, 40.0), button: PointerButton::Primary });
    }

    #[test]
    fn a_cancelled_touch_clicks_nothing() {
        let mut f = Fingers::default();
        f.touch(1, Phase::Started, p(5.0, 5.0));
        assert_eq!(f.touch(1, Phase::Cancelled, p(5.0, 5.0)), vec![
            Event::PointerReleased { pos: AWAY, button: PointerButton::Primary },
            Event::PointerLeft
        ]);
    }

    #[test]
    fn two_fingers_take_back_the_press_and_pinch() {
        let mut f = Fingers::default();
        f.touch(1, Phase::Started, p(100.0, 100.0));
        assert_eq!(f.touch(2, Phase::Started, p(200.0, 100.0)), vec![
            Event::PointerReleased { pos: AWAY, button: PointerButton::Primary },
            Event::PointerLeft
        ]);
        // Spreading from 100 apart to 200 apart doubles the zoom, about the middle.
        assert_eq!(f.touch(2, Phase::Moved, p(300.0, 100.0)), vec![Event::Pinch { pos: p(200.0, 100.0), factor: 2.0 }]);
        assert_eq!(f.touch(1, Phase::Moved, p(200.0, 100.0)), vec![Event::Pinch { pos: p(250.0, 100.0), factor: 0.5 }]);
        // One lifts: the pinch is over, and the other is not a new pointer.
        assert_eq!(f.touch(1, Phase::Ended, p(200.0, 100.0)), vec![]);
        assert_eq!(f.touch(2, Phase::Moved, p(310.0, 100.0)), vec![]);
        assert!(f.any_down());
        assert_eq!(f.touch(2, Phase::Ended, p(310.0, 100.0)), vec![]);
        assert!(!f.any_down());
        // The next touch is a pointer again.
        assert_eq!(f.touch(3, Phase::Started, p(1.0, 1.0)).len(), 2);
    }

    #[test]
    fn a_third_finger_plays_no_part() {
        let mut f = Fingers::default();
        f.touch(1, Phase::Started, p(0.0, 0.0));
        f.touch(2, Phase::Started, p(100.0, 0.0));
        assert_eq!(f.touch(3, Phase::Started, p(50.0, 50.0)), vec![]);
        assert_eq!(f.touch(3, Phase::Moved, p(60.0, 50.0)), vec![]);
        assert_eq!(f.touch(2, Phase::Moved, p(200.0, 0.0)), vec![Event::Pinch { pos: p(100.0, 0.0), factor: 2.0 }]);
    }

    #[test]
    fn put_away_with_a_finger_down_lets_go_without_a_click() {
        let mut f = Fingers::default();
        f.touch(1, Phase::Started, p(5.0, 5.0));
        assert_eq!(f.clear()[0], Event::PointerReleased { pos: AWAY, button: PointerButton::Primary });
        assert!(!f.any_down());
        assert_eq!(f.clear(), vec![]);
    }
}
