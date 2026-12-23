# Armature

A cross-platform GUI framework in Rust with no look of its own. Armature opens windows, routes input, lays out and draws a tree of widgets, and keeps widget state between rebuilds. What things look like is up to a toolkit built on top.

[Neo](https://github.com/mcdearman/neo) is the first such toolkit. `crates/armature/examples/retro.rs` is a second, much smaller one, there to show that nothing in the framework assumes a style.

## Crates

| Crate | Role |
|---|---|
| `armature-render` | wgpu renderer. The caller supplies every colour, shadow and typeface. Each shape is one instanced SDF quad: rounded rectangles, borders, Gaussian drop and inner shadows, arcs, lines and area fills. Also backdrop blur, images with mipmaps, text, and PNG readback. |
| `armature` | Windows, input, layout, the app loop, widget state, a headless test harness, the widgets that only arrange or capture (rows, columns, stacks, spacing, pictures, mouse areas, plain labels, and a viewport for a game or anything else that draws its own picture on the window's graphics device), and the text-editing model. |

## How an app is written

Interfaces are functional reactive programs. A `Reactive` app is built once from its inputs: what its widgets send is an `Event`, and time, the window's scheme and focus are `Behavior`s, values over continuous time. It gives back its view, title and menus as behaviors. `armature-frp` holds the library: Conal Elliott's behaviors and events, run push-pull, so events are pushed through the network in glitch-free transactions and behaviors are worked out only when a frame or an event samples them. A view that depends on time gets frames only while it is moving.

```rust
use armature::frp::Event;
use armature::{Element, Inputs, Outputs, Reactive};

impl Reactive for Counter {
    type Message = Msg;
    type Handle = ();
    fn build(self, io: Inputs<Msg>) -> (Outputs<Msg>, ()) {
        let count = io.ui.fold(0, |n, m| match m { Msg::Inc => n + 1, Msg::Dec => n - 1 });
        let mut out = Outputs::new(count.map(|n| view(n)));
        out.title = count.map(|n| format!("{n}"));
        (out, ())
    }
}
```

An `App` in the Elm architecture, which owns its state, turns messages into state changes in `update`, and describes the interface for the current state in `view`, still works: `Elm` runs it as a reactive app whose state is a fold over its messages, so both kinds share the runtime.

```rust
use armature::widgets::column;
use armature::{App, Element};

#[derive(Default)]
struct Hello;

impl App for Hello {
    type Message = ();
    fn update(&mut self, _: ()) {}
    fn view(&self) -> Element<()> {
        column().padding(24.0).push("Hello").into()
    }
}

fn main() -> Result<(), armature::Error> {
    armature::run(Hello)
}
```

## How a toolkit supplies its look

Three methods on `App` are the whole seam:

- `style` returns a `Style`. A toolkit attaches its own theme with `Style::new(theme)`, and its widgets read it back with `cx.style::<Theme>()`. The framework itself reads only the default text colour and style, the window's corner radius, and whether to blur what is behind the window.
- `fonts` returns the typefaces to draw text with. System fonts are always available as a fallback.
- `frame` wraps the view in whatever the window needs drawn: its background and, with `Decorations::Custom`, a title bar.

An app's `menus` (File, Edit and so on) are separate from all this. On macOS the framework puts them in the system's menu bar; elsewhere it asks `frame` to draw them at the top of the window. Shortcuts on menu entries work either way.

A toolkit usually hides these behind its own app trait, as Neo does, so that apps never see them.

## Running the example and the tests

```sh
cargo run -p armature --example retro
cargo test --workspace
```

The tests render on the GPU, headlessly, so they need a graphics adapter: any Metal, Vulkan, DX12 or GL device, including a software rasteriser.

## Platforms

macOS, Windows and Linux (Wayland and X11), through winit and wgpu, and Android.

## Android

On Android an app is a library (a `cdylib`) that the system loads into an activity, and it begins at `android_main`, which is handed the activity. The app is run in it with `run_in`:

```rust
#[cfg(target_os = "android")]
#[unsafe(no_mangle)]
fn android_main(activity: armature::AndroidApp) {
    armature::run_in(activity, Hello).unwrap();
    // winit makes one event loop in a process; a new activity needs a new process.
    std::process::exit(0);
}
```

It is built with the NDK's compilers and packaged by `cargo apk` (or `cargo ndk`); winit's `android-native-activity` backend is what Armature uses there, so the package's activity is `android.app.NativeActivity`, which `cargo apk` writes into the manifest. Give the activity a theme with no action bar (`theme = "@android:style/Theme.DeviceDefault.NoActionBar"` under `[package.metadata.android.application]`): the native activity draws over the whole window, but its content, and so the view, would be laid out below an action bar that is never drawn. `android/hello` is a small app packaged so, which the Android workflow starts on an emulator, taps, puts away and brings back, keeping a picture of the screen after each.

What is different on a phone:

- The window is the screen. `frame` is asked for no title bar and no rounded corners.
- The view is laid out clear of the status bar, the navigation bar and the soft keyboard: inside the native activity's content rectangle, which is resized for the keyboard. Behind them, and wherever the view draws nothing, the window shows the style's `background`.
- A finger is the pointer. A tap presses and lets go where it lands, and then the pointer leaves, so nothing stays hovered. A drag is a pointer drag, except over something that scrolls with `ScrollLogic`, which takes a drag up or down over as a scroll (the content's press is let go away from it, so nothing is clicked) and lets the content fly on when the finger lifts. A second finger lets go of the first's press and the two pinch (`Event::Pinch`). `Cx::touch` says whether the pointer is a finger.
- The soft keyboard comes up while a widget that takes text (`Widget::takes_text`) has focus, and goes when it loses it. What is typed on it arrives as key events, as from a keyboard.
- The clipboard is Android's own, through JNI.
- Text is set in the system's fonts from `/system/fonts` where the app gives none of its own.
- When the app is put away Android takes its window. The surface drawn on is let go of as it goes, nothing is drawn while the app is away, and a new surface is made for the window it gets when it is brought back; the graphics device and everything on it (pictures, text) stay as they were.

The headless harness plays fingers too (`tap`, `swipe`, `finger_down`), and can lay the view out as a phone would (`set_full_screen`, `set_safe_area`), so all of this is tested on a desktop.

Not yet: a long press for the secondary button, typing through an input method's composition (a native activity hears only the keys an input method sends as keys: most letters, not whole words from suggestions), and telling the keyboard which kind of text a field takes.

## Licence

MIT or Apache-2.0, at your option.
