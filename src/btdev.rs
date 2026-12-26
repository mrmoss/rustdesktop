//! Bluetooth devices from BlueZ (`bluetoothctl`): the list both RustTouch and
//! RustTV show - what kind of device each one is (for its little picture),
//! its battery, and for earbuds the left / right bud and the case one by one
//! when the buds tell. Blocking (a scan takes seconds): call from a worker
//! thread.
//!
//! Batteries come from two places:
//! * BlueZ's own battery level ("Battery Percentage"), which most headphones,
//!   mice, keyboards and game pads report - one number for the device.
//! * AirPods and Beats also announce each bud and the case to everyone
//!   nearby (Apple's "proximity pairing" message), the way an iPhone shows
//!   them when you open the case. Those messages come from a changing private
//!   address, not the buds' own, so they're matched to your paired buds by
//!   model, and the closest one wins. Seen while scanning (the list scans
//!   when it opens) - open the case near the screen to get them.

use std::process::{Command, Stdio};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Earbuds,
    Headphones,
    Speaker,
    Mouse,
    Keyboard,
    Gamepad,
    Pen,
    Phone,
    Computer,
    Watch,
    Display,
    Other,
}

/// One battery of a device: the whole device, or a part of it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Part {
    Left,
    Right,
    Case,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Level {
    pub part: Part,
    pub pct: u8,
    pub charging: bool,
}

#[derive(Clone, Debug)]
pub struct BtDevice {
    pub mac: String,
    pub name: String,
    pub paired: bool,
    pub connected: bool,
    /// has a real name: a nickname you gave it, or one it says itself
    /// (otherwise `name` is just its address)
    pub named: bool,
    pub kind: Kind,
    /// the whole device's battery, if it says
    pub battery: Option<u8>,
    /// left bud, right bud, case - when the buds tell them apart
    pub parts: Vec<Level>,
}

impl BtDevice {
    /// "L 90% · R 80% · Case 50%", or "80%", or "" (no battery known).
    /// ("+": charging.) RustTV's list shows this; RustTouch draws them.
    #[allow(dead_code)]
    pub fn battery_text(&self) -> String {
        if !self.parts.is_empty() {
            return self
                .parts
                .iter()
                .map(|l| {
                    let p = match l.part {
                        Part::Left => "L",
                        Part::Right => "R",
                        Part::Case => "Case",
                    };
                    format!("{p} {}%{}", l.pct, if l.charging { "+" } else { "" })
                })
                .collect::<Vec<_>>()
                .join(" · ");
        }
        self.battery.map(|b| format!("{b}%")).unwrap_or_default()
    }
}

/// Run with a timeout; (success, stdout).
fn run(secs: u32, cmd: &str, args: &[&str]) -> (bool, String) {
    match Command::new("timeout")
        .arg(secs.to_string())
        .arg(cmd)
        .args(args)
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
    {
        Ok(o) => (
            o.status.success(),
            String::from_utf8_lossy(&o.stdout).into_owned(),
        ),
        Err(_) => (false, String::new()),
    }
}

/// A field of `bluetoothctl info`: its own line ("\tPaired: yes"), the
/// *last* one with that name (a device's name can hold a line break and a
/// fake "Paired: yes" - it comes first, the real line after).
fn field<'a>(info: &'a str, key: &str) -> Option<&'a str> {
    info.lines().rev().find_map(|l| {
        l.trim_start()
            .strip_prefix(key)?
            .strip_prefix(':')
            .map(str::trim)
    })
}

/// BlueZ's battery level in a device's `bluetoothctl info` (0..100).
pub fn battery_of(info: &str) -> Option<u8> {
    field(info, "Battery Percentage")
        .and_then(number)
        .and_then(|n| u8::try_from(n.clamp(0, 100)).ok())
}

/// "0x5a (90)" / "0xffffffc4 (-60)" / "90": the number.
fn number(v: &str) -> Option<i64> {
    if let (Some(a), Some(b)) = (v.find('('), v.rfind(')')) {
        if a < b {
            if let Ok(n) = v[a + 1..b].trim().parse() {
                return Some(n);
            }
        }
    }
    let v = v.split_whitespace().next()?;
    match v.strip_prefix("0x") {
        Some(h) => i64::from_str_radix(h, 16).ok(),
        None => v.parse().ok(),
    }
}

/// The bytes of a hex dump line ("  07 19 01 0e ...   ......"): the hex
/// part, before the gap to the text column. None: not a dump line.
fn hex_line(l: &str) -> Option<Vec<u8>> {
    if !l.starts_with(|c: char| c.is_whitespace()) {
        return None;
    }
    let t = l.trim_start();
    let hex = t.split("  ").next().unwrap_or("");
    let mut out = Vec::new();
    for tok in hex.split(' ').filter(|s| !s.is_empty()) {
        if tok.len() != 2 {
            return None;
        }
        out.push(u8::from_str_radix(tok, 16).ok()?);
    }
    (!out.is_empty()).then_some(out)
}

/// The manufacturer data a device last advertised: (company id, bytes).
/// bluetoothctl writes "ManufacturerData.Key: 0x004c (76)" (older:
/// "ManufacturerData Key: 0x004c") then a "...Value:" line and a hex dump.
fn manufacturer_data(info: &str) -> Vec<(u16, Vec<u8>)> {
    let mut out: Vec<(u16, Vec<u8>)> = Vec::new();
    let mut key: Option<u16> = None;
    let mut collecting = false;
    for l in info.lines() {
        if collecting {
            if let Some(b) = hex_line(l) {
                if let Some(last) = out.last_mut() {
                    last.1.extend(b);
                }
                continue;
            }
            collecting = false;
        }
        let t = l.trim_start();
        let Some(rest) = t.strip_prefix("ManufacturerData") else {
            continue;
        };
        let rest = rest.trim_start_matches(['.', ' ']);
        if let Some(v) = rest.strip_prefix("Key:") {
            key = number(v.trim()).and_then(|n| u16::try_from(n).ok());
        } else if rest.starts_with("Value:") {
            if let Some(k) = key.take() {
                out.push((k, Vec::new()));
                collecting = true;
            }
        }
    }
    out
}

const APPLE: u16 = 0x004c;

/// AirPods / Beats over the air: (model, left, right, case).
struct Proximity {
    model: u16,
    rssi: i64,
    levels: Vec<Level>,
}

/// Apple's proximity-pairing message (type 0x07): the model, then each
/// bud's and the case's battery in tens of percent (15: not known - a bud
/// out of reach, the case with no bud in it).
fn proximity(data: &[u8], rssi: i64) -> Option<Proximity> {
    if data.len() < 8 || data[0] != 0x07 {
        return None;
    }
    let model = u16::from(data[3]) | (u16::from(data[4]) << 8);
    // which bud is the "primary" one decides the order of the two levels
    let flip = (data[5] >> 4) & 0x02 == 0;
    let (hi, lo) = (data[6] >> 4, data[6] & 0x0f);
    let (left, right) = if flip { (hi, lo) } else { (lo, hi) };
    let charge = data[7] >> 4;
    let case = data[7] & 0x0f;
    let (cl, cr) = if flip { (0x02, 0x01) } else { (0x01, 0x02) };
    let level = |part, n: u8, charging| {
        (n <= 10).then_some(Level {
            part,
            pct: n * 10,
            charging,
        })
    };
    let levels: Vec<Level> = [
        level(Part::Left, left, charge & cl != 0),
        level(Part::Right, right, charge & cr != 0),
        level(Part::Case, case, charge & 0x04 != 0),
    ]
    .into_iter()
    .flatten()
    .collect();
    Some(Proximity {
        model,
        rssi,
        levels,
    })
}

/// Apple's product id from "Modalias: bluetooth:v004Cp2014d0E05".
fn apple_product(info: &str) -> Option<u16> {
    let m = field(info, "Modalias")?.to_ascii_lowercase();
    let rest = m.split("v004c").nth(1)?;
    let p = rest.strip_prefix('p')?.get(..4)?;
    u16::from_str_radix(p, 16).ok()
}

/// AirPods Max: one battery, no buds.
const AIRPODS_MAX: u16 = 0x200a;

fn looks_like_buds(name: &str) -> bool {
    let n = name.to_lowercase();
    [
        "buds", "airpods", "pods", "earbud", "ear bud", "in-ear", "beats fit",
        "beats studio buds", "powerbeats", "wf-", "elite", "liberty", "tws",
    ]
    .iter()
    .any(|w| n.contains(w))
        && !n.contains("airpods max")
}

/// What kind of device: BlueZ's Icon (from its class or appearance), then
/// its appearance, then its name.
fn kind_of(info: &str, name: &str, apple: Option<u16>) -> Kind {
    let icon = field(info, "Icon").unwrap_or_default();
    let appearance = field(info, "Appearance").and_then(number).unwrap_or(0);
    let lname = name.to_lowercase();
    // Bluetooth's "wearable audio" appearances: earbud, headset,
    // headphones, neck band
    match appearance {
        0x0941 => return Kind::Earbuds,
        0x0940 | 0x0942..=0x094f => {
            return if looks_like_buds(name) {
                Kind::Earbuds
            } else {
                Kind::Headphones
            }
        }
        0x00c0..=0x00ff => return Kind::Watch,
        _ => {}
    }
    match icon {
        "audio-headphones" | "audio-headset" => {
            if apple.is_some_and(|p| p != AIRPODS_MAX) || looks_like_buds(name) {
                Kind::Earbuds
            } else {
                Kind::Headphones
            }
        }
        "audio-card" | "audio-speakers" | "multimedia-player" => {
            if looks_like_buds(name) {
                Kind::Earbuds
            } else if lname.contains("headphone") || lname.contains("headset") {
                Kind::Headphones
            } else {
                Kind::Speaker
            }
        }
        "input-mouse" => Kind::Mouse,
        "input-keyboard" => Kind::Keyboard,
        "input-gaming" => Kind::Gamepad,
        "input-tablet" => Kind::Pen,
        "phone" | "modem" => Kind::Phone,
        "computer" => Kind::Computer,
        "video-display" | "camera-video" => Kind::Display,
        _ => {
            if looks_like_buds(name) {
                Kind::Earbuds
            } else if lname.contains("watch") || lname.contains("band ") {
                Kind::Watch
            } else if lname.contains("headphone") || lname.contains("headset") {
                Kind::Headphones
            } else if lname.contains("keyboard") {
                Kind::Keyboard
            } else if lname.contains("mouse") || lname.contains("trackpad") {
                Kind::Mouse
            } else if lname.contains("controller") || lname.contains("gamepad") {
                Kind::Gamepad
            } else if lname.contains("speaker") || lname.contains("soundbar") {
                Kind::Speaker
            } else {
                Kind::Other
            }
        }
    }
}

/// The devices BlueZ knows (after an 8 second scan, with `scan`): connected
/// first, then paired, then the ones with a name, then the rest; by name
/// within each.
pub fn list(scan: bool) -> Vec<BtDevice> {
    if scan {
        let _ = run(10, "bluetoothctl", &["--timeout", "8", "scan", "on"]);
    }
    let out = run(5, "bluetoothctl", &["devices"]).1;
    let mut devs = Vec::new();
    // AirPods messages from no device in particular, and the address each
    // came from
    let mut adverts: Vec<(String, Proximity)> = Vec::new();
    // which paired device is which Apple model
    let mut apple: Vec<(usize, u16)> = Vec::new();
    for l in out.lines() {
        let mut it = l.splitn(3, ' ');
        if it.next() != Some("Device") {
            continue;
        }
        let Some(mac) = it.next().map(str::to_string) else {
            continue;
        };
        let listed = it.next().unwrap_or("").trim().to_string();
        let info = run(3, "bluetoothctl", &["info", &mac]).1;
        let alias = field(&info, "Alias")
            .map(str::to_string)
            .filter(|a| !a.is_empty())
            .unwrap_or(listed);
        // (shown on one line: no line breaks or other control characters
        // from a device's name)
        let alias: String = alias.chars().filter(|c| !c.is_control()).collect();
        let is_address = alias.is_empty() || alias.replace('-', ":").eq_ignore_ascii_case(&mac);
        let name = if is_address { mac.clone() } else { alias };
        let paired = field(&info, "Paired") == Some("yes");
        let rssi = field(&info, "RSSI").and_then(number).unwrap_or(-100);

        let prox = manufacturer_data(&info)
            .into_iter()
            .filter(|(k, _)| *k == APPLE)
            .find_map(|(_, d)| proximity(&d, rssi));
        let product = apple_product(&info);
        if !paired && is_address {
            if let Some(p) = prox {
                adverts.push((mac, p));
                continue;
            }
        }
        let mut dev = BtDevice {
            paired,
            connected: field(&info, "Connected") == Some("yes"),
            named: !is_address,
            kind: kind_of(&info, &name, product),
            battery: battery_of(&info),
            parts: Vec::new(),
            name,
            mac,
        };
        // its own message (when BlueZ knows who sent it)
        if let Some(p) = prox {
            dev.parts = p.levels;
        }
        if let Some(model) = product.filter(|_| dev.paired) {
            apple.push((devs.len(), model));
        }
        devs.push(dev);
    }

    // AirPods / Beats: the closest matching message gives each bud
    let mut claimed = vec![false; adverts.len()];
    for (i, model) in apple {
        let dev: &mut BtDevice = &mut devs[i];
        if !dev.parts.is_empty() {
            continue;
        }
        let best = adverts
            .iter()
            .enumerate()
            .filter(|(_, (_, p))| p.model == model && p.rssi > -75)
            .max_by_key(|(_, (_, p))| p.rssi);
        if let Some((j, (_, p))) = best {
            claimed[j] = true;
            if model == AIRPODS_MAX {
                if dev.battery.is_none() {
                    dev.battery = p.levels.iter().map(|l| l.pct).max();
                }
            } else {
                dev.parts = p.levels.clone();
            }
        }
    }
    // the messages' own entries stay out of the list, unless nothing claimed
    // them (someone else's AirPods): those show as what they are
    for ((mac, p), _) in adverts.into_iter().zip(claimed).filter(|(_, c)| !c) {
        devs.push(BtDevice {
            name: mac.clone(),
            mac,
            paired: false,
            connected: false,
            named: false,
            kind: if p.model == AIRPODS_MAX {
                Kind::Headphones
            } else {
                Kind::Earbuds
            },
            battery: None,
            parts: Vec::new(),
        });
    }

    devs.sort_by(|a, b| {
        b.connected
            .cmp(&a.connected)
            .then(b.paired.cmp(&a.paired))
            .then(b.named.cmp(&a.named))
            .then(a.name.to_lowercase().cmp(&b.name.to_lowercase()))
    });
    devs
}

#[cfg(test)]
mod tests {
    use super::*;

    const INFO: &str = "Device 11:22:33:44:55:66 (random)
\tAlias: 11-22-33-44-55-66
\tPaired: no
\tConnected: no
\tRSSI: 0xffffffc8 (-56)
\tManufacturerData.Key: 0x004c (76)
\tManufacturerData.Value:
  07 19 01 14 20 2b 98 8f 01 00 05 9f 3e 55 2a 1c  ...... ....>U*.
  2d 11 22 33 44 55 66 77 88 99 aa                 -.\"3DUfw...
\tAdvertisingFlags:
  18                                               .
";

    #[test]
    fn reads_airpods_message() {
        let md = manufacturer_data(INFO);
        assert_eq!(md.len(), 1);
        assert_eq!(md[0].0, APPLE);
        assert_eq!(md[0].1.len(), 27);
        let rssi = field(INFO, "RSSI").and_then(number).unwrap();
        assert_eq!(rssi, -56);
        let p = proximity(&md[0].1, rssi).unwrap();
        assert_eq!(p.model, 0x2014);
        // status 0x2b: high nibble 2 has bit 0x02 -> not flipped
        // pods 0x98: left = low (8), right = high (9); case 0x8f: none
        assert_eq!(
            p.levels,
            vec![
                Level { part: Part::Left, pct: 80, charging: false },
                Level { part: Part::Right, pct: 90, charging: false },
            ]
        );
    }

    #[test]
    fn old_style_keys_and_battery() {
        let info = "\tName: Mouse\n\tBattery Percentage: 0x5a (90)\n\
                    \tManufacturerData Key: 0x0006\n\tManufacturerData Value:\n  01 02  ..\n";
        assert_eq!(field(info, "Battery Percentage").and_then(number), Some(90));
        assert_eq!(manufacturer_data(info), vec![(6, vec![1, 2])]);
    }

    #[test]
    fn kinds() {
        assert_eq!(kind_of("\tIcon: input-mouse\n", "MX", None), Kind::Mouse);
        assert_eq!(
            kind_of("\tIcon: audio-headset\n", "Galaxy Buds2 Pro", None),
            Kind::Earbuds
        );
        assert_eq!(
            kind_of("\tIcon: audio-headphones\n", "WH-1000XM4", None),
            Kind::Headphones
        );
        assert_eq!(
            kind_of("\tIcon: audio-headphones\n\tModalias: bluetooth:v004Cp2014d0E05\n", "Mine", apple_product("\tModalias: bluetooth:v004Cp2014d0E05\n")),
            Kind::Earbuds
        );
    }
}
