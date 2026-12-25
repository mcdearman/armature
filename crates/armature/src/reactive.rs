//! Apps as networks of behaviors and events, and the driver that runs them
//! on the same runtime as an [`App`].
//!
//! A [`Reactive`] app is built once, when it starts: it is given its inputs
//! (what widgets send, time, the window's scheme and focus) and gives back
//! its outputs (the view, the title, the menus, as behaviors). The
//! [`Driver`] turns that into an [`App`], so it runs, is tested and is
//! drawn exactly as any other.
//!
//! Every [`App`] is also a reactive app, through [`Elm`]: its state is one
//! value changed in place by each message, which is a fold over the event
//! of messages, and its view is a behavior read from that state.

use std::any::Any;
use std::cell::Cell;
use std::time::{Duration, Instant};

use armature_frp::{self as frp, Behavior, Event, Mut, Sink, Time, Var};
use armature_render::{wgpu, Fonts, Point, Size};

use crate::app::{App, Chrome, Graphics, Proxy, Scheme, Style, Subscription, WindowGeometry, WindowSettings, WindowState};
use crate::core::{Cx, DrawCx, Element, EventCx, Length, Limits, Node, Widget};
use crate::event::{KeyEvent, Status};
use crate::menu::{Menu, MenuEntry};

/// An app described as a network: built once from its inputs.
pub trait Reactive: 'static {
    /// What its widgets, menus and keys send.
    type Message: Clone + Send + 'static;
    /// What it hands back besides its outputs, for tests and drivers to
    /// look at; `()` for most apps.
    type Handle: 'static;

    fn build(self, io: Inputs<Self::Message>) -> (Outputs<Self::Message>, Self::Handle);
}

/// What a reactive app is given.
pub struct Inputs<M> {
    /// Every message a widget, a menu entry, a key or a thread sent.
    pub ui: Event<M>,
    /// Once, when the app starts: a proxy for sending it messages from
    /// other threads, which arrive in `ui`.
    pub started: Event<Proxy<M>>,
    /// Time, in seconds since the app started.
    pub time: Behavior<Time>,
    /// The desktop's light or dark preference.
    pub scheme: Behavior<Scheme>,
    /// Whether the window has the keyboard.
    pub focused: Behavior<bool>,
    /// Each time the window gains or loses the keyboard.
    pub focus_changed: Event<bool>,
    /// Where the window is, each time it moves or changes size.
    pub geometry: Event<WindowGeometry>,
    /// The user asked to close the window; see [`Outputs::keep_open`].
    pub close_requested: Event<()>,
    /// The app was opened again while running (macOS).
    pub reopened: Event<()>,
    /// Before each frame is drawn: the time and how long since the last.
    pub frames: Event<(Instant, Duration)>,
    /// Once, before the first view: the graphics device the window is drawn with.
    pub graphics: Event<Graphics>,
    /// The app is ending.
    pub exiting: Event<()>,
}

/// What a reactive app gives back. Start from [`Outputs::new`] and set
/// what differs from the defaults, which are [`App`]'s.
pub struct Outputs<M> {
    pub view: Behavior<Element<M>>,
    pub title: Behavior<String>,
    pub style: Behavior<Style>,
    pub menus: Behavior<Vec<Menu<M>>>,
    pub app_menu: Behavior<Vec<MenuEntry<M>>>,
    /// Keys no widget took, worked out when one arrives.
    pub on_key: Box<dyn Fn(&KeyEvent) -> Option<M>>,
    /// The paste shortcut was pressed with no text to paste: see
    /// [`App::on_paste_without_text`].
    pub on_paste_without_text: Box<dyn Fn() -> Option<M>>,
    /// Timers made as `App` subscriptions, for apps that came from one.
    /// A reactive app uses [`Event::every`] instead.
    pub subscriptions: Behavior<Vec<Subscription<M>>>,
    pub window_state: Behavior<WindowState>,
    /// Whether the window stays open when the user asks to close it.
    pub keep_open: Behavior<bool>,
    pub should_exit: Behavior<bool>,
    pub steps_unseen: Behavior<bool>,
    pub window: WindowSettings,
    pub fonts: Box<dyn Fn() -> Fonts>,
    /// Draws what goes around the view; `None` draws nothing.
    pub frame: Option<Box<dyn Fn(Element<M>, Chrome) -> Element<M>>>,
    pub wanted_features: Box<dyn Fn(wgpu::Features) -> wgpu::Features>,
    pub wanted_limits: Box<dyn Fn(&wgpu::Limits) -> wgpu::Limits>,
    /// A deferred message of another type: see [`App::adopt`].
    pub adopt: Box<dyn Fn(Box<dyn Any>) -> Option<M>>,
}

impl<M: 'static> Outputs<M> {
    pub fn new(view: Behavior<Element<M>>) -> Self {
        Self {
            view,
            title: Behavior::constant(String::new()),
            style: Behavior::constant(Style::default()),
            menus: Behavior::from_sample(Fresh(Vec::new)),
            app_menu: Behavior::from_sample(Fresh(Vec::new)),
            on_key: Box::new(|_| None),
            on_paste_without_text: Box::new(|| None),
            subscriptions: Behavior::from_sample(Fresh(Vec::new)),
            window_state: Behavior::constant(WindowState::default()),
            keep_open: Behavior::constant(false),
            should_exit: Behavior::constant(false),
            steps_unseen: Behavior::constant(false),
            window: WindowSettings::default(),
            fonts: Box::new(Fonts::system),
            frame: None,
            wanted_features: Box::new(|_| wgpu::Features::empty()),
            wanted_limits: Box::new(|_| wgpu::Limits::default()),
            adopt: Box::new(|_| None),
        }
    }
}

/// A constant for values that cannot be cloned: made afresh each sample.
struct Fresh<F>(F);

impl<T, F: Fn() -> T> frp::Sample<T> for Fresh<F> {
    fn sample_at(&self, _: Time) -> T {
        (self.0)()
    }
    fn version(&self) -> u64 {
        0
    }
    fn moving(&self, _: Time) -> bool {
        false
    }
}

/// What the driver's own messages are: one of the app's, a timer it asked
/// for, or a sign that the view may have changed.
#[derive(Clone, Debug)]
pub enum Signal<M> {
    Ui(M),
    Timer(u64),
    Refresh,
}

/// Runs a [`Reactive`] app as an [`App`].
pub struct Driver<R: Reactive> {
    out: Outputs<R::Message>,
    handle: R::Handle,
    ui: Sink<R::Message>,
    started: Sink<Proxy<R::Message>>,
    scheme: Var<Scheme>,
    focused: Var<bool>,
    focus_changed: Sink<bool>,
    geometry: Sink<WindowGeometry>,
    close: Sink<()>,
    reopen: Sink<()>,
    frames: Sink<(Instant, Duration)>,
    graphics: Sink<Graphics>,
    exiting: Sink<()>,
    clock: Instant,
    /// The view's version when it was last built.
    built: Cell<u64>,
}

impl<R: Reactive> Driver<R> {
    pub fn new(app: R) -> Self {
        let clock = Instant::now();
        frp::set_now(0.0);
        let ui = Sink::new();
        let started = Sink::new();
        let scheme = Var::new(Scheme::Light);
        let focused = Var::new(true);
        let focus_changed = Sink::new();
        let geometry = Sink::new();
        let close = Sink::new();
        let reopen = Sink::new();
        let frames = Sink::new();
        let graphics = Sink::new();
        let exiting = Sink::new();
        let io = Inputs {
            ui: ui.event(),
            started: started.event(),
            time: frp::time(),
            scheme: scheme.behavior(),
            focused: focused.behavior(),
            focus_changed: focus_changed.event(),
            geometry: geometry.event(),
            close_requested: close.event(),
            reopened: reopen.event(),
            frames: frames.event(),
            graphics: graphics.event(),
            exiting: exiting.event(),
        };
        let (out, handle) = app.build(io);
        Self { out, handle, ui, started, scheme, focused, focus_changed, geometry, close, reopen, frames, graphics, exiting, clock, built: Cell::new(u64::MAX) }
    }

    /// What the app handed back when it was built.
    pub fn handle(&self) -> &R::Handle {
        &self.handle
    }

    /// Sends the app a message, as a widget would: for tests and for
    /// whatever drives the app without a window.
    pub fn send(&mut self, message: R::Message) {
        self.now();
        self.ui.send(message);
    }

    fn at(&self, now: Instant) -> Time {
        now.saturating_duration_since(self.clock).as_secs_f64()
    }

    fn now(&self) -> Time {
        let t = self.at(Instant::now()).max(frp::now());
        frp::set_now(t);
        t
    }

    /// `Refresh` if the view changed since it was last built.
    fn refresh(&self) -> Option<Signal<R::Message>> {
        (self.out.view.version() != self.built.get()).then_some(Signal::Refresh)
    }

    /// Whether the view depends on time at the moment it is drawn.
    fn moving(&self) -> Box<dyn Fn() -> bool> {
        let view = self.out.view.clone();
        Box::new(move || view.moving(frp::now()))
    }

    fn sample_view(&self) -> Element<Signal<R::Message>> {
        let t = self.now();
        self.built.set(self.out.view.version());
        let view = self.out.view.sample_at(t);
        Element::new(Frames { child: view.map(Signal::Ui), moving: self.moving() })
    }
}

fn menu_map<M: 'static>(menus: Vec<Menu<M>>) -> Vec<Menu<Signal<M>>> {
    menus.into_iter().map(|m| Menu { title: m.title, entries: entries_map(m.entries) }).collect()
}

fn entries_map<M: 'static>(entries: Vec<MenuEntry<M>>) -> Vec<MenuEntry<Signal<M>>> {
    entries.into_iter().map(|e| MenuEntry { label: e.label, shortcut: e.shortcut, message: e.message.map(Signal::Ui), separator: e.separator, icon: e.icon }).collect()
}

impl<R: Reactive> App for Driver<R> {
    type Message = Signal<R::Message>;

    fn title(&self) -> String {
        self.out.title.sample()
    }

    fn update(&mut self, message: Self::Message) {
        self.now();
        match message {
            Signal::Ui(m) => self.ui.send(m),
            Signal::Timer(id) => frp::fire_timer(id),
            Signal::Refresh => {}
        }
    }

    fn view(&self) -> Element<Self::Message> {
        match &self.out.frame {
            // Built in `frame`, which is given the chrome.
            Some(_) => Element::new(crate::widgets::Space::new(0.0, 0.0)),
            None => self.sample_view(),
        }
    }

    fn frame(&self, view: Element<Self::Message>, chrome: Chrome) -> Element<Self::Message> {
        let Some(frame) = &self.out.frame else { return view };
        let t = self.now();
        self.built.set(self.out.view.version());
        let inner = frame(self.out.view.sample_at(t), chrome);
        Element::new(Frames { child: inner.map(Signal::Ui), moving: self.moving() })
    }

    fn style(&self, system: Scheme) -> Style {
        self.scheme.set(system);
        self.out.style.sample()
    }

    fn fonts(&self) -> Fonts {
        (self.out.fonts)()
    }

    fn menus(&self) -> Vec<Menu<Self::Message>> {
        menu_map(self.out.menus.sample())
    }

    fn app_menu(&self) -> Vec<MenuEntry<Self::Message>> {
        entries_map(self.out.app_menu.sample())
    }

    fn wanted_features(&self, available: wgpu::Features) -> wgpu::Features {
        (self.out.wanted_features)(available)
    }

    fn wanted_limits(&self, available: &wgpu::Limits) -> wgpu::Limits {
        (self.out.wanted_limits)(available)
    }

    fn graphics(&mut self, graphics: &Graphics) {
        self.now();
        self.graphics.send(graphics.clone());
    }

    fn step(&mut self, now: Instant, dt: Duration) -> bool {
        let t = self.at(now).max(frp::now());
        frp::set_now(t);
        self.frames.send((now, dt));
        self.out.view.version() != self.built.get() || self.out.view.moving(t)
    }

    fn steps_unseen(&self) -> bool {
        self.out.steps_unseen.sample()
    }

    fn on_key(&self, key: &KeyEvent) -> Option<Self::Message> {
        self.now();
        (self.out.on_key)(key).map(Signal::Ui)
    }

    fn on_paste_without_text(&self) -> Option<Self::Message> {
        self.now();
        (self.out.on_paste_without_text)().map(Signal::Ui)
    }

    fn adopt(&self, message: Box<dyn Any>) -> Option<Self::Message> {
        // What the app's own widgets defer arrives as the app's message.
        match message.downcast::<R::Message>() {
            Ok(m) => Some(Signal::Ui(*m)),
            Err(other) => (self.out.adopt)(other).map(Signal::Ui),
        }
    }

    fn start(&mut self, proxy: Proxy<Self::Message>) {
        self.now();
        self.started.send(proxy.map(Signal::Ui));
    }

    fn subscriptions(&self) -> Vec<Subscription<Self::Message>> {
        let mut subs: Vec<_> = self.out.subscriptions.sample().into_iter().map(|s| Subscription::every(s.period, Signal::Ui(s.message))).collect();
        subs.extend(frp::timers().into_iter().map(|(id, period)| Subscription::every(period, Signal::Timer(id))));
        subs
    }

    fn window_state(&self) -> WindowState {
        self.out.window_state.sample()
    }

    // The window's own events run their transactions here, from `&self`:
    // the network keeps its state in cells. They ask for a new view only
    // if the view changed.

    fn on_close(&self) -> Option<Self::Message> {
        self.now();
        let keep = self.out.keep_open.sample();
        self.close.send(());
        keep.then_some(Signal::Refresh)
    }

    fn on_window_geometry(&self, geometry: WindowGeometry) -> Option<Self::Message> {
        self.now();
        self.geometry.send(geometry);
        self.refresh()
    }

    fn on_window_focus(&self, focused: bool) -> Option<Self::Message> {
        self.now();
        self.focused.set(focused);
        self.focus_changed.send(focused);
        self.refresh()
    }

    fn on_reopen(&self) -> Option<Self::Message> {
        self.now();
        self.reopen.send(());
        self.refresh()
    }

    fn on_exit(&mut self) {
        self.now();
        self.exiting.send(());
    }

    fn should_exit(&self) -> bool {
        self.out.should_exit.sample()
    }

    fn window(&self) -> WindowSettings {
        self.out.window.clone()
    }
}

/// The root of a reactive app's view: asks for the next frame while the
/// view depends on time.
struct Frames<M> {
    child: Element<M>,
    moving: Box<dyn Fn() -> bool>,
}

impl<M: 'static> Widget<M> for Frames<M> {
    fn width(&self) -> Length {
        self.child.width()
    }

    fn height(&self) -> Length {
        self.child.height()
    }

    fn children_mut(&mut self) -> &mut [Element<M>] {
        std::slice::from_mut(&mut self.child)
    }

    fn visit(&mut self, f: &mut dyn FnMut(&mut dyn Node)) {
        f(&mut self.child);
    }

    fn layout(&mut self, cx: &mut Cx, limits: Limits) -> Size {
        let s = self.child.layout(cx, limits);
        self.child.set_position(Point::ZERO);
        s
    }

    fn draw(&self, cx: &mut DrawCx) {
        if (self.moving)() {
            cx.request_animation();
        }
        self.child.draw(cx);
    }

    fn event(&mut self, cx: &mut EventCx<M>, event: &crate::event::Event) -> Status {
        self.child.event(cx, event)
    }
}

/// An [`App`] as a reactive app: its state is changed in place by each
/// message, a fold over the event of messages, and everything it shows is
/// read from that state.
pub struct Elm<A>(pub A);

impl<A: App> Reactive for Elm<A>
where
    A::Message: Send,
{
    type Message = A::Message;
    type Handle = Mut<A>;

    fn build(self, io: Inputs<A::Message>) -> (Outputs<A::Message>, Mut<A>) {
        let window = self.0.window();
        let state = Mut::new(self.0);
        state
            .on(&io.ui, |a, m| {
                a.update(m);
                true
            })
            .on(&io.started, |a, p| {
                a.start(p);
                true
            })
            .on(&io.frames, |a, (now, dt)| a.step(now, dt))
            .on(&io.graphics, |a, g| {
                a.graphics(&g);
                true
            })
            .on(&io.close_requested, |a, ()| match a.on_close() {
                Some(m) => {
                    a.update(m);
                    true
                }
                None => false,
            })
            .on(&io.geometry, |a, g| match a.on_window_geometry(g) {
                Some(m) => {
                    a.update(m);
                    true
                }
                None => false,
            })
            .on(&io.focus_changed, |a, focused| match a.on_window_focus(focused) {
                Some(m) => {
                    a.update(m);
                    true
                }
                None => false,
            })
            .on(&io.reopened, |a, ()| match a.on_reopen() {
                Some(m) => {
                    a.update(m);
                    true
                }
                None => false,
            })
            .on(&io.exiting, |a, ()| {
                a.on_exit();
                false
            });
        let k = state.clone();
        let p = state.clone();
        let f = state.clone();
        let l = state.clone();
        let fr = state.clone();
        let fo = state.clone();
        let ad = state.clone();
        let out = Outputs {
            view: state.map(|a| a.view()),
            title: state.map(|a| a.title()),
            style: state.map_with(&io.scheme, |a, scheme| a.style(scheme)),
            menus: state.map(|a| a.menus()),
            app_menu: state.map(|a| a.app_menu()),
            on_key: Box::new(move |key| k.with(|a| a.on_key(key))),
            on_paste_without_text: Box::new(move || p.with(|a| a.on_paste_without_text())),
            subscriptions: state.map(|a| a.subscriptions()),
            window_state: state.map(|a| a.window_state()),
            keep_open: state.map(|a| a.on_close().is_some()),
            should_exit: state.map(|a| a.should_exit()),
            steps_unseen: state.map(|a| a.steps_unseen()),
            window,
            fonts: Box::new(move || fo.with(|a| a.fonts())),
            frame: Some(Box::new(move |view, chrome| fr.with(|a| a.frame(view, chrome)))),
            wanted_features: Box::new(move |av| f.with(|a| a.wanted_features(av))),
            wanted_limits: Box::new(move |av| l.with(|a| a.wanted_limits(av))),
            adopt: Box::new(move |m| ad.with(|a| a.adopt(m))),
        };
        (out, state)
    }
}

/// Opens a window and runs a reactive `app` until it closes.
pub fn run_reactive<R: Reactive>(app: R) -> Result<(), crate::Error> {
    crate::run(Driver::new(app))
}

/// The state of an [`App`] run through [`Elm`], borrowed from its driver.
impl<A: App> Driver<Elm<A>>
where
    A::Message: Send,
{
    pub fn app(&self) -> &A {
        // Sound: every transaction runs from a `&mut self` method of the
        // driver or of what owns it, or from an `&self` method of the
        // runtime's own that the runtime calls while it holds `&mut`; none
        // can run while this borrow of `self` lives.
        unsafe { self.handle.get_unguarded() }
    }

    pub fn app_mut(&mut self) -> &mut A {
        // Sound for the same reason, and `&mut self` excludes every other
        // borrow.
        unsafe { self.handle.get_mut_unguarded() }
    }
}
