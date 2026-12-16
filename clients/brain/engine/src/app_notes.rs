//! The user's notes for one app (`freefall/app_notes.py`). Read only: the
//! apps and the Python CLI write the file.

use std::path::Path;

use freefall_pycompat::text::{is_printable, len, lower, strip};
use serde_json::{Map, Value};

const MAX_APPS: usize = 10;
const MAX_LINES: usize = 5;
const MAX_CHARS: usize = 200;
const MAX_APP_NAME: usize = 256;

/// Case, spaces and a trailing .app or .exe do not matter.
fn app_key(name: &str) -> String {
    let key = lower(strip(name));
    let key = key.strip_suffix(".app").unwrap_or(&key);
    strip(key.strip_suffix(".exe").unwrap_or(key)).to_string()
}

fn line(v: &str, max: usize) -> Option<&str> {
    let v = strip(v);
    (!v.is_empty() && len(v) <= max && is_printable(v)).then_some(v)
}

/// The notes for `app`; None when there are none or the file is broken.
pub fn for_app(data_dir: &str, app: Option<&str>) -> Option<(String, Vec<String>)> {
    let key = app_key(app?);
    let raw = std::fs::read_to_string(Path::new(data_dir).join("app-notes.json")).ok()?;
    let raw: Map<String, Value> = serde_json::from_str(&raw).ok()?;
    if key.is_empty() || raw.get("version").is_some_and(|v| v.as_i64() != Some(1)) {
        return None;
    }
    raw.get("apps")?
        .as_object()?
        .iter()
        .filter_map(|(name, lines)| {
            let name = line(name, MAX_APP_NAME).filter(|n| !app_key(n).is_empty())?;
            let lines = lines.as_array()?.iter();
            let kept: Vec<String> = lines
                .filter_map(|l| line(l.as_str()?, MAX_CHARS).map(str::to_string))
                .take(MAX_LINES)
                .collect();
            (!kept.is_empty()).then(|| (name.to_string(), kept))
        })
        .take(MAX_APPS)
        .find(|(name, _)| app_key(name) == key)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_for_the_named_app() {
        let dir = std::env::temp_dir().join(format!("freefall-notes-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let text = r#"{"version": 1, "apps": {"Mail": ["Sign as Sam", "two\nlines", "  "], "Bad": 3}}"#;
        std::fs::write(dir.join("app-notes.json"), text).unwrap();
        let d = dir.to_str().unwrap();
        assert_eq!(
            for_app(d, Some(" mail.app")),
            Some(("Mail".into(), vec!["Sign as Sam".into()]))
        );
        for other in [Some("Mailspring"), Some("Bad"), Some(""), None] {
            assert_eq!(for_app(d, other), None);
        }
        std::fs::remove_dir_all(dir).unwrap();
    }
}
