//! Light or dark, from the desktop portal, for the layer surface. winit does
//! this itself for an ordinary window.

use std::sync::mpsc;
use std::time::Duration;
use zbus::blocking::{Connection, Proxy};
use zbus::zvariant::OwnedValue;

const APPEARANCE: &str = "org.freedesktop.appearance";
const KEY: &str = "color-scheme";

/// 1 asks for dark, 2 for light, 0 for neither, which is light.
fn dark(value: &OwnedValue) -> bool {
    value.downcast_ref::<u32>() == Ok(1)
}

/// Tell `set` the setting now, waiting for it a moment, and on each change.
/// Without a portal `set` is not called.
pub(crate) fn watch(set: impl Fn(bool) + Send + 'static, now: impl FnOnce(bool)) {
    let (first, wait) = mpsc::channel();
    std::thread::spawn(move || {
        let _ = follow(&first, set);
    });
    if let Ok(value) = wait.recv_timeout(Duration::from_millis(500)) {
        now(value);
    }
}

fn follow(first: &mpsc::Sender<bool>, set: impl Fn(bool)) -> zbus::Result<()> {
    let bus = Connection::session()?;
    let portal = Proxy::new(
        &bus,
        "org.freedesktop.portal.Desktop",
        "/org/freedesktop/portal/desktop",
        "org.freedesktop.portal.Settings",
    )?;
    // Subscribed before reading, so that no change is missed between.
    let changes = portal.receive_signal("SettingChanged")?;
    // Portals older than 1.15 have only `Read`, which wraps the value twice.
    let value: OwnedValue = portal
        .call("ReadOne", &(APPEARANCE, KEY))
        .or_else(|_| portal.call("Read", &(APPEARANCE, KEY)))?;
    let value = match value.downcast_ref::<zbus::zvariant::Value>() {
        Ok(inner) => inner.try_to_owned()?,
        Err(_) => value,
    };
    let _ = first.send(dark(&value));
    for message in changes {
        let body = message.body();
        let (space, key, value): (String, String, OwnedValue) = body.deserialize()?;
        if space == APPEARANCE && key == KEY {
            set(dark(&value));
        }
    }
    Ok(())
}
