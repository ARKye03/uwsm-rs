//! Error-level port of pyxdg's `DesktopEntry.validate()`. Warnings are not computed (D-018).

use super::desktop_entry::{DesktopEntry, split_list};
use crate::misc::py_strip;

const MAIN_CATEGORIES: [&str; 13] = [
    "AudioVideo",
    "Audio",
    "Video",
    "Development",
    "Education",
    "Game",
    "Graphics",
    "Network",
    "Office",
    "Science",
    "Settings",
    "System",
    "Utility",
];

const ADDITIONAL_CATEGORIES: &[&str] = &[
    "Building",
    "Debugger",
    "IDE",
    "GUIDesigner",
    "Profiling",
    "RevisionControl",
    "Translation",
    "Calendar",
    "ContactManagement",
    "Database",
    "Dictionary",
    "Chart",
    "Email",
    "Finance",
    "FlowChart",
    "PDA",
    "ProjectManagement",
    "Presentation",
    "Spreadsheet",
    "WordProcessor",
    "2DGraphics",
    "VectorGraphics",
    "RasterGraphics",
    "3DGraphics",
    "Scanning",
    "OCR",
    "Photography",
    "Publishing",
    "Viewer",
    "TextTools",
    "DesktopSettings",
    "HardwareSettings",
    "Printing",
    "PackageManager",
    "Dialup",
    "InstantMessaging",
    "Chat",
    "IRCClient",
    "Feed",
    "FileTransfer",
    "HamRadio",
    "News",
    "P2P",
    "RemoteAccess",
    "Telephony",
    "TelephonyTools",
    "VideoConference",
    "WebBrowser",
    "WebDevelopment",
    "Midi",
    "Mixer",
    "Sequencer",
    "Tuner",
    "TV",
    "AudioVideoEditing",
    "Player",
    "Recorder",
    "DiscBurning",
    "ActionGame",
    "AdventureGame",
    "ArcadeGame",
    "BoardGame",
    "BlocksGame",
    "CardGame",
    "KidsGame",
    "LogicGame",
    "RolePlaying",
    "Shooter",
    "Simulation",
    "SportsGame",
    "StrategyGame",
    "Art",
    "Construction",
    "Music",
    "Languages",
    "ArtificialIntelligence",
    "Astronomy",
    "Biology",
    "Chemistry",
    "ComputerScience",
    "DataVisualization",
    "Economy",
    "Electricity",
    "Geography",
    "Geology",
    "Geoscience",
    "History",
    "Humanities",
    "ImageProcessing",
    "Literature",
    "Maps",
    "Math",
    "NumericalAnalysis",
    "MedicalSoftware",
    "Physics",
    "Robotics",
    "Spirituality",
    "Sports",
    "ParallelComputing",
    "Amusement",
    "Archiving",
    "Compression",
    "Electronics",
    "Emulator",
    "Engineering",
    "FileTools",
    "FileManager",
    "TerminalEmulator",
    "Filesystem",
    "Monitor",
    "Security",
    "Accessibility",
    "Calculator",
    "Clock",
    "TextEditor",
    "Documentation",
    "Adult",
    "Core",
    "KDE",
    "GNOME",
    "XFCE",
    "GTK",
    "Qt",
    "Motif",
    "Java",
    "ConsoleOnly",
];

const SHOW_IN: [&str; 10] = [
    "GNOME", "KDE", "LXDE", "MATE", "Razor", "ROX", "TDE", "Unity", "XFCE", "Old",
];

#[derive(Clone, Copy)]
enum Check {
    String,
    Boolean,
    Numeric,
}

/// Python `float(s)` succeeds.
// shortcut: non-ASCII digits rejected, extend if a real entry uses them.
pub(crate) fn py_float_ok(s: &str) -> bool {
    let s = py_strip(s);
    let b = s.as_bytes();
    let underscores_ok = b.iter().enumerate().all(|(i, &c)| {
        c != b'_'
            || (i > 0 && b[i - 1].is_ascii_digit() && b.get(i + 1).is_some_and(u8::is_ascii_digit))
    });
    underscores_ok && s.replace('_', "").parse::<f64>().is_ok()
}

/// `key` is `base` plus an optional pyxdg locale suffix (`xdg.Locale.regex`).
fn locale_key(key: &str, base: &str) -> bool {
    let Some(rest) = key.strip_prefix(base) else {
        return false;
    };
    if rest.is_empty() {
        return true;
    }
    let Some(inner) = rest.strip_prefix('[').and_then(|r| r.strip_suffix(']')) else {
        return false;
    };
    let take =
        |s: &str, f: fn(char) -> bool| -> usize { s.find(|c: char| !f(c)).unwrap_or(s.len()) };
    let alpha = |c: char| c.is_ascii_alphabetic();
    let n = take(inner, alpha);
    if n == 0 {
        return false;
    }
    let mut s = &inner[n..];
    for (sep, f) in [
        ('_', alpha as fn(char) -> bool),
        ('.', |c: char| c.is_ascii_alphanumeric() || c == '-'),
        ('@', alpha),
    ] {
        if let Some(r) = s.strip_prefix(sep) {
            let n = take(r, f);
            if n == 0 {
                return false;
            }
            s = &r[n..];
        }
    }
    s.is_empty()
}

impl DesktopEntry {
    /// pyxdg's `self.errors` after `validate()`, in order.
    #[must_use]
    pub fn validate(&self) -> Vec<String> {
        let mut errors = Vec::new();
        let main = self.content.iter().find(|(g, _)| g == self.default_group());
        let has = |k: &str| main.is_some_and(|(_, keys)| keys.iter().any(|(key, _)| key == k));
        if !has("Type") {
            errors.push("Key 'Type' is missing".to_owned());
        }
        if !has("Name") {
            errors.push("Key 'Name' is missing".to_owned());
        }
        for (group, keys) in &self.content {
            let action = group.strip_prefix("Desktop Action ").is_some_and(|a| {
                !a.is_empty() && a.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')
            });
            if group == self.default_group()
                || action
                || (group.starts_with("X-") && group.is_ascii())
            {
                let k = |n: &str| keys.iter().any(|(key, _)| key == n);
                if k("OnlyShowIn") && k("NotShowIn") {
                    errors.push(
                        "Group may either have OnlyShowIn or NotShowIn, but not both".to_owned(),
                    );
                }
            } else {
                errors.push(format!("Invalid Group name: {group}"));
            }
            for (key, value) in keys {
                self.check_key(key, value, &mut errors);
            }
        }
        errors
    }

    #[expect(clippy::too_many_lines, reason = "one arm per pyxdg checkKey branch")]
    fn check_key(&self, key: &str, value: &str, errors: &mut Vec<String>) {
        let check = |errors: &mut Vec<String>, kind: Check, list: bool| {
            let values = if list { split_list(value) } else { vec![value] };
            for v in values {
                let (bad, name) = match kind {
                    Check::String => (!v.is_ascii(), "string"),
                    Check::Boolean => (!matches!(v, "true" | "false" | "0" | "1"), "boolean"),
                    Check::Numeric => (!py_float_ok(v), "numeric"),
                };
                if bad {
                    errors.push(format!("'{v}' is not a valid {name}"));
                }
            }
        };
        let ty = |errors: &mut Vec<String>, t: &str| {
            if self.get("Type") != t {
                errors.push(format!("Key '{key}' only allowed in Type={t}"));
            }
        };
        let localized = |base: &str| locale_key(key, base);
        match key {
            "Type" => {
                if !matches!(
                    value,
                    "Application"
                        | "Link"
                        | "Directory"
                        | "ServiceType"
                        | "Service"
                        | "FSDevice"
                        | "MimeType"
                ) {
                    errors.push(format!(
                        "Value of key 'Type' must be Application, Link or Directory, but is '{value}'"
                    ));
                }
            }
            "Version" | "DocPath" | "Encoding" | "TerminalOptions" | "DefaultApp"
            | "BinaryPattern" | "MapNotify" | "SwallowExec" => check(errors, Check::String, false),
            "NoDisplay" | "Hidden" => check(errors, Check::Boolean, false),
            "OnlyShowIn" | "NotShowIn" => {
                check(errors, Check::String, true);
                for item in split_list(value) {
                    if !SHOW_IN.contains(&item) && !item.starts_with("X-") {
                        errors.push(format!("'{item}' is not a registered OnlyShowIn value"));
                    }
                }
            }
            "TryExec" | "Exec" | "Path" => {
                check(errors, Check::String, false);
                ty(errors, "Application");
            }
            "Terminal" | "StartupNotify" => {
                check(errors, Check::Boolean, false);
                ty(errors, "Application");
            }
            "Actions" | "MimeType" => {
                check(errors, Check::String, true);
                ty(errors, "Application");
            }
            "Categories" => {
                check(errors, Check::String, false);
                ty(errors, "Application");
                let items = split_list(value);
                if !items.iter().any(|i| MAIN_CATEGORIES.contains(i)) {
                    errors.push("Missing main category".to_owned());
                }
                for item in items {
                    if !MAIN_CATEGORIES.contains(&item)
                        && !ADDITIONAL_CATEGORIES.contains(&item)
                        && !item.starts_with("X-")
                    {
                        errors.push(format!("'{item}' is not a registered Category"));
                    }
                }
            }
            "StartupWMClass" => ty(errors, "Application"),
            "URL" => {
                check(errors, Check::String, false);
                ty(errors, "URL");
            }
            "ServiceTypes" | "Protocols" | "Extensions" | "SortOrder" => {
                check(errors, Check::String, true);
            }
            "InitialPreference" => check(errors, Check::Numeric, false),
            "Dev" | "FSType" | "MountPoint" => {
                check(errors, Check::String, false);
                ty(errors, "FSDevice");
            }
            "ReadOnly" => {
                check(errors, Check::Boolean, false);
                ty(errors, "FSDevice");
            }
            // FilePattern: regex syntax not validated (D-011)
            "FilePattern" => {}
            _ if localized("Name")
                || localized("GenericName")
                || localized("Comment")
                || localized("SwallowTitle") => {}
            _ if localized("Icon") || localized("MiniIcon") => check(errors, Check::String, false),
            _ if localized("Keywords") => ty(errors, "Application"),
            _ if localized("UnmountIcon") => {
                check(errors, Check::String, false);
                ty(errors, "FSDevice");
            }
            _ if key
                .strip_prefix("X-")
                .and_then(|r| r.chars().next())
                .is_some_and(|c| c.is_ascii_alphanumeric() || c == '-') => {}
            _ => errors.push(format!("Invalid key: {key}")),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::entry::testutil::{build_tree, fixture};

    #[test]
    fn validate_fixtures_match() {
        let f = fixture();
        let dir = tempfile::tempdir().unwrap();
        build_tree(dir.path(), &f["corpus"]);
        for case in f["validate"].as_array().unwrap() {
            let e =
                DesktopEntry::load(&dir.path().join(case["file"].as_str().unwrap()), &[]).unwrap();
            let want: Vec<&str> = case["errors"]
                .as_array()
                .unwrap()
                .iter()
                .map(|v| v.as_str().unwrap())
                .collect();
            assert_eq!(e.validate(), want, "{}", case["file"]);
        }
    }

    #[test]
    fn python_float_accepts_underscores_and_inf() {
        for s in ["1_0", " 1.5 ", "inf", "-Infinity", "nan", "1e3"] {
            assert!(py_float_ok(s), "{s}");
        }
        for s in ["abc", "1__0", "_1", ""] {
            assert!(!py_float_ok(s), "{s}");
        }
    }
}
