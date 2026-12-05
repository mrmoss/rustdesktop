//! Settings > Date & time: the time zone (a region, then a place in it), the
//! time set from the internet or by hand - all with the remote. The system's
//! clock is changed through timedatectl (see timedate.rs); when the system
//! wants an administrator's password for that, it's asked for on RustTV's
//! keyboard.

use crate::timedate::{self, Error};
use crate::{keyboard, ui, Tv};
use gtk::glib;
use gtk::prelude::*;
use std::rc::Rc;
use std::sync::Arc;

/// A change to the system's clock (blocking; given the administrator's
/// password when the system wants one).
type Change = Arc<dyn Fn(Option<&str>) -> Result<(), Error> + Send + Sync>;

/// What the Settings row shows: where the clock is set to.
pub fn summary() -> String {
    timedate::system_zone()
        .map(|z| timedate::city_label(&z))
        .unwrap_or_default()
}

fn zone_text(zone: &str) -> String {
    if zone.is_empty() {
        "Not set".into()
    } else {
        timedate::zone_label(zone)
    }
}

fn auto_text(st: &timedate::Status) -> &'static str {
    match (st.can_ntp, st.ntp) {
        (false, _) => "Not available",
        (true, true) => "On",
        (true, false) => "Off",
    }
}

/// Make a change to the clock off the main thread; if the system wants an
/// administrator's password, ask for it and try again with it. `ok`: what to
/// say when it worked.
fn change(tv: &Tv, doing: &str, why: &'static str, f: Change, ok: String) {
    tv.toast(doing);
    run(f, None, why, ok);
}

fn run(f: Change, password: Option<String>, why: &'static str, ok: String) {
    let with_pw = password.is_some();
    std::thread::spawn(move || {
        let r = match password {
            Some(mut pw) => {
                let r = f(Some(&pw));
                timedate::wipe(&mut pw);
                r
            }
            None => f(None),
        };
        crate::on_main(move || {
            crate::with_tv(|t| match r {
                Ok(()) => {
                    t.toast(&ok);
                    // (the rows show it)
                    t.change(|_| {});
                }
                Err(Error::NeedsPassword) if !with_pw => {
                    keyboard::ask_secret(t, why, move |_t, pw| {
                        if !pw.is_empty() {
                            run(f.clone(), Some(pw), why, ok.clone());
                        }
                    });
                }
                Err(e) => t.toast(&format!("Couldn't change it: {e}")),
            });
        });
    });
}

pub fn page(tv: &Tv) {
    if !timedate::available() {
        tv.toast("Setting the time needs timedatectl (part of systemd)");
        return;
    }
    let st = timedate::status();
    let body = ui::list();

    // now, ticking (stops when the page goes)
    let (now_row, now_v) = ui::row("Now", "", || {});
    body.append(&now_row);
    let tick = {
        let w = now_v.downgrade();
        move || {
            let Some(l) = w.upgrade() else {
                return glib::ControlFlow::Break;
            };
            let text = timedate::now().and_then(|n| n.format("%a %b %-e, %Y  %H:%M:%S").ok());
            if let Some(s) = text {
                l.set_text(&s);
            }
            glib::ControlFlow::Continue
        }
    };
    tick();
    glib::timeout_add_seconds_local(1, tick);

    let t = tv.clone();
    let (zone_b, zone_v) = ui::row("Time zone", &zone_text(&st.zone), move || pick_zone(&t));
    body.append(&zone_b);

    let t = tv.clone();
    let (auto_b, auto_v) = ui::row("Set automatically", auto_text(&st), move || {
        let st = timedate::status();
        if !st.can_ntp {
            t.toast("No time service is installed (systemd-timesyncd)");
            return;
        }
        let on = !st.ntp;
        let f: Change = Arc::new(move |pw| timedate::set_ntp(on, pw));
        change(
            &t,
            if on {
                "Turning on automatic time..."
            } else {
                "Turning off automatic time..."
            },
            "Your password, to change how the time is set",
            f,
            if on {
                "The time is set from the internet".into()
            } else {
                "Automatic time is off".into()
            },
        );
    });
    body.append(&auto_b);

    // by hand: the date and the time, one at a time (with the other as it
    // is now)
    let t = tv.clone();
    let (date_b, _) = ui::row("Set the date", "", move || {
        let today = timedate::now()
            .and_then(|n| n.format("%Y-%m-%d").ok())
            .map(|s| s.to_string())
            .unwrap_or_default();
        keyboard::ask(&t, "Date (year-month-day)", &today, |t, text| {
            let d = match timedate::parse_date(&text) {
                Ok(d) => d,
                Err(e) => return t.toast(&format!("Date: {e}")),
            };
            set_time(t, Some(d), None);
        });
    });
    body.append(&date_b);
    let t = tv.clone();
    let (time_b, _) = ui::row("Set the time", "", move || {
        let now = timedate::now()
            .and_then(|n| n.format("%H:%M").ok())
            .map(|s| s.to_string())
            .unwrap_or_default();
        keyboard::ask(&t, "Time (hours:minutes)", &now, |t, text| {
            let tm = match timedate::parse_time(&text) {
                Ok(tm) => tm,
                Err(e) => return t.toast(&format!("Time: {e}")),
            };
            set_time(t, None, Some(tm));
        });
    });
    body.append(&time_b);

    let note = gtk::Label::new(Some(
        "Setting the date or time by hand turns automatic time off. Changing the system's \
         clock may need an administrator's password: it's asked for when it does.",
    ));
    note.add_css_class("note");
    note.set_wrap(true);
    note.set_xalign(0.0);
    body.append(&note);

    let pg = ui::page("Date & time", &body);
    let refresh: Rc<dyn Fn()> = Rc::new(move || {
        let st = timedate::status();
        zone_v.set_text(&zone_text(&st.zone));
        auto_v.set_text(auto_text(&st));
    });
    tv.push_page(&pg, None, Some(refresh));
}

/// Set the clock by hand: the date or the time given, the other as it is.
fn set_time(tv: &Tv, date: Option<(i32, u32, u32)>, time: Option<(u32, u32, u32)>) {
    let Some(now) = timedate::now() else {
        return tv.toast("Couldn't read the clock");
    };
    let d = date.unwrap_or((now.year(), now.month() as u32, now.day_of_month() as u32));
    let tm = time.unwrap_or((now.hour() as u32, now.minute() as u32, now.second() as u32));
    let f: Change = Arc::new(move |pw| timedate::set_time(d, tm, pw));
    change(
        tv,
        "Setting the clock...",
        "Your password, to set the clock",
        f,
        format!("Clock set: {}", timedate::datetime_arg(d, tm)),
    );
}

/// The time zone: pick a region, then a place in it (the long lists have a
/// Search row).
fn pick_zone(tv: &Tv) {
    let zones = Rc::new(timedate::zones());
    let current = timedate::status().zone;
    let regions = timedate::regions(&zones);
    let here = timedate::split_zone(&current).0.to_string();
    let opts = regions.iter().map(|r| (r.clone(), r.clone())).collect();
    ui::choose(tv, "Time zone: region", opts, &here, move |t, region| {
        let opts: Vec<(String, String)> = timedate::in_region(&zones, &region)
            .into_iter()
            .map(|z| (z.clone(), timedate::city_label(z)))
            .collect();
        let current = current.clone();
        // (the region list has gone back already: open the places next)
        let t2 = t.clone();
        let _ = glib::idle_add_local_once(move || {
            ui::choose(&t2, &format!("Time zone: {region}"), opts, &current, |t, zone| {
                let z = zone.clone();
                let f: Change = Arc::new(move |pw| timedate::set_zone(&z, pw));
                change(
                    t,
                    "Changing the time zone...",
                    "Your password, to change the time zone",
                    f,
                    format!("Time zone: {}", timedate::zone_label(&zone)),
                );
            });
        });
    });
}
