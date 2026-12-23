//! A counter tapped with a finger: Armature on an Android phone.
#![cfg(target_os = "android")]

use armature::widgets::{column, mouse_area};
use armature::{App, Element};

#[derive(Default)]
struct Taps {
    count: u32,
}

#[derive(Clone)]
enum Msg {
    Tap,
}

impl App for Taps {
    type Message = Msg;

    fn title(&self) -> String {
        "Armature".into()
    }

    fn update(&mut self, m: Msg) {
        match m {
            Msg::Tap => {
                self.count += 1;
                log::info!("tapped {} times", self.count);
            }
        }
    }

    fn view(&self) -> Element<Msg> {
        column()
            .padding(48.0)
            .push("Armature on Android")
            .push(
                mouse_area(format!("Tapped {} times. Tap here.", self.count)).on_press(|| Msg::Tap),
            )
            .into()
    }
}

#[unsafe(no_mangle)]
fn android_main(activity: armature::AndroidApp) {
    android_logger::init_once(
        android_logger::Config::default()
            .with_tag("armature")
            .with_max_level(log::LevelFilter::Info),
    );
    log::info!("started");
    if let Err(e) = armature::run_in(activity, Taps::default()) {
        log::error!("{e}");
    }
    // Android may start this library again in the same process for a new activity.
    std::process::exit(0);
}
