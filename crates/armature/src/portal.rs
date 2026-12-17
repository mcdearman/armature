//! The desktop's light or dark preference on Linux. No window system tells
//! a window of it there, so it is read from the desktop portal, which
//! GNOME, KDE Plasma and others answer alike, over the session bus.

use zbus::blocking::{Connection, Proxy};
use zbus::zvariant::{OwnedValue, Value};

use crate::app::Scheme;

const NAMESPACE: &str = "org.freedesktop.appearance";
const KEY: &str = "color-scheme";

/// Calls `heard` with the preference now, and whenever it changes, from a
/// thread of its own. Where there is no portal to ask it is never called.
pub(crate) fn watch_scheme(heard: impl Fn(Scheme) + Send + 'static) {
    let _ = std::thread::Builder::new().name("color-scheme".into()).spawn(move || {
        let _ = follow(&heard);
    });
}

fn follow(heard: &dyn Fn(Scheme)) -> zbus::Result<()> {
    let bus = Connection::session()?;
    let settings = Proxy::new(&bus, "org.freedesktop.portal.Desktop", "/org/freedesktop/portal/desktop", "org.freedesktop.portal.Settings")?;
    // Listened for before it is asked, so that no change falls in between.
    let changes = settings.receive_signal_with_args("SettingChanged", &[(0, NAMESPACE), (1, KEY)])?;
    // `ReadOne` is the newer of the two; `Read` wraps its answer once more.
    let now = settings.call::<_, _, OwnedValue>("ReadOne", &(NAMESPACE, KEY)).or_else(|_| settings.call("Read", &(NAMESPACE, KEY)));
    if let Some(scheme) = now.ok().as_deref().and_then(scheme_of) {
        heard(scheme);
    }
    for change in changes {
        let body = change.body();
        if let Ok((_, _, value)) = body.deserialize::<(&str, &str, Value<'_>)>()
            && let Some(scheme) = scheme_of(&value)
        {
            heard(scheme);
        }
    }
    Ok(())
}

/// 1 asks for dark. 2 asks for light and 0 for nothing, which is light here.
fn scheme_of(value: &Value<'_>) -> Option<Scheme> {
    match value {
        Value::U32(1) => Some(Scheme::Dark),
        Value::U32(_) => Some(Scheme::Light),
        Value::Value(inner) => scheme_of(inner),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_portals_answer_is_read_wrapped_or_not() {
        assert_eq!(scheme_of(&Value::U32(1)), Some(Scheme::Dark));
        assert_eq!(scheme_of(&Value::U32(0)), Some(Scheme::Light));
        assert_eq!(scheme_of(&Value::U32(2)), Some(Scheme::Light));
        assert_eq!(scheme_of(&Value::Value(Box::new(Value::U32(1)))), Some(Scheme::Dark));
        assert_eq!(scheme_of(&Value::from("dark")), None);
    }
}
