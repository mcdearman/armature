//! Apps as networks of behaviors and events, run by the driver: an `App`
//! through the `Elm` adapter behaves and draws exactly as it does run
//! directly, and a reactive app gets its timers, its frames and its state.
//!
//! Needs a GPU adapter.

use std::time::Duration;

use armature::frp::{self, Event as FrpEvent};
use armature::testing::Harness;
use armature::{App, Color, Cx, Driver, DrawCx, Element, Elm, Event, EventCx, Inputs, Key, KeyEvent, Limits, Modifiers, Outputs, Point, PointerButton, Reactive, Rect, Size, Status, Widget};

/// A panel in the corner with one button on it, and nothing anywhere else.
const PANEL: Rect = Rect { x: 10.0, y: 10.0, w: 120.0, h: 60.0 };
const BUTTON: Rect = Rect { x: 20.0, y: 20.0, w: 50.0, h: 24.0 };

struct Overlay;

impl Widget<Msg> for Overlay {
    fn layout(&mut self, _cx: &mut Cx, limits: Limits) -> Size {
        limits.max
    }

    fn draw(&self, cx: &mut DrawCx) {
        cx.scene.shadow(PANEL, 8.0, &armature::Shadow { color: Color::BLACK.with_alpha(0.4), blur: 30.0, offset: (0.0, 10.0), spread: 0.0, inset: false });
        cx.scene.fill(PANEL, 8.0, Color::hex(0x202020).with_alpha(0.8), None);
        cx.scene.fill(BUTTON, 4.0, Color::hex(0x3f5bc4), None);
        // Something drawn that cannot be seen is not there to be clicked.
        cx.scene.fill(Rect::new(200.0, 100.0, 50.0, 50.0), 0.0, Color::TRANSPARENT, None);
    }

    fn event(&mut self, cx: &mut EventCx<Msg>, event: &Event) -> Status {
        match event {
            Event::PointerPressed { pos, button: PointerButton::Primary } if BUTTON.contains(*pos) => {
                cx.emit(Msg::Pressed);
                Status::Captured
            }
            _ => Status::Ignored,
        }
    }
}

#[derive(Clone, Debug)]
enum Msg {
    Pressed,
    Toggled,
}

#[derive(Default)]
struct Hud {
    pressed: u32,
    toggled: u32,
}

impl App for Hud {
    type Message = Msg;

    fn update(&mut self, m: Msg) {
        match m {
            Msg::Pressed => self.pressed += 1,
            Msg::Toggled => self.toggled += 1,
        }
    }

    fn view(&self) -> Element<Msg> {
        Element::new(Overlay)
    }

    fn on_paste_without_text(&self) -> Option<Msg> {
        Some(Msg::Toggled)
    }

    fn on_key(&self, key: &KeyEvent) -> Option<Msg> {
        (key.key == Key::F(1)).then_some(Msg::Toggled)
    }
}

fn press(at: Point) -> Event {
    Event::PointerPressed { pos: at, button: PointerButton::Primary }
}

fn key(key: Key) -> Event {
    Event::Key(KeyEvent { key, pressed: true, repeat: false, modifiers: Modifiers::default(), text: None })
}


fn hud_session<A: App>(h: &mut Harness<A>, pressed: impl Fn(&A) -> u32) -> (Vec<Status>, Vec<u8>) {
    let mut seen = vec![];
    seen.push(h.event(press(Point::new(100.0, 50.0))));
    h.render(1.0);
    seen.push(h.event(press(Point::new(30.0, 30.0))));
    seen.push(h.event(press(Point::new(100.0, 50.0))));
    seen.push(h.event(press(Point::new(250.0, 150.0))));
    seen.push(h.event(key(Key::F(1))));
    seen.push(h.event(key(Key::Character("w".into()))));
    assert_eq!(pressed(h.app()), 1);
    (seen, h.render(1.0))
}

#[test]
fn an_app_run_through_the_adapter_is_the_same_app() {
    let size = Size::new(320.0, 200.0);
    let mut plain = Harness::new(Hud::default(), size).expect("a GPU adapter is required for these tests");
    let mut driven = Harness::new(Driver::new(Elm(Hud::default())), size).unwrap();
    let a = hud_session(&mut plain, |hud| hud.pressed);
    let b = hud_session(&mut driven, |d| d.app().pressed);
    assert_eq!(a.0, b.0, "the same events are taken");
    assert!(a.1 == b.1, "the same pixels are drawn");
    assert_eq!(driven.app().app().toggled, 1);
}

/// A reactive app: a square that slides to where the last click was, a
/// count of clicks in the title, and a clock that ticks every second.
#[test]
fn a_paste_with_no_text_reaches_an_app_under_the_driver() {
    let mut driver = Driver::new(Elm(Hud::default()));
    let said = driver.on_paste_without_text().expect("the app has something to say to it");
    App::update(&mut driver, said);
    assert_eq!(driver.handle().with(|hud| hud.toggled), 1);
}

struct Slider;

#[derive(Clone, Debug)]
enum Click {
    At(f32),
}

struct Square(f32);

impl Widget<Click> for Square {
    fn layout(&mut self, _cx: &mut Cx, limits: Limits) -> Size {
        limits.max
    }
    fn draw(&self, cx: &mut DrawCx) {
        cx.scene.fill(Rect::new(self.0, 10.0, 20.0, 20.0), 0.0, Color::WHITE, None);
    }
    fn event(&mut self, cx: &mut EventCx<Click>, event: &Event) -> Status {
        match event {
            Event::PointerPressed { pos, .. } => {
                cx.emit(Click::At(pos.x));
                Status::Captured
            }
            _ => Status::Ignored,
        }
    }
}

struct SliderHandle {
    x: frp::Behavior<f64>,
    ticks: frp::Behavior<u32>,
}

impl Reactive for Slider {
    type Message = Click;
    type Handle = SliderHandle;

    fn build(self, io: Inputs<Click>) -> (Outputs<Click>, SliderHandle) {
        let target = io.ui.map(|Click::At(x)| x as f64).hold(0.0);
        let clicks = io.ui.fold(0u32, |n, _| n + 1);
        let x = target.approach(0.0, 0.5 / 100.0);
        let ticks = FrpEvent::every(Duration::from_secs(1)).fold(0u32, |n, ()| n + 1);
        let mut out = Outputs::new(x.map(|x| Element::new(Square(x as f32))));
        out.title = clicks.map(|n| format!("{n} clicks"));
        (out, SliderHandle { x, ticks })
    }
}

#[test]
fn a_reactive_app_moves_only_while_its_view_depends_on_time() {
    let mut h = Harness::new(Driver::new(Slider), Size::new(320.0, 200.0)).expect("a GPU adapter is required for these tests");
    h.render(1.0);
    assert_eq!(h.title(), "0 clicks");
    h.frame(Duration::from_millis(16), 1.0);
    assert!(!h.wants_frame(), "nothing moves before a click");

    h.event(press(Point::new(100.0, 50.0)));
    assert_eq!(h.title(), "1 clicks");
    h.frame(Duration::from_millis(16), 1.0);
    assert!(h.wants_frame(), "the square is on its way");
    // A hundred pixels at two hundred a second: half a second.
    for _ in 0..40 {
        h.frame(Duration::from_millis(16), 1.0);
    }
    assert_eq!(h.app().handle().x.sample(), 100.0);
    h.frame(Duration::from_millis(16), 1.0);
    assert!(!h.wants_frame(), "settled, so no more frames");
}

#[test]
fn a_reactive_apps_timers_run_on_the_runtime() {
    let mut h = Harness::new(Driver::new(Slider), Size::new(320.0, 200.0)).expect("a GPU adapter is required for these tests");
    h.render(1.0);
    // The runtime starts a timer at the first tick that asks for it.
    h.advance(Duration::from_millis(10));
    let before = h.app().handle().ticks.sample();
    h.advance(Duration::from_millis(1000));
    h.advance(Duration::from_millis(1000));
    assert_eq!(h.app().handle().ticks.sample(), before + 2);
}

/// A widget that reports its width as it is laid out, with `Cx::defer`.
struct Measure;

impl Widget<f32> for Measure {
    fn width(&self) -> armature::Length {
        armature::Length::Fill
    }
    fn layout(&mut self, cx: &mut Cx, limits: Limits) -> Size {
        cx.defer(limits.max.w);
        Size::new(limits.max.w, 10.0)
    }
    fn draw(&self, _cx: &mut DrawCx) {}
}

#[derive(Default)]
struct Sized {
    width: f32,
}

impl App for Sized {
    type Message = f32;
    fn update(&mut self, w: f32) {
        self.width = w;
    }
    fn view(&self) -> Element<f32> {
        Element::new(Measure)
    }
}

#[test]
fn what_widgets_defer_reaches_an_app_under_the_driver() {
    let mut h = Harness::new(Driver::new(Elm(Sized::default())), Size::new(300.0, 100.0)).expect("a GPU adapter is required for these tests");
    h.render(1.0);
    assert_eq!(h.app().app().width, 300.0);
    h.resize(Size::new(420.0, 100.0));
    h.render(1.0);
    assert_eq!(h.app().app().width, 420.0);
}
