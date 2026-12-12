//! The system's date, time and time zone: read and changed through
//! systemd's timedated (`timedatectl`). Shared by RustTouch, its settings app
//! and RustTV.
//!
//! Changing them is the system's business: timedated asks polkit. Where
//! polkit allows it without a password (some systems let administrators),
//! it just happens. Otherwise there's no password dialog to show it in
//! (these desktops run no polkit agent), so the change comes back as
//! [`Error::NeedsPassword`]: the caller asks for an administrator's password
//! on its own keyboard and tries again, and the command runs through
//! `sudo -k -S` with that password (as RustTV's updates do).
//!
//! Nothing here goes through a shell: a zone must be one the system lists,
//! and a date and time are checked and written out again as plain numbers.

#![allow(dead_code)]

use std::process::{Command, Stdio};

/// Why a change didn't happen.
#[derive(Debug, Clone, PartialEq)]
pub enum Error {
    /// the system wants an administrator's password for it
    NeedsPassword,
    /// anything else, said simply
    Failed(String),
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Error::NeedsPassword => write!(f, "it needs an administrator's password"),
            Error::Failed(s) => write!(f, "{s}"),
        }
    }
}

/// What timedated says now.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Status {
    /// e.g. "America/New_York" (empty: not known)
    pub zone: String,
    /// the clock is set from the internet (NTP)
    pub ntp: bool,
    /// there is something that can set it from the internet
    pub can_ntp: bool,
}

/// `timedatectl show` output (Key=value lines) -> Status.
pub fn parse_show(text: &str) -> Status {
    let mut s = Status::default();
    for line in text.lines() {
        let Some((k, v)) = line.split_once('=') else {
            continue;
        };
        let v = v.trim();
        match k.trim() {
            "Timezone" => s.zone = v.to_string(),
            "NTP" => s.ntp = v == "yes",
            "CanNTP" => s.can_ntp = v == "yes",
            _ => {}
        }
    }
    s
}

/// What timedated says now (blocking: run it off the main thread when you
/// can - it's quick, though). Falls back to /etc/localtime for the zone when
/// timedatectl isn't there.
pub fn status() -> Status {
    let mut s = Command::new("timedatectl")
        .args(["show", "--no-pager"])
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .ok()
        .filter(|o| o.status.success())
        .map(|o| parse_show(&String::from_utf8_lossy(&o.stdout)))
        .unwrap_or_default();
    if s.zone.is_empty() {
        s.zone = system_zone().unwrap_or_default();
    }
    s
}

/// The zone a /etc/localtime link points at: ".../zoneinfo/Europe/Paris" ->
/// "Europe/Paris" (also "posix/..." and "right/..." copies of the data).
pub fn zone_from_link(target: &str) -> Option<String> {
    let (_, rest) = target.rsplit_once("zoneinfo/")?;
    let rest = rest
        .strip_prefix("posix/")
        .or_else(|| rest.strip_prefix("right/"))
        .unwrap_or(rest);
    is_zone_name(rest).then(|| rest.to_string())
}

/// The system's zone, from /etc/localtime (or /etc/timezone). Not from $TZ.
pub fn system_zone() -> Option<String> {
    if let Ok(t) = std::fs::read_link("/etc/localtime") {
        if let Some(z) = zone_from_link(&t.to_string_lossy()) {
            return Some(z);
        }
    }
    let t = std::fs::read_to_string("/etc/timezone").ok()?;
    let z = t.trim();
    is_zone_name(z).then(|| z.to_string())
}

/// Looks like a zone name ("Europe/Paris", "UTC", "America/Argentina/Salta",
/// "Etc/GMT+5"): letters, digits, `_ + -`, parts joined by `/`; no empty or
/// dot parts, nothing that starts with `-`.
pub fn is_zone_name(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 64
        && !s.starts_with('-')
        && s.split('/').all(|p| {
            !p.is_empty()
                && !p.starts_with('.')
                && p.chars()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '+' | '-'))
        })
}

/// The zones in a zone1970.tab / zone.tab file (third column), sorted, once
/// each, with UTC.
pub fn parse_zone_tab(text: &str) -> Vec<String> {
    let mut v: Vec<String> = text
        .lines()
        .filter(|l| !l.trim_start().starts_with('#'))
        .filter_map(|l| l.split('\t').nth(2))
        .map(|z| z.trim().to_string())
        .filter(|z| is_zone_name(z))
        .collect();
    v.push("UTC".into());
    v.sort();
    v.dedup();
    v
}

/// Every zone the system knows (timedatectl list-timezones, else the tz
/// data's zone list).
pub fn zones() -> Vec<String> {
    if let Some(o) = Command::new("timedatectl")
        .args(["list-timezones", "--no-pager"])
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .ok()
        .filter(|o| o.status.success())
    {
        let mut v: Vec<String> = String::from_utf8_lossy(&o.stdout)
            .lines()
            .map(|l| l.trim().to_string())
            .filter(|z| is_zone_name(z))
            .collect();
        if !v.is_empty() {
            v.sort();
            v.dedup();
            return v;
        }
    }
    for f in [
        "/usr/share/zoneinfo/zone1970.tab",
        "/usr/share/zoneinfo/zone.tab",
    ] {
        if let Ok(t) = std::fs::read_to_string(f) {
            let v = parse_zone_tab(&t);
            if v.len() > 1 {
                return v;
            }
        }
    }
    vec!["UTC".into()]
}

/// "America/Argentina/Buenos_Aires" -> ("America", "Argentina/Buenos_Aires");
/// "UTC" -> ("Other", "UTC").
pub fn split_zone(z: &str) -> (&str, &str) {
    match z.split_once('/') {
        Some((r, c)) if r != "Etc" => (r, c),
        _ => ("Other", z),
    }
}

/// The regions (first part) of `zones`, in order, once each.
pub fn regions(zones: &[String]) -> Vec<String> {
    let mut v: Vec<String> = zones
        .iter()
        .map(|z| split_zone(z).0.to_string())
        .collect();
    v.sort();
    v.dedup();
    // (the odd ones last)
    if let Some(i) = v.iter().position(|r| r == "Other") {
        let o = v.remove(i);
        v.push(o);
    }
    v
}

/// The zones in `region` (as split_zone splits them).
pub fn in_region<'a>(zones: &'a [String], region: &str) -> Vec<&'a String> {
    zones
        .iter()
        .filter(|z| split_zone(z).0 == region)
        .collect()
}

/// How a zone reads: "America/Argentina/Buenos_Aires" -> "Buenos Aires,
/// Argentina (America)"; "Europe/Paris" -> "Paris (Europe)"; "UTC" -> "UTC".
pub fn zone_label(z: &str) -> String {
    let parts: Vec<String> = z.split('/').map(|p| p.replace('_', " ")).collect();
    match parts.as_slice() {
        [one] => one.clone(),
        [region, city] => format!("{city} ({region})"),
        [region, mid @ .., city] => format!("{city}, {} ({region})", mid.join(", ")),
        [] => String::new(),
    }
}

/// Just the place: "America/Argentina/Buenos_Aires" -> "Buenos Aires,
/// Argentina"; "Europe/Paris" -> "Paris".
pub fn city_label(z: &str) -> String {
    let (_, rest) = split_zone(z);
    let mut parts: Vec<String> = rest.split('/').map(|p| p.replace('_', " ")).collect();
    parts.reverse();
    parts.join(", ")
}

fn leap(y: i32) -> bool {
    (y % 4 == 0 && y % 100 != 0) || y % 400 == 0
}

fn days_in(y: i32, m: u32) -> u32 {
    match m {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 if leap(y) => 29,
        2 => 28,
        _ => 0,
    }
}

/// "2026-12-04" (also "2026/12/4") -> (2026, 12, 4). Years 2000..=2099 (a
/// clock set outside that is a typo).
pub fn parse_date(s: &str) -> Result<(i32, u32, u32), String> {
    let bad = || format!("\"{}\" isn't a date like 2026-12-04", s.trim());
    let parts: Vec<&str> = s.trim().split(['-', '/', '.']).collect();
    let [y, m, d] = parts.as_slice() else {
        return Err(bad());
    };
    let num = |p: &str| -> Option<u32> {
        (!p.is_empty() && p.len() <= 4 && p.chars().all(|c| c.is_ascii_digit()))
            .then(|| p.parse().ok())
            .flatten()
    };
    let (Some(y), Some(m), Some(d)) = (num(y), num(m), num(d)) else {
        return Err(bad());
    };
    let y = y as i32;
    if !(2000..=2099).contains(&y) {
        return Err(format!("the year should be between 2000 and 2099, not {y}"));
    }
    if !(1..=12).contains(&m) {
        return Err(format!("there's no month {m}"));
    }
    if d < 1 || d > days_in(y, m) {
        return Err(format!("that month has no day {d}"));
    }
    Ok((y, m, d))
}

/// "14:05", "2:05 PM", "2:05pm", "14:05:30" -> (hour, minute, second).
pub fn parse_time(s: &str) -> Result<(u32, u32, u32), String> {
    let bad = || format!("\"{}\" isn't a time like 14:05", s.trim());
    let t = s.trim().to_ascii_lowercase();
    let (t, pm) = if let Some(r) = t.strip_suffix("pm") {
        (r.trim_end().to_string(), Some(true))
    } else if let Some(r) = t.strip_suffix("am") {
        (r.trim_end().to_string(), Some(false))
    } else {
        (t, None)
    };
    let parts: Vec<&str> = t.split(['.', ':']).collect();
    let num = |p: &str| -> Option<u32> {
        (!p.is_empty() && p.len() <= 2 && p.chars().all(|c| c.is_ascii_digit()))
            .then(|| p.parse().ok())
            .flatten()
    };
    let (h, m, sec) = match parts.as_slice() {
        [h, m] => (num(h), num(m), Some(0)),
        [h, m, s] => (num(h), num(m), num(s)),
        _ => return Err(bad()),
    };
    let (Some(mut h), Some(m), Some(sec)) = (h, m, sec) else {
        return Err(bad());
    };
    if let Some(pm) = pm {
        if !(1..=12).contains(&h) {
            return Err(bad());
        }
        h = match (h, pm) {
            (12, false) => 0,
            (12, true) => 12,
            (h, true) => h + 12,
            (h, false) => h,
        };
    }
    if h > 23 || m > 59 || sec > 59 {
        return Err(bad());
    }
    Ok((h, m, sec))
}

/// What timedatectl set-time is given: "2026-12-04 14:05:00".
pub fn datetime_arg(date: (i32, u32, u32), time: (u32, u32, u32)) -> String {
    format!(
        "{:04}-{:02}-{:02} {:02}:{:02}:{:02}",
        date.0, date.1, date.2, time.0, time.1, time.2
    )
}

/// Did timedatectl/polkit say it needs someone to authenticate?
pub fn needs_auth(stderr: &str) -> bool {
    let s = stderr.to_lowercase();
    s.contains("interactive authentication required")
        || s.contains("access denied")
        || s.contains("not authorized")
        || s.contains("permission denied")
}

/// sudo's complaints, said simply (None: not about the password).
pub fn sudo_error(stderr: &str) -> Option<&'static str> {
    let s = stderr.to_lowercase();
    if s.contains("sudoers") || s.contains("not allowed") {
        Some("this account isn't an administrator")
    } else if s.contains("incorrect")
        || s.contains("try again")
        || s.contains("no password was provided")
        || s.contains("a password is required")
    {
        Some("wrong password")
    } else {
        None
    }
}

/// timedatectl's own message, without the "Failed to ...: " lead-in.
fn tidy(stderr: &str) -> String {
    let s = stderr.trim();
    let s = s.lines().last().unwrap_or(s).trim();
    let s = s.rsplit_once(": ").map(|(_, r)| r).unwrap_or(s);
    if s.is_empty() {
        "it didn't work".into()
    } else {
        s.trim_end_matches('.').to_string()
    }
}

/// Run `timedatectl <args>`: straight (polkit decides) without a password,
/// through `sudo -k -S` with one.
fn run(args: &[&str], password: Option<&str>) -> Result<(), Error> {
    let out = match password {
        None => Command::new("timedatectl")
            .arg("--no-ask-password")
            .args(args)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .output()
            .map_err(|e| Error::Failed(format!("couldn't run timedatectl: {e}")))?,
        Some(pw) => {
            if !has("sudo") {
                return Err(Error::Failed("sudo isn't installed".into()));
            }
            let mut child = Command::new("sudo")
                .args(["-k", "-S", "-p", "", "--", "timedatectl", "--no-ask-password"])
                .args(args)
                .stdin(Stdio::piped())
                .stdout(Stdio::null())
                .stderr(Stdio::piped())
                .spawn()
                .map_err(|e| Error::Failed(format!("couldn't ask for permission: {e}")))?;
            if let Some(mut i) = child.stdin.take() {
                use std::io::Write;
                let _ = writeln!(i, "{pw}");
            }
            child
                .wait_with_output()
                .map_err(|e| Error::Failed(format!("couldn't ask for permission: {e}")))?
        }
    };
    if out.status.success() {
        return Ok(());
    }
    let err = String::from_utf8_lossy(&out.stderr);
    if password.is_some() {
        if let Some(e) = sudo_error(&err) {
            return Err(Error::Failed(e.into()));
        }
    } else if needs_auth(&err) {
        return Err(Error::NeedsPassword);
    }
    Err(Error::Failed(tidy(&err)))
}

fn has(cmd: &str) -> bool {
    std::env::var_os("PATH")
        .map(|p| std::env::split_paths(&p).any(|d| d.join(cmd).is_file()))
        .unwrap_or(false)
}

/// Is timedatectl there at all?
pub fn available() -> bool {
    has("timedatectl")
}

/// Change the time zone (one of [`zones`]). Blocking.
pub fn set_zone(zone: &str, password: Option<&str>) -> Result<(), Error> {
    if !is_zone_name(zone) || !zones().iter().any(|z| z == zone) {
        return Err(Error::Failed(format!("unknown time zone {zone}")));
    }
    run(&["set-timezone", zone], password)
}

/// Set the clock from the internet, or not. Blocking.
pub fn set_ntp(on: bool, password: Option<&str>) -> Result<(), Error> {
    run(&["set-ntp", if on { "true" } else { "false" }], password)?;
    if on {
        // the internet keeps the time now, not the one set by hand
        forget_set_time();
    }
    Ok(())
}

/// Set the date and time by hand (local time, in the system's zone). Turns
/// setting it from the internet off first - it would only put it back (and
/// timedated refuses while it's on). Blocking.
pub fn set_time(
    date: (i32, u32, u32),
    time: (u32, u32, u32),
    password: Option<&str>,
) -> Result<(), Error> {
    if status().ntp {
        set_ntp(false, password)?;
    }
    run(&["set-time", &datetime_arg(date, time)], password)?;
    remember_set_time();
    Ok(())
}

// ---- keeping the time set by hand
//
// Some tablets lose the time while they sleep: when they wake up, something
// (a broken or unpowered hardware clock, a resume script running
// `hwclock --hctosys`) puts the system clock back to some fixed time. So
// when the time is set by hand, remember it together with how long the
// machine had been running then (the kernel's boot-time clock, which counts
// sleep and isn't moved when the date is changed). From those, the time it
// should be now is known: the clocks show that whenever the system clock
// has gone off it, and [`restore_set_time`] puts the system clock back.
// It only holds until the next restart (the boot-time clock starts again).

/// The system clock is "off" the remembered one by more than this (seconds):
/// less isn't worth correcting (and can be the clocks' own rounding).
const DRIFT: f64 = 90.0;

/// ~/.local/state/rustdesktop/clock-set: "<boot id> <seconds since boot>
/// <seconds since 1970>", written when the time is set by hand.
fn set_time_file() -> Option<std::path::PathBuf> {
    let base = std::env::var_os("XDG_STATE_HOME")
        .map(std::path::PathBuf::from)
        .filter(|p| p.is_absolute())
        .or_else(|| {
            std::env::var_os("HOME").map(|h| std::path::PathBuf::from(h).join(".local/state"))
        })?;
    Some(base.join("rustdesktop").join("clock-set"))
}

/// This boot's id (a different one after a restart).
fn boot_id() -> Option<String> {
    let s = std::fs::read_to_string("/proc/sys/kernel/random/boot_id").ok()?;
    let s = s.trim();
    (!s.is_empty()).then(|| s.to_string())
}

/// Seconds since the machine started, sleep included (/proc/uptime is the
/// kernel's boot-time clock: setting the date doesn't move it).
fn since_boot() -> Option<f64> {
    let s = std::fs::read_to_string("/proc/uptime").ok()?;
    s.split_whitespace().next()?.parse().ok()
}

fn wall_secs() -> f64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs_f64())
        .unwrap_or(0.0)
}

/// The file's "<boot id> <since boot> <since 1970>" -> its parts.
fn parse_set_time(text: &str) -> Option<(String, f64, f64)> {
    let mut it = text.split_whitespace();
    let boot = it.next()?.to_string();
    let up: f64 = it.next()?.parse().ok()?;
    let wall: f64 = it.next()?.parse().ok()?;
    (up.is_finite() && wall.is_finite()).then_some((boot, up, wall))
}

/// Seconds to add to the system clock to get the time set by hand, given
/// the remembered (boot, since boot, since 1970) and the same now. None:
/// nothing to correct (another boot, or the clock is right).
fn correction_from(saved: &(String, f64, f64), boot: &str, up: f64, wall: f64) -> Option<f64> {
    let (sboot, sup, swall) = saved;
    if sboot != boot || up < *sup {
        return None;
    }
    let d = swall + (up - sup) - wall;
    (d.abs() > DRIFT).then_some(d)
}

/// The time was just set by hand: remember it.
pub fn remember_set_time() {
    let (Some(p), Some(boot), Some(up)) = (set_time_file(), boot_id(), since_boot()) else {
        return;
    };
    let wall = wall_secs();
    if let Some(dir) = p.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    // (written beside it, then moved over it: never half a file)
    let tmp = p.with_extension("new");
    if std::fs::write(&tmp, format!("{boot} {up:.3} {wall:.3}\n")).is_ok() {
        let _ = std::fs::rename(&tmp, &p);
    }
}

/// The time isn't kept by hand any more.
pub fn forget_set_time() {
    if let Some(p) = set_time_file() {
        let _ = std::fs::remove_file(p);
    }
}

/// Seconds to add to the system clock to get the time set by hand, when the
/// system clock has gone off it (e.g. reset while the tablet slept).
pub fn correction() -> Option<f64> {
    let text = std::fs::read_to_string(set_time_file()?).ok()?;
    let saved = parse_set_time(&text)?;
    correction_from(&saved, &boot_id()?, since_boot()?, wall_secs())
}

/// The system clock has gone off the time set by hand: try to set it back
/// (without asking for a password - where that needs one, the clocks show
/// the right time anyway). Blocking.
pub fn restore_set_time() {
    if correction().is_none() {
        return;
    }
    let Some(now) = now() else { return };
    let Ok(arg) = now.format("%Y-%m-%d %H:%M:%S") else {
        return;
    };
    match run(&["set-time", arg.as_str()], None) {
        Ok(()) => eprintln!("rusttouch: the clock had been reset - put back to {arg}"),
        Err(e) => eprintln!("rusttouch: the clock had been reset - showing {arg} ({e})"),
    }
}

/// Overwrite a password in memory (zeros are still valid text).
pub fn wipe(s: &mut String) {
    // SAFETY: zero bytes are valid UTF-8
    unsafe { s.as_bytes_mut() }.fill(0);
    s.clear();
}

/// The local time zone for showing the time. GLib keeps the zone it first
/// read for the life of the program, so a zone changed in Settings wouldn't
/// show until the next login: read the system's each time instead (unless
/// $TZ says otherwise).
pub fn local_tz() -> gtk::glib::TimeZone {
    if std::env::var_os("TZ").is_none() {
        if let Some(z) = system_zone() {
            // (g_time_zone_new_identifier needs GLib 2.68 - the plain one
            // does: the name comes from the system's own link, so it's known)
            #[allow(deprecated)]
            return gtk::glib::TimeZone::new(Some(z.as_str()));
        }
    }
    gtk::glib::TimeZone::local()
}

/// Now, in the system's current zone - the time set by hand, if the system
/// clock has gone off it since (see [`correction`]).
pub fn now() -> Option<gtk::glib::DateTime> {
    let n = gtk::glib::DateTime::now(&local_tz()).ok()?;
    match correction() {
        Some(d) => n.add_seconds(d).ok(),
        None => Some(n),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn set_time_kept() {
        let saved = parse_set_time("abc 100.000 1800000000.000\n").unwrap();
        assert_eq!(saved, ("abc".to_string(), 100.0, 1_800_000_000.0));
        // an hour later, clock still right: nothing to correct
        assert_eq!(correction_from(&saved, "abc", 3700.0, 1_800_003_600.0), None);
        // reset back a day while it slept: a day forward
        let d = correction_from(&saved, "abc", 3700.0, 1_799_917_200.0).unwrap();
        assert!((d - 86_400.0).abs() < 1e-6);
        // another boot: not known any more
        assert_eq!(correction_from(&saved, "xyz", 3700.0, 1_799_917_200.0), None);
        assert_eq!(parse_set_time("abc 1"), None);
        assert_eq!(parse_set_time("abc x 1"), None);
    }

    #[test]
    fn show_output() {
        let s = parse_show(
            "Timezone=Europe/Berlin\nLocalRTC=no\nCanNTP=yes\nNTP=no\nNTPSynchronized=no\n",
        );
        assert_eq!(s.zone, "Europe/Berlin");
        assert!(!s.ntp);
        assert!(s.can_ntp);
        let s = parse_show("Timezone=UTC\nCanNTP=no\nNTP=yes\n");
        assert_eq!(s.zone, "UTC");
        assert!(s.ntp);
        assert!(!s.can_ntp);
        assert_eq!(parse_show(""), Status::default());
    }

    #[test]
    fn zone_names() {
        for ok in [
            "UTC",
            "Europe/Paris",
            "America/Argentina/Buenos_Aires",
            "Etc/GMT+5",
            "Etc/GMT-14",
            "America/Port-au-Prince",
        ] {
            assert!(is_zone_name(ok), "{ok}");
        }
        for bad in [
            "",
            "../etc/passwd",
            "Europe/../../x",
            "/Europe/Paris",
            "Europe/Paris/",
            "Europe//Paris",
            "-x",
            "Europe/Paris; rm",
            "Europe/Par is",
            "Europe/.hidden",
            "Ευρώπη/Αθήνα",
        ] {
            assert!(!is_zone_name(bad), "{bad}");
        }
    }

    #[test]
    fn localtime_link() {
        assert_eq!(
            zone_from_link("/usr/share/zoneinfo/America/New_York").as_deref(),
            Some("America/New_York")
        );
        assert_eq!(
            zone_from_link("../usr/share/zoneinfo/Europe/Paris").as_deref(),
            Some("Europe/Paris")
        );
        assert_eq!(
            zone_from_link("/usr/share/zoneinfo/posix/Asia/Tokyo").as_deref(),
            Some("Asia/Tokyo")
        );
        assert_eq!(zone_from_link("/usr/share/zoneinfo/UTC").as_deref(), Some("UTC"));
        assert_eq!(zone_from_link("/etc/somewhere"), None);
        assert_eq!(zone_from_link("/usr/share/zoneinfo/"), None);
    }

    #[test]
    fn zone_tab() {
        let t = "# comment\n\
                 AD\t+4230+00131\tEurope/Andorra\n\
                 AR\t-3436-05827\tAmerica/Argentina/Buenos_Aires\tBuenos Aires (BA, CF)\n\
                 FR,MC\t+4852+00220\tEurope/Paris\n\
                 broken line\n\
                 XX\t+0000+00000\t../bad\n";
        assert_eq!(
            parse_zone_tab(t),
            vec![
                "America/Argentina/Buenos_Aires",
                "Europe/Andorra",
                "Europe/Paris",
                "UTC"
            ]
        );
    }

    #[test]
    fn regions_and_labels() {
        let zones: Vec<String> = [
            "UTC",
            "America/New_York",
            "Europe/Paris",
            "America/Argentina/Salta",
            "Etc/GMT+5",
        ]
        .iter()
        .map(|s| s.to_string())
        .collect();
        assert_eq!(regions(&zones), vec!["America", "Europe", "Other"]);
        assert_eq!(in_region(&zones, "America").len(), 2);
        assert_eq!(in_region(&zones, "Other"), vec!["UTC", "Etc/GMT+5"]);
        assert_eq!(split_zone("Etc/GMT+5"), ("Other", "Etc/GMT+5"));
        assert_eq!(zone_label("Europe/Paris"), "Paris (Europe)");
        assert_eq!(
            zone_label("America/Argentina/Buenos_Aires"),
            "Buenos Aires, Argentina (America)"
        );
        assert_eq!(zone_label("UTC"), "UTC");
        assert_eq!(city_label("America/New_York"), "New York");
        assert_eq!(
            city_label("America/Argentina/Buenos_Aires"),
            "Buenos Aires, Argentina"
        );
        assert_eq!(city_label("UTC"), "UTC");
    }

    #[test]
    fn dates() {
        assert_eq!(parse_date("2026-12-04"), Ok((2026, 12, 4)));
        assert_eq!(parse_date(" 2026/1/9 "), Ok((2026, 1, 9)));
        assert_eq!(parse_date("2028-02-29"), Ok((2028, 2, 29)));
        assert_eq!(parse_date("2000-02-29"), Ok((2000, 2, 29)));
        assert!(parse_date("2026-02-29").is_err());
        assert!(parse_date("2026-04-31").is_err());
        assert!(parse_date("2026-13-01").is_err());
        assert!(parse_date("2026-00-10").is_err());
        assert!(parse_date("2026-01-00").is_err());
        assert!(parse_date("1999-01-01").is_err());
        assert!(parse_date("2026-12").is_err());
        assert!(parse_date("2026-12-04-1").is_err());
        assert!(parse_date("2026-1a-04").is_err());
        assert!(parse_date("-2026-12-04").is_err());
        assert!(parse_date("").is_err());
    }

    #[test]
    fn times() {
        assert_eq!(parse_time("14:05"), Ok((14, 5, 0)));
        assert_eq!(parse_time("0:00"), Ok((0, 0, 0)));
        assert_eq!(parse_time("23:59:59"), Ok((23, 59, 59)));
        assert_eq!(parse_time("2:05 PM"), Ok((14, 5, 0)));
        assert_eq!(parse_time("2:05pm"), Ok((14, 5, 0)));
        assert_eq!(parse_time("12:30 am"), Ok((0, 30, 0)));
        assert_eq!(parse_time("12:30 pm"), Ok((12, 30, 0)));
        assert_eq!(parse_time("9.15"), Ok((9, 15, 0)));
        assert!(parse_time("24:00").is_err());
        assert!(parse_time("12:60").is_err());
        assert!(parse_time("13:00 pm").is_err());
        assert!(parse_time("0:10 am").is_err());
        assert!(parse_time("1405").is_err());
        assert!(parse_time("14:05:60").is_err());
        assert!(parse_time("14:-5").is_err());
        assert!(parse_time("").is_err());
    }

    #[test]
    fn set_time_argument() {
        assert_eq!(
            datetime_arg((2026, 1, 9), (7, 5, 0)),
            "2026-01-09 07:05:00"
        );
    }

    #[test]
    fn error_messages() {
        assert!(needs_auth(
            "Failed to set time zone: Interactive authentication required."
        ));
        assert!(needs_auth("Failed to set time: Access denied"));
        assert!(!needs_auth(
            "Failed to set time: Automatic time synchronization is enabled"
        ));
        assert_eq!(
            sudo_error("user is not in the sudoers file."),
            Some("this account isn't an administrator")
        );
        assert_eq!(
            sudo_error("sudo: 1 incorrect password attempt"),
            Some("wrong password")
        );
        assert_eq!(sudo_error("Failed to set time zone: Invalid time zone"), None);
        assert_eq!(
            tidy("Failed to set time: Automatic time synchronization is enabled\n"),
            "Automatic time synchronization is enabled"
        );
        assert_eq!(tidy(""), "it didn't work");
    }

    #[test]
    fn wiping() {
        let mut s = String::from("hunter2");
        wipe(&mut s);
        assert!(s.is_empty());
    }
}
