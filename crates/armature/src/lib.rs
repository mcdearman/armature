//! # Armature
//!
//! A cross-platform GUI framework with no look of its own. It opens windows,
//! routes input, lays out and draws a tree of widgets, and keeps widget
//! state such as hover, focus and animation between rebuilds. What things
//! look like is up to a toolkit built on top: the framework carries the
//! toolkit's theme to its widgets as an opaque [`Style`] and never reads it.
//!
//! An interface is described in one of two ways. A [`Reactive`] app is a
//! network of behaviors (values over continuous time) and events, built once
//! from its inputs, from [`frp`]. An [`App`] is the Elm architecture: it owns
//! its state, turns messages into state changes in `update`, and describes
//! the interface in `view`. An `App` runs as a reactive app through [`Elm`],
//! so both share one runtime.
//!
//! Included here are the widgets that only arrange or capture, such as rows,
//! columns, stacks and mouse areas, and the logic of controls that are hard
//! to get right, such as the text-editing [`document`] model, without any
//! painting. [`controls`] does the same for sliders, scrolling and text
//! fields.

#[cfg(target_os = "android")]
mod android;
mod anim;
mod app;
mod clipboard;
pub mod controls;
mod core;
pub mod document;
mod event;
mod menu;
mod platform;
mod reactive;
mod runtime;
mod shell;
pub mod testing;
mod touch;
pub mod widgets;

pub use anim::Anim;
pub use app::{App, Chrome, Decorations, Graphics, Proxy, Scheme, Style, Subscription, WindowGeometry, WindowSettings, WindowState};
pub use core::{Align, Cx, CursorIcon, DrawCx, Element, EventCx, Length, Limits, Padding, ResizeEdge, Widget, WidgetId, WindowRequest};
pub use event::{Event, Key, KeyEvent, Modifiers, PointerButton, Status};
pub use menu::{with_app_entries, Menu, MenuEntry, Shortcut};
#[cfg(target_os = "android")]
pub use reactive::run_reactive_in;
pub use reactive::{run_reactive, Driver, Elm, Inputs, Outputs, Reactive, Signal};
pub use runtime::Ui;
/// Behaviors and events: see [`Reactive`].
pub use armature_frp as frp;
pub use shell::{on_menu_chosen, run, Error};
#[cfg(target_os = "android")]
pub use shell::{run_in, AndroidApp};

/// The graphics library everything here is drawn with, for an app that
/// draws with the same device: see [`App::graphics`].
pub use armature_render::wgpu;
pub use armature_render::{Color, Corners, Cover, FontFamily, Fonts, Image, Paint, Point, Rect, Scene, Shadow, Size, Span, TextLayout, TextStyle};
