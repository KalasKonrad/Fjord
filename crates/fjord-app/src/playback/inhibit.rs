// ── fjord-app · playback/inhibit.rs ───────────────────────────────────────
//   PlaybackCookies         the held session-bus connection + ScreenSaver / PowerManagement cookies +
//                           logind's lock (zbus since 2026-10-17: busctl never worked)
//   inhibit_screensaver     org.freedesktop.ScreenSaver.Inhibit (screen blanking/DPMS) +
//                           org.freedesktop.PowerManagement.Inhibit (sleep) on one held connection +
//                           logind's idle:sleep lock. Nothing of it in tests
//   uninhibit_screensaver   UnInhibit both, drop the connection and the lock (no-op when unavailable)
//   SleepLock / take_sleep_lock  org.freedesktop.login1.Manager.Inhibit: a file descriptor that is the lock
//                           as long as somebody has it open — nothing is left when Fjord dies
//   ActivityHold / hold_activity  the same two D-Bus blocks for something other than playback (the
//                           game pad: KDE never sees pad input), on their own connection; release()
// ─────────────────────────────────────────────────────────────────────────────
use super::*;
use std::os::fd::OwnedFd;

// ── screensaver + display inhibitor ──────────────────────────────────────────

// What keeps the screen on and the machine awake while something plays (also while Fjord's own
// screensaver shows black — the TV must not lose its HDMI signal). The desktop's ScreenSaver and
// PowerManagement inhibitions are tied to the D-Bus connection that asked for them (KWin/
// PowerDevil and GNOME release them when it closes), so `bus` is held for the whole playback;
// dropping it releases both. systemd-logind's lock is a file descriptor. So however Fjord ends, the
// system closes both with it: nothing here may need Fjord to clean up (a systemd-inhibit child did, and
// outlived every crash).
#[derive(Default)]
pub(crate) struct PlaybackCookies {
    bus: Option<zbus::blocking::Connection>,
    screensaver: Option<u32>,
    power: Option<u32>,
    sleep: Option<SleepLock>,
}

const SCREENSAVER: (&str, &str, &str) = (
    "org.freedesktop.ScreenSaver",
    "/org/freedesktop/ScreenSaver",
    "org.freedesktop.ScreenSaver",
);
const POWER: (&str, &str, &str) = (
    "org.freedesktop.PowerManagement",
    "/org/freedesktop/PowerManagement/Inhibit",
    "org.freedesktop.PowerManagement.Inhibit",
);

fn dbus_inhibit(
    bus: &zbus::blocking::Connection,
    (service, path, iface): (&str, &str, &str),
    why: &str,
) -> Option<u32> {
    match bus
        .call_method(Some(service), path, Some(iface), "Inhibit", &("Fjord", why))
        .and_then(|reply| reply.body().deserialize::<u32>())
    {
        Ok(cookie) => {
            info!("{iface} inhibited (cookie={cookie})");
            Some(cookie)
        }
        Err(e) => {
            debug!("{iface} inhibit unavailable: {e}");
            None
        }
    }
}

fn dbus_uninhibit(
    bus: &zbus::blocking::Connection,
    (service, path, iface): (&str, &str, &str),
    cookie: u32,
) {
    match bus.call_method(Some(service), path, Some(iface), "UnInhibit", &(cookie,)) {
        Ok(_) => info!("{iface} uninhibited (cookie={cookie})"),
        Err(e) => debug!("{iface} uninhibit failed (released with the connection): {e}"),
    }
}

// ── SleepLock ────────────────────────────────────────────────────────────────
/// logind's lock on idle and sleep, on any desktop with systemd. The thread that asks for it returns it,
/// so the UI doesn't wait for logind; dropping the handle closes the lock, also one still on its way.
struct SleepLock(#[allow(dead_code)] std::thread::JoinHandle<Option<OwnedFd>>);

impl SleepLock {
    fn ask(
        bus: impl FnOnce() -> zbus::Result<zbus::blocking::Connection> + Send + 'static,
    ) -> Self {
        SleepLock(std::thread::spawn(move || {
            match bus().and_then(|bus| take_sleep_lock(&bus)) {
                Ok(lock) => {
                    info!("sleep inhibited (logind)");
                    Some(lock)
                }
                Err(e) => {
                    debug!("logind sleep inhibit unavailable: {e}");
                    None
                }
            }
        }))
    }
}

fn take_sleep_lock(bus: &zbus::blocking::Connection) -> zbus::Result<OwnedFd> {
    let reply = bus.call_method(
        Some("org.freedesktop.login1"),
        "/org/freedesktop/login1",
        Some("org.freedesktop.login1.Manager"),
        "Inhibit",
        &("idle:sleep", "Fjord", "Playback", "block"),
    )?;
    let lock: zbus::zvariant::OwnedFd = reply.body().deserialize()?;
    // A copy with close-on-exec, so programs Fjord starts (a browser) don't get it. zbus has one without
    // for a moment more, until it lets go of the answer.
    Ok(lock.into())
}

pub(crate) fn inhibit_screensaver() -> PlaybackCookies {
    // Tests play things too: they leave the computer they run on alone.
    if cfg!(test) {
        return PlaybackCookies::default();
    }
    let bus = match zbus::blocking::Connection::session() {
        Ok(bus) => Some(bus),
        Err(e) => {
            debug!("session bus unavailable, no screen-saver inhibit: {e}");
            None
        }
    };
    let screensaver = bus
        .as_ref()
        .and_then(|b| dbus_inhibit(b, SCREENSAVER, "Playback"));
    let power = bus
        .as_ref()
        .and_then(|b| dbus_inhibit(b, POWER, "Playback"));
    PlaybackCookies {
        bus,
        screensaver,
        power,
        sleep: Some(SleepLock::ask(zbus::blocking::Connection::system)),
    }
}

pub(crate) fn uninhibit_screensaver(mut cookies: PlaybackCookies) {
    if let Some(bus) = cookies.bus.take() {
        if let Some(c) = cookies.screensaver {
            dbus_uninhibit(&bus, SCREENSAVER, c);
        }
        if let Some(c) = cookies.power {
            dbus_uninhibit(&bus, POWER, c);
        }
    }
    if cookies.sleep.take().is_some() {
        info!("logind sleep inhibitor released");
    }
}

// ── ActivityHold ─────────────────────────────────────────────────────────────
/// Screen blanking and sleep blocked for something other than playback — the game pad (KDE judges
/// idleness by keyboard and mouse through KWin, which never sees pad input; `SimulateUserActivity`
/// doesn't reach KWin's idle timer on Plasma 6 Wayland). Its own connection, so releasing it never
/// touches playback's; dropping it releases both blocks too.
pub(crate) struct ActivityHold {
    bus: zbus::blocking::Connection,
    screensaver: Option<u32>,
    power: Option<u32>,
}

pub(crate) fn hold_activity(why: &str) -> Option<ActivityHold> {
    if cfg!(test) {
        return None;
    }
    let bus = zbus::blocking::Connection::session().ok()?;
    let screensaver = dbus_inhibit(&bus, SCREENSAVER, why);
    let power = dbus_inhibit(&bus, POWER, why);
    if screensaver.is_none() && power.is_none() {
        return None;
    }
    Some(ActivityHold {
        bus,
        screensaver,
        power,
    })
}

impl ActivityHold {
    pub(crate) fn release(self) {
        if let Some(cookie) = self.screensaver {
            dbus_uninhibit(&self.bus, SCREENSAVER, cookie);
        }
        if let Some(cookie) = self.power {
            dbus_uninhibit(&self.bus, POWER, cookie);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Read;
    use std::os::fd::AsRawFd;
    use std::os::unix::net::UnixStream;
    use zbus::blocking::{Connection, connection::Builder};

    /// logind, as far as Fjord asks it: every lock's other end, which reads its end when nobody has the
    /// lock open any more.
    struct Logind(std::sync::mpsc::Sender<(String, UnixStream)>);

    #[zbus::interface(name = "org.freedesktop.login1.Manager")]
    impl Logind {
        fn inhibit(&self, what: &str, who: &str, why: &str, mode: &str) -> zbus::zvariant::OwnedFd {
            let (ours, lock) = UnixStream::pair().unwrap();
            let asked = [what, who, why, mode].join(" ");
            self.0.send((asked, ours)).unwrap();
            OwnedFd::from(lock).into()
        }
    }

    fn held(mut other_end: &UnixStream) -> bool {
        let wait = Some(std::time::Duration::from_millis(100));
        other_end.set_read_timeout(wait).unwrap();
        other_end.read(&mut [0]).is_err()
    }

    fn let_go(other_end: &UnixStream) -> bool {
        (0..50).any(|_| !held(other_end))
    }

    /// Closing it is enough, which the system does when Fjord dies, and no program Fjord starts has it.
    #[test]
    fn the_sleep_lock_goes_with_fjord() {
        let (a, b) = UnixStream::pair().unwrap();
        let (locks, asked) = std::sync::mpsc::channel();
        let server = std::thread::spawn(move || -> zbus::Result<Connection> {
            let server = Builder::async_io_unix_stream(a)
                .server(zbus::Guid::generate())?
                .p2p();
            server
                .serve_at("/org/freedesktop/login1", Logind(locks))?
                .build()
        });
        let bus = Builder::async_io_unix_stream(b).p2p().build().unwrap();
        let _server = server.join().unwrap().unwrap();

        let lock = take_sleep_lock(&bus).unwrap();
        let (what, other_end) = asked.recv().unwrap();
        assert_eq!(what, "idle:sleep Fjord Playback block");
        let info = format!("/proc/self/fdinfo/{}", lock.as_raw_fd());
        let info = std::fs::read_to_string(info).unwrap();
        let flags = info.lines().find_map(|l| l.strip_prefix("flags:"));
        let flags = u32::from_str_radix(flags.unwrap().trim(), 8).unwrap();
        assert_ne!(flags & 0o2000000, 0, "not close-on-exec");
        assert!(held(&other_end));
        drop(lock);
        assert!(let_go(&other_end));

        let lock = SleepLock::ask(move || Ok(bus));
        let (_, other_end) = asked.recv().unwrap();
        assert!(held(&other_end));
        drop(lock);
        assert!(let_go(&other_end));
    }

    #[test]
    fn tests_take_no_lock() {
        let cookies = inhibit_screensaver();
        assert!(cookies.bus.is_none() && cookies.sleep.is_none());
        assert!(hold_activity("A test").is_none());
    }
}
