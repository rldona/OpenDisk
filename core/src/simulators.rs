//! Names and dates of iOS simulators, read from their `device.plist`, so the
//! user sees "iPhone 17 (iOS 27.0)" instead of a UDID.

use std::path::Path;

/// The rule whose items are simulator device folders.
pub const RULE_ID: &str = "simulator-devices";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Device {
    pub name: String,
    /// `com.apple.CoreSimulator.SimRuntime.iOS-27-0`
    pub runtime: String,
    pub booted: bool,
    /// Seconds since the epoch.
    pub last_booted: Option<u64>,
}

impl Device {
    pub fn label(&self) -> String {
        let runtime = self.runtime.rsplit('.').next().unwrap_or_default();
        match runtime.split_once('-') {
            Some((os, version)) => format!("{} ({os} {})", self.name, version.replace('-', ".")),
            None => self.name.clone(),
        }
    }
}

/// Reads a simulator folder. `None` if it is not one (or not on macOS).
pub fn device(dir: &Path) -> Option<Device> {
    let plist = dir.join("device.plist");
    if !cfg!(target_os = "macos") || !plist.is_file() {
        return None;
    }
    // The file is a binary plist; plutil ships with macOS.
    let out = std::process::Command::new("/usr/bin/plutil")
        .args(["-convert", "xml1", "-o", "-", "--"])
        .arg(&plist)
        .output()
        .ok()?;
    out.status
        .success()
        .then(|| parse(&String::from_utf8_lossy(&out.stdout)))
        .flatten()
}

fn parse(xml: &str) -> Option<Device> {
    // Value of a scalar key in a flat plist: `<key>k</key> <type>value</type>`.
    let get = |key: &str| {
        let after = xml.split_once(&format!("<key>{key}</key>"))?.1;
        let value = after.split_once('>')?.1.split_once("</")?.0;
        Some(value.replace("&lt;", "<").replace("&gt;", ">").replace("&amp;", "&"))
    };
    Some(Device {
        name: get("name")?,
        runtime: get("runtime").unwrap_or_default(),
        // 1 is shut down. Anything else is booting, booted or shutting down.
        booted: get("state").is_some_and(|s| s != "1"),
        last_booted: get("lastUsedAt")
            .or_else(|| get("lastBootedAt"))
            .and_then(|d| epoch(&d)),
    })
}

/// `2026-12-22T21:20:03Z` to seconds since the epoch.
fn epoch(date: &str) -> Option<u64> {
    let n: Vec<i64> = date
        .trim_end_matches('Z')
        .split(['-', 'T', ':'])
        .map(|p| p.parse().ok())
        .collect::<Option<_>>()?;
    let [y, m, d, hh, mm, ss] = n[..] else { return None };
    // Days from civil (Howard Hinnant's algorithm).
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let doy = (153 * ((m + 9) % 12) + 2) / 5 + d - 1;
    let days = era * 146_097 + yoe * 365 + yoe / 4 - yoe / 100 + doy - 719_468;
    u64::try_from(days * 86_400 + hh * 3600 + mm * 60 + ss).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_a_device() {
        let d = parse(
            "<dict><key>lastUsedAt</key>\n<date>2026-12-22T21:20:03Z</date>\n<key>name</key>\n\
             <string>iPad Air 11-inch (M4)</string><key>runtime</key>\
             <string>com.apple.CoreSimulator.SimRuntime.iOS-27-0</string>\
             <key>state</key><integer>3</integer></dict>",
        )
        .unwrap();
        assert_eq!(d.label(), "iPad Air 11-inch (M4) (iOS 27.0)");
        assert!(d.booted);
        assert_eq!(d.last_booted, Some(1_797_974_403));
        assert_eq!(epoch("1970-01-01T00:00:00Z"), Some(0));
        assert_eq!(epoch("2000-02-29T12:00:00Z"), Some(951_825_600));
        assert_eq!(epoch("nonsense"), None);
    }
}
