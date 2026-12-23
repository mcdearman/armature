use std::sync::mpsc::{channel, Receiver};
use std::sync::Arc;
use std::time::{Duration, Instant};

use armature_render::{Color, Point, Rect, Scene, Size, TextSystem};

use crate::app::{App, Chrome, Decorations, Proxy, Scheme, Style};
use crate::core::{CursorIcon, Cx, DrawCx, Element, EventCx, IdPass, Limits, Node, RuntimeState, Shared, StateStore, WidgetId, WindowRequest};
use crate::event::{Event, Key, Status};

/// Runs an [`App`] without a window: builds the view, lays it out, routes
/// events and draws scenes. The windowing shell and the test harness both
/// drive this.
pub struct Ui<A: App> {
    app: A,
    root: Option<Element<A::Message>>,
    states: StateStore,
    rt: RuntimeState,
    size: Size,
    system_scheme: Scheme,
    style: Style,
    decorations: Decorations,
    maximized: bool,
    /// The platform rounds the window's corners, so the app need not.
    platform_rounds: bool,
    /// The system shows the app's menus, so the window need not.
    native_menus: bool,
    /// The app has been told it is ending.
    exited: bool,
    needs_view: bool,
    needs_layout: bool,
    timers: Vec<(Duration, Instant)>,
    inbox: Option<Receiver<A::Message>>,
    /// Where the last frame drew something: see [`Ui::hit`].
    drawn: Option<armature_render::Cover>,
    /// When the app was last stepped: see [`Ui::step`].
    stepped: Option<Instant>,
    /// The part of the window the view is laid out in: see [`Ui::set_safe_area`].
    safe_area: Option<Rect>,
    /// The window is the whole screen and has no frame: see [`Ui::set_full_screen`].
    full_screen: bool,
    /// The widgets that take typed text, as of the last view.
    takes_text: std::collections::HashSet<WidgetId>,
}

impl<A: App> Ui<A> {
    pub fn new(app: A, size: Size, system_scheme: Scheme) -> Self {
        let decorations = app.window().decorations;
        let style = app.style(system_scheme);
        Self {
            app,
            root: None,
            states: StateStore::default(),
            rt: RuntimeState { window_focused: true, ..Default::default() },
            size,
            system_scheme,
            style,
            decorations,
            maximized: false,
            platform_rounds: false,
            native_menus: false,
            exited: false,
            needs_view: true,
            needs_layout: true,
            timers: vec![],
            inbox: None,
            drawn: None,
            stepped: None,
            safe_area: None,
            full_screen: false,
            takes_text: Default::default(),
        }
    }

    /// Calls [`App::start`] with a proxy whose sends call `wake`.
    pub fn start(&mut self, wake: Arc<dyn Fn() + Send + Sync>) {
        let (tx, rx) = channel();
        self.inbox = Some(rx);
        self.app.start(Proxy::new(tx, wake));
        self.needs_view = true;
    }

    pub fn app(&self) -> &A {
        &self.app
    }

    /// Mutable access to the application. The view is rebuilt afterwards.
    pub fn app_mut(&mut self) -> &mut A {
        self.needs_view = true;
        &mut self.app
    }

    pub fn style(&self) -> &Style {
        &self.style
    }

    /// Blur strength for the window's backdrop, if the style asks for one.
    pub fn backdrop_blur(&self) -> Option<f32> {
        self.style.blur()
    }

    /// Corner radius of the window as the app draws it: zero with system
    /// decorations or when maximized.
    pub fn window_radius(&self) -> f32 {
        if self.decorations == Decorations::Custom && !self.maximized { self.style.radius() } else { 0.0 }
    }

    pub fn title(&self) -> String {
        self.app.title()
    }

    pub fn window_state(&self) -> crate::app::WindowState {
        self.app.window_state()
    }

    pub fn should_exit(&self) -> bool {
        self.app.should_exit()
    }

    /// The app was asked to open again while running. Tells it so.
    pub fn reopened(&mut self) {
        if let Some(m) = self.app.on_reopen() {
            self.app.update(m);
            self.needs_view = true;
        }
    }

    /// The app is ending. Tells it so, once.
    pub fn exiting(&mut self) {
        if !std::mem::replace(&mut self.exited, true) {
            self.app.on_exit();
        }
    }

    /// The user asked to close the window. Returns true if the app should end.
    pub fn close_requested(&mut self) -> bool {
        match self.app.on_close() {
            Some(m) => {
                self.app.update(m);
                self.needs_view = true;
                false
            }
            None => true,
        }
    }

    /// Tells the app where its window is on the screen.
    pub fn window_geometry(&mut self, geometry: crate::app::WindowGeometry) {
        if let Some(m) = self.app.on_window_geometry(geometry) {
            self.app.update(m);
            self.needs_view = true;
        }
    }

    pub fn resize(&mut self, size: Size) {
        if size != self.size {
            self.size = size;
            self.needs_layout = true;
        }
    }

    pub fn set_system_scheme(&mut self, s: Scheme) {
        self.system_scheme = s;
        self.refresh_style();
    }

    pub fn set_maximized(&mut self, m: bool) {
        if m != self.maximized {
            self.maximized = m;
            self.needs_view = true;
        }
    }

    /// Says that the platform rounds the window's corners itself, so the
    /// frame is drawn square and left for the platform to cut.
    pub fn set_platform_rounds(&mut self, rounds: bool) {
        if rounds != self.platform_rounds {
            self.platform_rounds = rounds;
            self.needs_view = true;
        }
    }

    /// Says that the system's menu bar shows the app's menus.
    pub fn set_native_menus(&mut self, native: bool) {
        if native != self.native_menus {
            self.native_menus = native;
            self.needs_view = true;
        }
    }

    /// The app's menus as they are now.
    pub fn menus(&self) -> Vec<crate::Menu<A::Message>> {
        self.app.menus()
    }

    /// The app's entries for the application menu.
    pub fn app_menu(&self) -> Vec<crate::MenuEntry<A::Message>> {
        self.app.app_menu()
    }

    /// Chooses an entry of the application menu, as the system's menu bar does.
    pub fn choose_app_menu(&mut self, entry: usize) {
        if let Some(m) = self.app.app_menu().get(entry).and_then(|e| e.message.clone()) {
            self.app.update(m);
            self.needs_view = true;
        }
    }

    /// Chooses an entry of the app's menus, as the system's menu bar does.
    pub fn choose_menu(&mut self, menu: usize, entry: usize) {
        if let Some(m) = self.app.menus().get(menu).and_then(|m| m.entries.get(entry)).and_then(|e| e.message.clone()) {
            self.app.update(m);
            self.needs_view = true;
        }
    }

    pub fn set_window_focused(&mut self, f: bool) {
        self.rt.window_focused = f;
        self.rt.redraw = true;
    }

    /// Modifier keys currently held, as reported by the platform.
    pub fn set_modifiers(&mut self, m: crate::event::Modifiers) {
        self.rt.modifiers = m;
    }

    /// Where the pointer last was, if it is over the window. A key going
    /// down can change what the pointer means where it is, so whoever
    /// reports a change of modifiers follows it with a move to this place.
    pub fn pointer(&self) -> Option<Point> {
        self.rt.pointer
    }

    /// Lays the view out in `area` of the window, in logical pixels, rather
    /// than over all of it: on a phone, clear of the status bar and the soft
    /// keyboard. The rest of the window shows the style's
    /// [`background`](crate::Style::background). `None` gives the view the
    /// whole window again.
    pub fn set_safe_area(&mut self, area: Option<Rect>) {
        if area != self.safe_area {
            self.safe_area = area;
            self.needs_layout = true;
            self.rt.redraw = true;
        }
    }

    /// Says the window is the whole screen and the system frames it, as
    /// on a phone: the app is asked for no title bar and no rounded corners.
    pub fn set_full_screen(&mut self, full: bool) {
        if full != self.full_screen {
            self.full_screen = full;
            self.needs_view = true;
        }
    }

    /// Applies `message` to the app, as if a widget had sent it.
    pub fn send(&mut self, message: A::Message) {
        self.app.update(message);
        self.needs_view = true;
    }

    /// Says whether the pointer events that follow come from a finger on a
    /// touch screen: see [`Cx::touch`](crate::Cx::touch).
    pub fn set_touch(&mut self, touch: bool) {
        self.rt.touch = touch;
    }

    /// Whether the widget with keyboard focus takes typed text, so that a
    /// keyboard on the screen should be showing.
    pub fn wants_text(&self) -> bool {
        self.rt.window_focused && self.rt.focus.is_some_and(|f| self.takes_text.contains(&f))
    }

    /// Lets widgets read the system clipboard on demand.
    pub fn set_clipboard_reader(&mut self, reader: Box<dyn FnMut() -> Option<String>>) {
        self.rt.clipboard_reader = Some(reader);
    }

    /// Text to hand to widgets on the next paste shortcut.
    pub fn set_clipboard(&mut self, text: Option<String>) {
        self.rt.clipboard_in = text;
    }

    pub fn take_clipboard(&mut self) -> Option<String> {
        self.rt.clipboard_out.take()
    }

    pub fn take_window_requests(&mut self) -> Vec<WindowRequest> {
        std::mem::take(&mut self.rt.window_requests)
    }

    pub fn cursor(&self) -> CursorIcon {
        self.rt.cursor
    }

    /// Whether anything changed that needs a new frame.
    pub fn needs_redraw(&self) -> bool {
        self.rt.redraw || self.rt.animating || self.needs_view || self.needs_layout
    }

    fn refresh_style(&mut self) {
        let style = self.app.style(self.system_scheme);
        if style != self.style {
            self.style = style;
            self.needs_layout = true;
            self.rt.redraw = true;
        }
    }

    fn ensure(&mut self, text: &mut TextSystem) {
        self.refresh_style();
        if self.needs_view {
            let bare = self.app.window_state().bare;
            let title_bar = self.decorations == Decorations::Custom && !bare && !self.full_screen;
            let chrome = Chrome { title: self.app.title(), title_bar, rounded: title_bar && !self.maximized && !self.platform_rounds, background: !bare, menu_bar: !self.native_menus && !bare };
            let mut root = self.app.frame(self.app.view(), chrome);
            let mut pass = IdPass::default();
            root.assign_ids(WidgetId(1), 0, &mut pass);
            self.states.sweep(&pass.live);
            self.rt.focus_chain = pass.focus_chain;
            self.takes_text = pass.takes_text;
            if self.rt.focus.is_some_and(|f| !pass.live.contains(&f)) {
                self.rt.focus = None;
            }
            self.root = Some(root);
            self.needs_view = false;
            self.needs_layout = true;
        }
        if self.needs_layout || self.rt.relayout {
            self.rt.relayout = false;
            let root = self.root.as_mut().expect("view built above");
            let mut shared = Shared { text, style: self.style.clone(), scheme: self.system_scheme, states: &mut self.states, runtime: &mut self.rt };
            let mut cx = Cx { shared: &mut shared, id: WidgetId(0), bounds: Rect::ZERO };
            let area = self.safe_area.unwrap_or(Rect::from_origin_size(Point::ZERO, self.size));
            root.layout(&mut cx, Limits::tight(area.size()));
            root.set_position(area.origin());
            root.place(Point::ZERO);
            self.needs_layout = false;
        }
        self.apply_deferred();
    }

    /// Applies messages widgets sent with [`Cx::defer`](crate::Cx::defer).
    fn apply_deferred(&mut self) {
        if self.rt.deferred.is_empty() {
            return;
        }
        for m in std::mem::take(&mut self.rt.deferred) {
            let m = match m.downcast::<A::Message>() {
                Ok(m) => Some(*m),
                Err(other) => self.app.adopt(other),
            };
            if let Some(m) = m {
                self.app.update(m);
                self.needs_view = true;
            }
        }
    }

    /// Tells the app of the graphics device it is drawn with: see
    /// [`App::graphics`]. For whoever runs this, once, before the first frame.
    pub fn graphics(&mut self, graphics: &crate::app::Graphics) {
        self.app.graphics(graphics);
        self.needs_view = true;
    }

    /// How many physical pixels there are to a logical one, for widgets
    /// that have to know: see `Cx::scale`.
    pub fn set_scale(&mut self, scale: f32) {
        if self.rt.scale != scale {
            self.rt.scale = scale;
            self.rt.redraw = true;
        }
    }

    /// Lets the app move on before a frame is drawn: see [`App::step`].
    /// For whoever runs this, once before each [`draw`](Self::draw).
    pub fn step(&mut self, now: Instant) {
        let dt = self.stepped.map_or(Duration::ZERO, |t| now.saturating_duration_since(t));
        self.stepped = Some(now);
        // What it shows may be different now.
        self.needs_view |= self.app.step(now, dt);
    }

    /// Rebuilds and lays out the view if anything changed.
    pub fn refresh(&mut self, text: &mut TextSystem) {
        self.ensure(text);
    }

    /// Draws a frame.
    pub fn draw(&mut self, text: &mut TextSystem, now: Instant) -> Scene {
        self.ensure(text);
        self.rt.now = Some(now);
        self.rt.animating = false;
        self.rt.redraw = false;
        self.rt.wake_at = None;
        // Where the view does not reach, the style's background shows.
        // Transparent unless the app gave a background: behind the status bar on a phone, and wherever its view draws nothing.
        let mut scene = Scene::new(self.style.background_color());
        let root = self.root.as_ref().expect("view built in ensure");
        let mut shared = Shared { text, style: self.style.clone(), scheme: self.system_scheme, states: &mut self.states, runtime: &mut self.rt };
        let mut cx = DrawCx { cx: Cx { shared: &mut shared, id: WidgetId(0), bounds: root.bounds() }, scene: &mut scene };
        root.draw(&mut cx);
        self.drawn = Some(scene.cover());
        // What drawing found out, a viewport's size say, is the app's before
        // its next step and not a frame after it.
        self.apply_deferred();
        scene
    }

    /// Whether the interface has anything at `p`, as it was last drawn: a
    /// panel, a control, a line of text. For a host that draws this over
    /// something of its own (see `Renderer::render_over`) and needs to know
    /// whether the pointer is on the interface or on what is behind it.
    /// False until a frame has been drawn.
    pub fn hit(&self, p: Point) -> bool {
        self.drawn.as_ref().is_some_and(|cover| cover.covers(p))
    }

    /// Routes an input event, then applies any resulting messages.
    ///
    /// Says whether the interface took it, for a host that shares its
    /// input with something else: [`Status::Captured`] if a widget used it,
    /// if it was a key the app or its menus act on, or if it was a press, a
    /// release or the wheel over something the interface has drawn, which
    /// is not then meant for what is behind. A host with nothing behind the
    /// interface has no use for the answer.
    pub fn event(&mut self, text: &mut TextSystem, event: Event) -> Status {
        self.ensure(text);
        if let Event::Key(k) = &event {
            self.rt.modifiers = k.modifiers;
        }
        match &event {
            Event::PointerLeft => self.rt.pointer = None,
            Event::PointerPressed { .. } => self.rt.focus_visible = false,
            Event::WindowFocus(f) => self.set_window_focused(*f),
            e => {
                if let Some(p) = e.pos() {
                    self.rt.pointer = Some(p);
                }
            }
        }
        if matches!(event, Event::PointerMoved { .. }) {
            self.rt.cursor = CursorIcon::Default;
        }
        let mut messages = Vec::new();
        let status = {
            let root = self.root.as_mut().expect("view built in ensure");
            let mut shared = Shared { text, style: self.style.clone(), scheme: self.system_scheme, states: &mut self.states, runtime: &mut self.rt };
            let mut cx = EventCx { cx: Cx { shared: &mut shared, id: WidgetId(0), bounds: root.bounds() }, messages: &mut messages };
            root.event(&mut cx, &event)
        };
        let mut status = status;
        if let Event::Key(k) = &event
            && status == Status::Ignored
            && k.pressed
        {
            // A menu entry's shortcut comes first, then the app's own keys.
            if let Some(m) = crate::menu::shortcut_message(&crate::menu::with_app_entries(self.app.menus(), self.app.app_menu()), k).or_else(|| self.app.on_key(k)) {
                messages.push(m);
                status = Status::Captured;
            } else if k.key == Key::Tab && !self.rt.focus_chain.is_empty() {
                self.move_focus(!k.modifiers.shift);
                status = Status::Captured;
            }
        }
        // What was being carried and nobody took is let fall.
        if matches!(event, Event::PointerReleased { .. } | Event::PointerLeft) && self.rt.drag.take().is_some() {
            self.rt.redraw = true;
        }
        // On the interface, though no widget there had a use for it.
        if let Event::PointerPressed { pos, .. } | Event::PointerReleased { pos, .. } | Event::Wheel { pos, .. } = &event
            && self.hit(*pos)
        {
            status = Status::Captured;
        }
        if let Event::WindowFocus(focused) = &event
            && let Some(m) = self.app.on_window_focus(*focused)
        {
            messages.push(m);
        }
        for m in messages {
            self.app.update(m);
            self.needs_view = true;
        }
        self.apply_deferred();
        if self.rt.relayout {
            self.needs_layout = true;
        }
        self.rt.clipboard_in = None;
        status
    }

    fn move_focus(&mut self, forward: bool) {
        let chain = &self.rt.focus_chain;
        if chain.is_empty() {
            return;
        }
        let pos = self.rt.focus.and_then(|f| chain.iter().position(|&c| c == f));
        let next = match (pos, forward) {
            (None, true) => 0,
            (None, false) => chain.len() - 1,
            (Some(i), true) => (i + 1) % chain.len(),
            (Some(i), false) => (i + chain.len() - 1) % chain.len(),
        };
        self.rt.focus = Some(chain[next]);
        self.rt.focus_visible = true;
        self.rt.redraw = true;
    }

    /// Fires due timers. Returns when the runtime next needs to wake up.
    pub fn tick(&mut self, now: Instant) -> Option<Instant> {
        if let Some(rx) = &self.inbox {
            let messages: Vec<_> = rx.try_iter().collect();
            if !messages.is_empty() {
                for m in messages {
                    self.app.update(m);
                }
                self.needs_view = true;
            }
        }
        let subs = self.app.subscriptions();
        if subs.len() != self.timers.len() || subs.iter().zip(&self.timers).any(|(s, t)| s.period != t.0) {
            self.timers = subs.iter().map(|s| (s.period, now + s.period)).collect();
        }
        for (sub, timer) in subs.into_iter().zip(self.timers.iter_mut()) {
            if now >= timer.1 {
                self.app.update(sub.message);
                self.needs_view = true;
                timer.1 += sub.period;
                if timer.1 < now {
                    timer.1 = now + sub.period;
                }
            }
        }
        if self.rt.wake_at.is_some_and(|w| w <= now) {
            self.rt.wake_at = None;
            self.rt.redraw = true;
        }
        let next_timer = self.timers.iter().map(|t| t.1).min();
        match (next_timer, self.rt.wake_at) {
            (Some(a), Some(b)) => Some(a.min(b)),
            (a, b) => a.or(b),
        }
    }
}

/// However the app's run comes to an end, it is told before it goes.
impl<A: App> Drop for Ui<A> {
    fn drop(&mut self) {
        self.exiting();
    }
}
