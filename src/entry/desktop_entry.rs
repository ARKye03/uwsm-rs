//! pyxdg-compatible desktop entry parser.

use std::path::{Path, PathBuf};

use crate::misc::py_strip;

type Group = (String, Vec<(String, String)>);

#[derive(Clone, Debug)]
pub struct DesktopEntry {
    filename: PathBuf,
    default_group: String,
    pub(crate) content: Vec<Group>,
    langs: Vec<String>,
}

#[derive(Debug, thiserror::Error)]
#[error("ParsingError in file '{file}', {msg}")]
pub struct ParseError {
    pub file: String,
    pub msg: String,
}

/// pyxdg `IniFile.getList`: split on unescaped `;`, else `|`, else `,`; one trailing empty item dropped.
#[must_use]
pub fn split_list(value: &str) -> Vec<&str> {
    let unescaped = |sep: u8| -> Vec<usize> {
        let b = value.as_bytes();
        (0..b.len())
            .filter(|&i| b[i] == sep && (i == 0 || b[i - 1] != b'\\'))
            .collect()
    };
    let cuts = b";|,"
        .iter()
        .copied()
        .map(unescaped)
        .find(|c| !c.is_empty())
        .unwrap_or_default();
    let mut out = Vec::with_capacity(cuts.len() + 1);
    let mut start = 0;
    for i in cuts {
        out.push(&value[start..i]);
        start = i + 1;
    }
    out.push(&value[start..]);
    if out.last() == Some(&"") {
        out.pop();
    }
    out
}

impl DesktopEntry {
    fn blank(filename: PathBuf, langs: &[String]) -> Self {
        Self {
            filename,
            default_group: "Desktop Entry".to_owned(),
            content: Vec::new(),
            langs: langs.to_vec(),
        }
    }

    /// `DesktopEntry(path)`: a missing path gives a blank entry, an unreadable file an empty one.
    ///
    /// # Errors
    /// pyxdg's `ParsingError` cases.
    pub fn load(path: &Path, langs: &[String]) -> Result<Self, ParseError> {
        let err = |msg: String| ParseError {
            file: path.display().to_string(),
            msg,
        };
        if !path.exists() {
            let ty = match path.extension().and_then(|e| e.to_str()) {
                Some("desktop") => "Application",
                Some("directory") => "Directory",
                _ => return Err(err("Unknown extension".to_owned())),
            };
            let mut e = Self::blank(path.to_owned(), langs);
            e.content.push((
                "Desktop Entry".to_owned(),
                vec![("Type".to_owned(), ty.to_owned())],
            ));
            return Ok(e);
        }
        if !path.is_file() {
            return Err(err("File not found".to_owned()));
        }
        let Ok(bytes) = std::fs::read(path) else {
            return Ok(Self::blank(PathBuf::new(), langs));
        };
        let text = String::from_utf8_lossy(&bytes)
            .replace("\r\n", "\n")
            .replace('\r', "\n");
        let mut content: Vec<Group> = Vec::new();
        let mut current: Option<usize> = None;
        for line in text.split('\n') {
            let line = py_strip(line);
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            if line.starts_with('[') {
                let name = line.trim_start_matches('[').trim_end_matches(']');
                let i = if let Some(i) = content.iter().position(|(g, _)| g == name) {
                    content[i].1.clear();
                    i
                } else {
                    content.push((name.to_owned(), Vec::new()));
                    content.len() - 1
                };
                current = Some(i);
                continue;
            }
            let (key, value) = line
                .split_once('=')
                .ok_or_else(|| err(format!("Invalid line: {line}")))?;
            let i = current.ok_or_else(|| err("Parsing error on key, group missing".to_owned()))?;
            let (key, value) = (py_strip(key), py_strip(value));
            let keys = &mut content[i].1;
            if let Some(kv) = keys.iter_mut().find(|(k, _)| k == key) {
                value.clone_into(&mut kv.1);
            } else {
                keys.push((key.to_owned(), value.to_owned()));
            }
        }
        let default_group = ["Desktop Entry", "KDE Desktop Entry"]
            .into_iter()
            .find(|h| content.iter().any(|(g, _)| g == h))
            .ok_or_else(|| err("[Desktop Entry]-Header missing".to_owned()))?;
        Ok(Self {
            filename: path.to_owned(),
            default_group: default_group.to_owned(),
            content,
            langs: langs.to_vec(),
        })
    }

    fn group(&self, group: &str) -> Option<&[(String, String)]> {
        self.content
            .iter()
            .find(|(g, _)| g == group)
            .map(|(_, k)| k.as_slice())
    }

    fn raw(&self, group: &str, key: &str) -> Option<&str> {
        self.group(group)?
            .iter()
            .find(|(k, _)| k == key)
            .map(|(_, v)| v.as_str())
    }

    #[must_use]
    pub fn filename(&self) -> &Path {
        &self.filename
    }
    #[must_use]
    pub fn default_group(&self) -> &str {
        &self.default_group
    }
    pub fn groups(&self) -> impl Iterator<Item = &str> {
        self.content.iter().map(|(g, _)| g.as_str())
    }
    #[must_use]
    pub fn has_group(&self, group: &str) -> bool {
        self.group(group).is_some()
    }
    #[must_use]
    pub fn has_key(&self, key: &str) -> bool {
        self.raw(&self.default_group, key).is_some()
    }
    /// Default group, raw value, `""` if missing.
    #[must_use]
    pub fn get(&self, key: &str) -> &str {
        self.value(&self.default_group, key, false)
    }
    #[must_use]
    pub fn get_list(&self, key: &str) -> Vec<&str> {
        split_list(self.get(key))
    }
    /// `IniFile.get(key, group, locale)`.
    #[must_use]
    pub fn value(&self, group: &str, key: &str, locale: bool) -> &str {
        let Some(base) = self.raw(group, key) else {
            return "";
        };
        if locale {
            for lang in &self.langs {
                if let Some(v) = self.raw(group, &format!("{key}[{lang}]")) {
                    return v;
                }
            }
        }
        base
    }
    fn localized(&self, key: &str) -> &str {
        self.value(&self.default_group, key, true)
    }
    #[must_use]
    pub fn name(&self) -> &str {
        self.localized("Name")
    }
    #[must_use]
    pub fn generic_name(&self) -> &str {
        self.localized("GenericName")
    }
    #[must_use]
    pub fn comment(&self) -> &str {
        self.localized("Comment")
    }
    #[must_use]
    pub fn icon(&self) -> &str {
        self.localized("Icon")
    }
    #[must_use]
    pub fn exec(&self) -> &str {
        self.get("Exec")
    }
    #[must_use]
    pub fn path(&self) -> &str {
        self.get("Path")
    }
    #[must_use]
    pub fn hidden(&self) -> bool {
        matches!(self.get("Hidden"), "true" | "True")
    }
    #[must_use]
    pub fn terminal(&self) -> bool {
        matches!(self.get("Terminal"), "true" | "True")
    }
    #[must_use]
    pub fn actions(&self) -> Vec<&str> {
        self.get_list("Actions")
    }
    #[must_use]
    pub fn categories(&self) -> Vec<&str> {
        self.get_list("Categories")
    }
    #[must_use]
    pub fn only_show_in(&self) -> Vec<&str> {
        self.get_list("OnlyShowIn")
    }
    #[must_use]
    pub fn not_show_in(&self) -> Vec<&str> {
        self.get_list("NotShowIn")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::entry::testutil::{build_tree, fixture};
    use serde_json::Value;

    fn strs(v: &Value) -> Vec<String> {
        v.as_array()
            .unwrap()
            .iter()
            .map(|s| s.as_str().unwrap().to_owned())
            .collect()
    }

    #[test]
    fn parse_fixtures_match() {
        let f = fixture();
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        build_tree(root, &f["corpus"]);
        let rs = root.to_str().unwrap();
        for case in f["parse"].as_array().unwrap() {
            let langs = strs(&case["langs"]);
            let path = root.join(case["file"].as_str().unwrap());
            let want = &case["result"];
            match DesktopEntry::load(&path, &langs) {
                Err(e) => assert_eq!(
                    Some(e.to_string().replace(rs, "$ROOT").as_str()),
                    want["error"].as_str(),
                    "{case}"
                ),
                Ok(e) => {
                    assert!(
                        want.get("error").is_none(),
                        "{case}: parsed but python errored"
                    );
                    let groups: Vec<Value> = e
                        .content
                        .iter()
                        .map(|(g, keys)| {
                            serde_json::json!([
                                g,
                                keys.iter()
                                    .map(|(k, v)| serde_json::json!([k, v]))
                                    .collect::<Vec<_>>()
                            ])
                        })
                        .collect();
                    let got = serde_json::json!({
                        "filename": e.filename().to_str().unwrap().replace(rs, "$ROOT"),
                        "default_group": e.default_group(),
                        "groups": groups,
                        "get": {
                            "name": e.name(), "generic_name": e.generic_name(), "comment": e.comment(),
                            "icon": e.icon(), "exec": e.exec(), "path": e.path(), "hidden": e.hidden(),
                            "terminal": e.terminal(), "actions": e.actions(), "categories": e.categories(),
                            "only_show_in": e.only_show_in(), "not_show_in": e.not_show_in(),
                        },
                    });
                    assert_eq!(&got, want, "{}", case["file"]);
                }
            }
        }
    }

    #[test]
    fn split_list_fixtures_match() {
        for row in fixture()["split_list"].as_array().unwrap() {
            assert_eq!(split_list(row[0].as_str().unwrap()), strs(&row[1]), "{row}");
        }
    }

    #[test]
    fn missing_desktop_path_loads_blank_application() {
        let e = DesktopEntry::load(Path::new("/nonexistent/x.desktop"), &[]).unwrap();
        assert_eq!(
            e.content,
            vec![(
                "Desktop Entry".to_owned(),
                vec![("Type".to_owned(), "Application".to_owned())]
            )]
        );
    }

    #[test]
    fn missing_path_with_other_extension_errors() {
        let e = DesktopEntry::load(Path::new("/nonexistent/x.txt"), &[]).unwrap_err();
        assert_eq!(e.msg, "Unknown extension");
    }
}
