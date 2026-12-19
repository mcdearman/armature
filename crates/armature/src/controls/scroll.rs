use std::time::Instant;

use armature_render::{Point, Rect};

use crate::core::Cx;
use crate::event::{Event, PointerButton, Status};

/// What a scrolling widget reads to place and paint its content.
#[derive(Default)]
pub struct ScrollState {
    /// How far the content has moved up, in logical pixels.
    pub offset: f32,
    /// A thumb drag in progress: where the pointer started, and the offset then.
    pub drag: Option<(f32, f32)>,
    pub hovered: bool,
    /// A finger on the content, which may become a scroll.
    finger: Option<Finger>,
    /// Scrolling on after the finger has gone: pixels a second, and when
    /// the offset was last moved by it.
    fling: Option<(f32, Instant)>,
}

/// A finger pressed on the content of a scrolling widget.
#[derive(Clone, Copy, Debug)]
struct Finger {
    /// Where it went down, and the offset then (from where scrolling
    /// started, once it has).
    from: Point,
    offset: f32,
    scrolling: bool,
    /// Where it was last, and when, for its speed.
    last: (f32, Instant),
    /// Pixels a second, upward positive, smoothed.
    speed: f32,
}

/// How far a finger moves before its press becomes a scroll, in logical pixels.
const SLOP: f32 = 8.0;
/// How long a fling takes to lose most of its speed: its speed falls by a
/// factor of e in this many seconds.
const FLING_FADE: f32 = 0.33;

/// What a scrolling widget should do with a pointer event once
/// [`ScrollLogic::pointer`] has seen it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum ScrollStep {
    /// Handled here. Return this status without telling the content.
    Done(Status),
    /// Pass the event on to the content.
    Pass,
    /// The pointer is outside the viewport. Tell the content it has gone,
    /// so scrolled-away children do not react to it.
    PassAway,
    /// A finger that pressed on the content has scrolled it instead, and
    /// is lifted. Tell the content its press ended far from it (a release
    /// at a point outside everything), so nothing it holds is clicked.
    Abandon,
}

/// Vertical scrolling of content taller than its viewport: wheel, thumb
/// dragging and keeping the offset in range.
#[derive(Clone, Copy, Debug, Default)]
pub struct ScrollLogic {
    /// Height of the content.
    pub content: f32,
}

impl ScrollLogic {
    /// The furthest the content can scroll in a viewport this tall.
    pub fn max_offset(&self, viewport: f32) -> f32 {
        (self.content - viewport).max(0.0)
    }

    /// Holds the stored offset in range, for layout after the content or
    /// viewport changed size. Returns the offset.
    pub fn clamp(&self, cx: &mut Cx, viewport: f32) -> f32 {
        let max = self.max_offset(viewport);
        let st = cx.state::<ScrollState>();
        st.offset = st.offset.clamp(0.0, max);
        st.offset
    }

    /// Where a scrollbar thumb `width` wide sits, `inset` from the right
    /// edge of `bounds`, and never shorter than `min_length`. `None` when
    /// everything fits.
    pub fn thumb(&self, bounds: Rect, offset: f32, width: f32, inset: f32, min_length: f32) -> Option<Rect> {
        if self.content <= bounds.h + 0.5 {
            return None;
        }
        let h = (bounds.h * bounds.h / self.content).max(min_length);
        let y = bounds.y + (bounds.h - h) * (offset / self.max_offset(bounds.h));
        Some(Rect::new(bounds.right() - width - inset, y, width, h))
    }

    /// Scrolls by a wheel movement. Returns false if there is nowhere to
    /// scroll, so the event can go to whatever is behind.
    pub fn wheel(&self, cx: &mut Cx, delta: f32, viewport: f32) -> bool {
        let max = self.max_offset(viewport);
        if max <= 0.0 {
            return false;
        }
        let st = cx.state::<ScrollState>();
        let new = (st.offset + delta).clamp(0.0, max);
        if new != st.offset {
            st.offset = new;
            cx.request_layout();
        }
        true
    }

    /// Carries a fling on: the content still moving after the finger that
    /// scrolled it has lifted, slowing to a stop. Call while drawing; it
    /// asks for the frames and the layout it needs.
    pub fn fling(&self, cx: &mut Cx, viewport: f32) {
        let max = self.max_offset(viewport);
        let now = cx.now();
        let st = cx.state::<ScrollState>();
        let Some((speed, at)) = st.fling else { return };
        let dt = now.saturating_duration_since(at).as_secs_f32();
        let fade = (-dt / FLING_FADE).exp();
        let new = (st.offset + speed * FLING_FADE * (1.0 - fade)).clamp(0.0, max);
        let speed = speed * fade;
        let stopped = speed.abs() < 20.0 || (new == st.offset && dt > 0.0);
        st.offset = new;
        st.fling = (!stopped).then_some((speed, now));
        if !stopped {
            cx.request_layout();
            cx.request_animation();
        }
    }

    /// Handles pointer events for a viewport at `bounds` whose scrollbar
    /// thumb, if any, is drawn at `thumb`.
    ///
    /// With a finger (see [`Cx::touch`]) a press that moves up or down is
    /// a scroll: the content is told the pointer has gone and later that
    /// the press ended away from it ([`ScrollStep::Abandon`]), and the
    /// content follows the finger and is flung on when it lifts. Call
    /// [`fling`](Self::fling) while drawing for that.
    pub fn pointer(&self, cx: &mut Cx, event: &Event, bounds: Rect, thumb: Option<Rect>) -> ScrollStep {
        let max = self.max_offset(bounds.h);
        if cx.touch()
            && let Some(step) = self.finger(cx, event, bounds, max)
        {
            return step;
        }
        match event {
            Event::PointerPressed { pos, button: PointerButton::Primary } => {
                if let Some(t) = thumb
                    && t.inset(-4.0).contains(*pos)
                {
                    let st = cx.state::<ScrollState>();
                    st.drag = Some((pos.y, st.offset));
                    return ScrollStep::Done(Status::Captured);
                }
                if !bounds.contains(*pos) {
                    return ScrollStep::Done(Status::Ignored);
                }
                ScrollStep::Pass
            }
            Event::PointerMoved { pos } => {
                let hovered = bounds.contains(*pos);
                let (changed, drag) = {
                    let st = cx.state::<ScrollState>();
                    let changed = st.hovered != hovered;
                    st.hovered = hovered;
                    (changed, st.drag)
                };
                if changed {
                    cx.request_redraw();
                }
                if let Some((y0, off0)) = drag {
                    let track = bounds.h - thumb.map_or(bounds.h, |t| t.h);
                    if track > 0.0 {
                        cx.state::<ScrollState>().offset = (off0 + (pos.y - y0) * max / track).clamp(0.0, max);
                        cx.request_layout();
                    }
                    return ScrollStep::Done(Status::Captured);
                }
                if hovered { ScrollStep::Pass } else { ScrollStep::PassAway }
            }
            Event::PointerReleased { .. } => {
                cx.state::<ScrollState>().drag = None;
                ScrollStep::Pass
            }
            _ => ScrollStep::Pass,
        }
    }

    /// What a finger does: `None` where it is as a mouse would be.
    fn finger(&self, cx: &mut Cx, event: &Event, bounds: Rect, max: f32) -> Option<ScrollStep> {
        let now = Instant::now();
        let st = cx.state::<ScrollState>();
        match event {
            Event::PointerPressed { pos, button: PointerButton::Primary } if bounds.contains(*pos) => {
                // A finger stops a fling where it is.
                st.fling = None;
                st.finger = Some(Finger { from: *pos, offset: st.offset, scrolling: false, last: (pos.y, now), speed: 0.0 });
                None
            }
            Event::PointerMoved { pos } => {
                let mut f = st.finger?;
                if !f.scrolling && !bounds.contains(*pos) {
                    // Told the pointer has gone (something around took the
                    // press over), or off the edge before it was a scroll.
                    st.finger = None;
                    return None;
                }
                if !f.scrolling {
                    let (dx, dy) = (pos.x - f.from.x, pos.y - f.from.y);
                    if dy.abs().max(dx.abs()) < SLOP {
                        return None;
                    }
                    if dy.abs() < dx.abs() || max <= 0.0 {
                        // Across, or nowhere to go: the drag is the content's.
                        st.finger = None;
                        return None;
                    }
                    f = Finger { from: *pos, offset: st.offset, scrolling: true, last: (pos.y, now), speed: 0.0 };
                    st.finger = Some(f);
                    st.hovered = true;
                    cx.request_redraw();
                    return Some(ScrollStep::PassAway);
                }
                st.offset = (f.offset - (pos.y - f.from.y)).clamp(0.0, max);
                let dt = now.saturating_duration_since(f.last.1).as_secs_f32();
                if dt > 0.0 {
                    let speed = (f.last.0 - pos.y) / dt;
                    // Most of the latest movement, some of what came before.
                    f.speed = if dt > 0.1 { speed } else { 0.7 * speed + 0.3 * f.speed };
                    f.last = (pos.y, now);
                }
                st.finger = Some(f);
                cx.request_layout();
                Some(ScrollStep::Done(Status::Captured))
            }
            Event::PointerReleased { .. } => {
                let f = st.finger.take()?;
                if !f.scrolling {
                    return None;
                }
                // A finger that stopped before it lifted throws nothing.
                let still = now.saturating_duration_since(f.last.1).as_secs_f32() > 0.1;
                if !still && f.speed.abs() > 100.0 {
                    st.fling = Some((f.speed, now));
                    cx.request_animation();
                }
                Some(ScrollStep::Abandon)
            }
            Event::PointerLeft => {
                st.finger = None;
                if std::mem::replace(&mut st.hovered, false) {
                    cx.request_redraw();
                }
                None
            }
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn there_is_no_thumb_when_everything_fits() {
        let view = Rect::new(0.0, 0.0, 100.0, 200.0);
        assert_eq!(ScrollLogic { content: 200.0 }.thumb(view, 0.0, 6.0, 3.0, 28.0), None);
        assert_eq!(ScrollLogic { content: 150.0 }.max_offset(200.0), 0.0);
    }

    #[test]
    fn the_thumb_is_in_proportion_and_travels_the_whole_track() {
        let view = Rect::new(10.0, 20.0, 100.0, 200.0);
        let s = ScrollLogic { content: 800.0 };
        assert_eq!(s.max_offset(200.0), 600.0);
        let top = s.thumb(view, 0.0, 6.0, 3.0, 28.0).unwrap();
        assert_eq!((top.x, top.y, top.w, top.h), (101.0, 20.0, 6.0, 50.0), "a quarter of the view, at the right edge");
        let end = s.thumb(view, 600.0, 6.0, 3.0, 28.0).unwrap();
        assert_eq!(end.y + end.h, 220.0, "at the bottom when scrolled to the end");
        // Very long content still gets a thumb big enough to grab.
        assert_eq!(ScrollLogic { content: 100_000.0 }.thumb(view, 0.0, 6.0, 3.0, 28.0).unwrap().h, 28.0);
    }
}
