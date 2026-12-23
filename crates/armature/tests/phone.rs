//! What a phone needs of the framework, through the headless harness:
//! fingers as the pointer, the keyboard wanted while a widget that takes
//! text has focus, the view laid out clear of what covers the screen, and
//! messages handed to the app from outside.
//!
//! Needs a GPU adapter.

use armature::testing::Harness;
use armature::{App, Chrome, Color, Cx, DrawCx, Element, Event, EventCx, Length, Limits, Point, PointerButton, Rect, Size, Status, Style, Widget};

/// A square that counts clicks, pinches and how it was last pressed.
struct Pad {
    takes_text: bool,
}

#[derive(Clone, Debug, PartialEq)]
enum Msg {
    Clicked,
    Pinched(f32),
    Placed(Rect),
    Set(u32),
}

#[derive(Default)]
struct PadState {
    down: bool,
}

impl Widget<Msg> for Pad {
    fn width(&self) -> Length {
        Length::Fill
    }

    fn height(&self) -> Length {
        Length::Fill
    }

    fn layout(&mut self, _cx: &mut Cx, limits: Limits) -> Size {
        limits.max
    }

    fn draw(&self, cx: &mut DrawCx) {
        let b = cx.bounds();
        cx.scene.fill(b, 0.0, Color::hex(0x3f5bc4), None);
        cx.defer(Msg::Placed(b));
    }

    fn focusable(&self) -> bool {
        true
    }

    fn takes_text(&self) -> bool {
        self.takes_text
    }

    fn event(&mut self, cx: &mut EventCx<Msg>, event: &Event) -> Status {
        let b = cx.bounds();
        match event {
            Event::PointerPressed { pos, button: PointerButton::Primary } if b.contains(*pos) => {
                cx.state::<PadState>().down = true;
                cx.request_focus();
                Status::Captured
            }
            Event::PointerPressed { .. } => {
                cx.release_focus();
                Status::Ignored
            }
            Event::PointerReleased { pos, .. } => {
                if std::mem::take(&mut cx.state::<PadState>().down) && b.contains(*pos) {
                    cx.emit(Msg::Clicked);
                }
                Status::Captured
            }
            Event::Pinch { factor, .. } => {
                cx.emit(Msg::Pinched(*factor));
                Status::Captured
            }
            _ => Status::Ignored,
        }
    }
}

#[derive(Default)]
struct Phone {
    heard: Vec<Msg>,
    placed: Option<Rect>,
    value: u32,
}

impl App for Phone {
    type Message = Msg;

    fn update(&mut self, m: Msg) {
        match m {
            Msg::Placed(r) => self.placed = Some(r),
            Msg::Set(v) => self.value = v,
            m => self.heard.push(m),
        }
    }

    fn view(&self) -> Element<Msg> {
        armature::widgets::row()
            .push(Element::new(Pad { takes_text: false }))
            .push(Element::new(Pad { takes_text: true }))
            .into()
    }

    fn style(&self, _: armature::Scheme) -> Style {
        Style::default().background(Color::hex(0x123456))
    }

    fn frame(&self, view: Element<Msg>, chrome: Chrome) -> Element<Msg> {
        if chrome.title_bar {
            armature::widgets::column().push("title").push(view).into()
        } else {
            view
        }
    }
}

fn phone() -> Harness<Phone> {
    let mut h = Harness::new(Phone::default(), Size::new(200.0, 100.0)).expect("a GPU adapter is required for these tests");
    h.set_full_screen(true);
    h.render(1.0);
    h
}

#[test]
fn a_tap_clicks_and_a_finger_that_slides_off_does_not() {
    let mut h = phone();
    h.tap(Point::new(20.0, 50.0));
    assert_eq!(h.app().heard, vec![Msg::Clicked]);
    h.finger_down(1, Point::new(20.0, 50.0));
    h.finger_move(1, Point::new(150.0, 50.0));
    h.finger_up(1, Point::new(150.0, 50.0));
    assert_eq!(h.app().heard, vec![Msg::Clicked], "let go on the other pad");
}

#[test]
fn a_second_finger_takes_back_the_press_and_pinches() {
    let mut h = phone();
    h.finger_down(1, Point::new(20.0, 50.0));
    h.finger_down(2, Point::new(60.0, 50.0));
    h.finger_move(2, Point::new(100.0, 50.0));
    h.finger_up(1, Point::new(20.0, 50.0));
    h.finger_up(2, Point::new(100.0, 50.0));
    assert_eq!(h.app().heard, vec![Msg::Pinched(2.0)], "no click, and a pinch that doubled the spread");
}

#[test]
fn the_keyboard_is_wanted_while_a_widget_that_takes_text_has_focus() {
    let mut h = phone();
    assert!(!h.wants_text());
    h.tap(Point::new(20.0, 50.0));
    assert!(!h.wants_text(), "the left pad has focus but takes no text");
    h.tap(Point::new(150.0, 50.0));
    assert!(h.wants_text());
    h.set_window_focused(false);
    assert!(!h.wants_text(), "nor while the window is in the background");
    h.set_window_focused(true);
    h.tap(Point::new(20.0, 50.0));
    assert!(!h.wants_text());
}

#[test]
fn the_view_is_laid_out_clear_of_what_covers_the_screen() {
    let mut h = phone();
    h.render(1.0);
    assert_eq!(h.app().placed.map(|r| (r.y, r.h)), Some((0.0, 100.0)));
    // A status bar 10 high, and a keyboard over the bottom 40.
    h.set_safe_area(Some(Rect::new(0.0, 10.0, 200.0, 50.0)));
    let pixels = h.render(1.0);
    let placed = h.app().placed.unwrap();
    assert_eq!((placed.x, placed.y, placed.w, placed.h), (100.0, 10.0, 100.0, 50.0), "the right pad");
    // Outside the view, the style's background.
    let at = |x: usize, y: usize| &pixels[(y * 200 + x) * 4..(y * 200 + x) * 4 + 4];
    assert_eq!(at(50, 5), &[0x12, 0x34, 0x56, 0xff]);
    assert_eq!(at(50, 90), &[0x12, 0x34, 0x56, 0xff]);
    assert_eq!(at(50, 30), &[0x3f, 0x5b, 0xc4, 0xff]);
    // A tap lands where the view now is.
    h.tap(Point::new(150.0, 30.0));
    assert!(h.wants_text());
}

#[test]
fn full_screen_asks_for_no_title_bar() {
    let mut h = Harness::new(Phone::default(), Size::new(200.0, 100.0)).unwrap();
    h.render(1.0);
    let windowed = h.app().placed.unwrap();
    assert!(windowed.y > 0.0, "below the title");
    h.set_full_screen(true);
    h.render(1.0);
    assert_eq!(h.app().placed.unwrap().y, 0.0);
}

#[test]
fn a_test_can_hand_the_app_a_message() {
    let mut h = phone();
    h.send(Msg::Set(7));
    assert_eq!(h.app().value, 7);
}
