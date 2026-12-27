//! .desktop app discovery + launching.

use gtk::prelude::*;
use gtk::{gdk, gio};

use crate::shell::Shell;

pub fn all_apps() -> Vec<gio::AppInfo> {
    let mut v: Vec<gio::AppInfo> = gio::AppInfo::all()
        .into_iter()
        .filter(|a| a.should_show())
        .collect();
    v.sort_by_key(|a| a.display_name().to_lowercase());
    v
}

/// Icon for a running window's app_id (Wayland app_id is usually the
/// desktop file name without ".desktop").
pub fn icon_for_app_id(app_id: &str) -> Option<gio::Icon> {
    if app_id.is_empty() {
        return None;
    }
    for id in [
        format!("{app_id}.desktop"),
        format!("{}.desktop", app_id.to_lowercase()),
    ] {
        if let Some(info) = gio_unix::DesktopAppInfo::new(&id) {
            if let Some(i) = info.icon() {
                return Some(i);
            }
        }
    }
    let names = [app_id, "application-x-executable"];
    Some(gio::ThemedIcon::from_names(&names).upcast())
}

pub fn icon_image(icon: Option<&gio::Icon>, px: i32) -> gtk::Image {
    let img = match icon {
        Some(i) if in_theme(i) && theme_file_exists(i, px) => gtk::Image::from_gicon(i),
        // the theme lists it, but its file is gone (an icon cache older than
        // an uninstall): the file itself, wherever it really is
        Some(i) if in_theme(i) => match file_icon(i, px) {
            Some(p) => gtk::Image::from_paintable(Some(&p)),
            None => {
                note_missing(i, "the icon cache lists a file that's gone");
                generic_icon()
            }
        },
        // not in the icon theme in use: look in the other installed themes
        // (e.g. Additional Drivers' "jockey" icon is only in Ubuntu's Yaru),
        // then for the file itself
        Some(i) => match other_theme_icon(i, px).or_else(|| file_icon(i, px)) {
            Some(p) => gtk::Image::from_paintable(Some(&p)),
            None => {
                note_missing(i, "not found in any icon theme or icon folder");
                generic_icon()
            }
        },
        None => generic_icon(),
    };
    img.set_pixel_size(px);
    img
}

/// The "some program" icon. (Newer Adwaita themes - Ubuntu 26.04 - have
/// no full-color application-x-executable any more: then the symbolic one,
/// so it's never the "missing image" picture.)
fn generic_icon() -> gtk::Image {
    let names = [
        "application-x-executable",
        "application-x-executable-symbolic",
        "system-run-symbolic",
    ];
    gtk::Image::from_gicon(&gio::ThemedIcon::from_names(&names))
}

/// Say once in the log (rusttouch.log) that an app's icon wasn't where
/// GTK looked - to know why an icon shows wrong.
fn note_missing(icon: &gio::Icon, why: &str) {
    thread_local! {
        static SAID: std::cell::RefCell<Vec<String>> = const { std::cell::RefCell::new(Vec::new()) };
    }
    let name = icon.to_string().map(|s| s.to_string()).unwrap_or_default();
    let first = SAID.with(|s| {
        let mut s = s.borrow_mut();
        let new = !s.contains(&name);
        if new {
            s.push(name.clone());
        }
        new
    });
    if first {
        let theme = gdk::Display::default()
            .map(|d| gtk::IconTheme::for_display(&d))
            .map(|t| {
                format!(
                    "theme {:?}, searching {:?}",
                    t.theme_name(),
                    t.search_path()
                )
            })
            .unwrap_or_default();
        eprintln!("rusttouch: icon {name:?}: {why} ({theme})");
    }
}

/// The icon's own file, found by hand: `<data dir>/icons/hicolor/<size>/apps/`
/// (the PNG nearest above the size wanted, else the biggest, else the SVG)
/// and `/usr/share/pixmaps`. For when GTK's theme lookup misses an icon
/// that's installed (a stale or unreadable icon cache, a theme that doesn't
/// fall back to hicolor...).
fn icon_file_path(name: &str, px: i32, data_dirs: &[std::path::PathBuf]) -> Option<std::path::PathBuf> {
    if name.is_empty() || name.contains('/') || name.starts_with('.') {
        return None;
    }
    let mut pngs: Vec<(i32, std::path::PathBuf)> = Vec::new();
    let mut svg = None;
    for d in data_dirs {
        let hicolor = d.join("icons/hicolor");
        let Ok(sizes) = std::fs::read_dir(&hicolor) else {
            continue;
        };
        for e in sizes.flatten() {
            let dir = e.file_name().to_string_lossy().into_owned();
            let size = dir
                .split_once('x')
                .and_then(|(w, h)| (w == h.split('@').next().unwrap_or("")).then_some(w))
                .and_then(|w| w.parse::<i32>().ok());
            let apps = e.path().join("apps");
            match size {
                Some(n) => {
                    let f = apps.join(format!("{name}.png"));
                    if f.is_file() {
                        pngs.push((n, f));
                    }
                }
                None if dir == "scalable" && svg.is_none() => {
                    let f = apps.join(format!("{name}.svg"));
                    if f.is_file() {
                        svg = Some(f);
                    }
                }
                None => {}
            }
        }
    }
    let png = pngs
        .iter()
        .filter(|(n, _)| *n >= px)
        .min_by_key(|(n, _)| *n)
        .or_else(|| pngs.iter().max_by_key(|(n, _)| *n))
        .map(|(_, f)| f.clone());
    png.or(svg).or_else(|| {
        ["png", "svg", "xpm"]
            .iter()
            .map(|x| std::path::Path::new("/usr/share/pixmaps").join(format!("{name}.{x}")))
            .find(|f| f.is_file())
    })
}

fn file_icon(icon: &gio::Icon, px: i32) -> Option<gdk::Paintable> {
    let themed = icon.downcast_ref::<gio::ThemedIcon>()?;
    let mut dirs = vec![gtk::glib::user_data_dir()];
    dirs.extend(gtk::glib::system_data_dirs());
    // (on a 2x screen: a picture twice the size)
    let scale = gdk::Display::default()
        .and_then(|d| d.monitors().item(0))
        .and_downcast::<gdk::Monitor>()
        .map(|m| m.scale_factor())
        .unwrap_or(1)
        .max(1);
    themed.names().iter().find_map(|n| {
        let f = icon_file_path(n, px * scale, &dirs)?;
        match gdk::Texture::from_filename(&f) {
            Ok(t) => {
                note_missing(icon, &format!("not in the icon theme, loaded {}", f.display()));
                Some(t.upcast())
            }
            Err(e) => {
                eprintln!("rusttouch: icon {}: {e}", f.display());
                None
            }
        }
    })
}

/// Can the icon theme in use draw this icon? (Files and other non-theme
/// icons always count.)
fn in_theme(icon: &gio::Icon) -> bool {
    if icon.downcast_ref::<gio::ThemedIcon>().is_none() {
        return true;
    }
    gdk::Display::default()
        .map(|d| gtk::IconTheme::for_display(&d).has_gicon(icon))
        .unwrap_or(true)
}

/// Is the file the icon theme would draw this icon from really there? (No:
/// an icon cache still listing an icon that was uninstalled.)
fn theme_file_exists(icon: &gio::Icon, px: i32) -> bool {
    let Some(d) = gdk::Display::default() else {
        return true;
    };
    let p = gtk::IconTheme::for_display(&d).lookup_by_gicon(
        icon,
        px,
        1,
        gtk::TextDirection::None,
        gtk::IconLookupFlags::empty(),
    );
    file_exists(&p)
}

fn file_exists(p: &gtk::IconPaintable) -> bool {
    match p.file().and_then(|f| f.path()) {
        Some(path) => path.exists(),
        // (drawn from somewhere that isn't a file: resources, built in)
        None => true,
    }
}

thread_local! {
    /// the other installed icon themes, made once
    static OTHER_THEMES: Vec<gtk::IconTheme> = {
        let mut names: Vec<String> = ["/usr/share/icons", "/usr/local/share/icons"]
            .iter()
            .filter_map(|d| std::fs::read_dir(d).ok())
            .flatten()
            .flatten()
            .filter(|e| e.path().join("index.theme").is_file())
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        names.dedup();
        // the usual desktop themes first
        names.sort_by_key(|n| !matches!(n.as_str(), "Yaru" | "Adwaita" | "hicolor" | "breeze" | "Papirus"));
        names
            .into_iter()
            .map(|n| {
                let t = gtk::IconTheme::new();
                t.set_theme_name(Some(&n));
                t
            })
            .collect()
    };
}

fn other_theme_icon(icon: &gio::Icon, px: i32) -> Option<gdk::Paintable> {
    OTHER_THEMES.with(|themes| {
        let t = themes.iter().find(|t| t.has_gicon(icon))?;
        let p = t.lookup_by_gicon(
            icon,
            px,
            2,
            gtk::TextDirection::None,
            gtk::IconLookupFlags::empty(),
        );
        file_exists(&p).then(|| p.upcast())
    })
}

/// Icon + label button used in the drawer and the dock.
pub fn tile(info: &gio::AppInfo, icon_px: i32) -> gtk::Button {
    let vbox = gtk::Box::new(gtk::Orientation::Vertical, 4);
    // (centered when the tile is bigger than it, like on the home screen)
    vbox.set_valign(gtk::Align::Center);
    vbox.set_halign(gtk::Align::Center);
    let icon = info.icon();
    vbox.append(&icon_image(icon.as_ref(), icon_px));

    let label = gtk::Label::new(Some(info.display_name().as_str()));
    label.set_ellipsize(gtk::pango::EllipsizeMode::End);
    label.set_max_width_chars(10);
    label.set_justify(gtk::Justification::Center);
    vbox.append(&label);

    let b = gtk::Button::builder().child(&vbox).build();
    b.add_css_class("tile");
    b
}

pub fn launch(shell: &Shell, info: &gio::AppInfo) {
    let ctx = gdk::Display::default().map(|d| d.app_launch_context());
    if let Some(c) = &ctx {
        // these are only for rusttouch itself (see session/rusttouch-shell)
        c.unsetenv("GDK_DEBUG");
        c.unsetenv("GTK_A11Y");
        c.unsetenv("GTK_USE_PORTAL");
    }
    eprintln!(
        "rusttouch: [{:.1}s] launching {}",
        crate::shell::uptime(),
        info.display_name()
    );
    shell.before_launch();
    match info.launch(&[], ctx.as_ref()) {
        Ok(()) => shell.launching(),
        Err(e) => eprintln!("rusttouch: failed to launch {}: {e}", info.display_name()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_icon_files() {
        let root = std::env::temp_dir().join(format!("rt-icons-{}", std::process::id()));
        let apps = |d: &str| root.join("icons/hicolor").join(d).join("apps");
        for d in ["48x48", "128x128", "256x256", "scalable"] {
            std::fs::create_dir_all(apps(d)).unwrap();
        }
        for d in ["48x48", "128x128", "256x256"] {
            std::fs::write(apps(d).join("dev.x.App.png"), b"").unwrap();
        }
        std::fs::write(apps("scalable").join("dev.x.App.svg"), b"").unwrap();
        std::fs::write(apps("scalable").join("only.svg"), b"").unwrap();
        let dirs = vec![root.clone()];
        assert_eq!(icon_file_path("dev.x.App", 64, &dirs), Some(apps("128x128").join("dev.x.App.png")));
        assert_eq!(icon_file_path("dev.x.App", 512, &dirs), Some(apps("256x256").join("dev.x.App.png")));
        assert_eq!(icon_file_path("only", 64, &dirs), Some(apps("scalable").join("only.svg")));
        assert_eq!(icon_file_path("../etc", 64, &dirs), None);
        assert_eq!(icon_file_path("nothing", 64, &dirs), None);
        let _ = std::fs::remove_dir_all(&root);
    }
}
