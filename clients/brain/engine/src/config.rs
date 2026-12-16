//! Settings from the same files and variables as the Python brain
//! (`freefall/config.py`): defaults, `~/.config/freefall/config.toml`,
//! `./freefall.toml`, `FREEFALL_*`, then the command line. Keys are never in a
//! file: a file only names the variable that holds one.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use freefall_pycompat::text::repr;
use toml::{Table, Value};

use crate::redact;
use crate::url;

pub const DEFAULT_KEY_ENVS: &[(&str, &[&str])] = &[
    ("openai", &["OPENAI_API_KEY"]),
    ("anthropic", &["ANTHROPIC_API_KEY", "CLAUDE_API_KEY"]),
    ("gemini", &["GEMINI_API_KEY", "GOOGLE_API_KEY"]),
    ("openrouter", &["OPENROUTER_API_KEY"]),
    ("deepseek", &["DEEPSEEK_API_KEY"]),
    ("vercel", &["AI_GATEWAY_API_KEY"]),
    ("openai-compatible", &["OPENAI_COMPATIBLE_API_KEY"]),
];

const DEFAULT_BASE_URLS: &[(&str, &str)] = &[
    ("openai", "https://api.openai.com/v1"),
    ("anthropic", "https://api.anthropic.com/v1"),
    ("gemini", "https://generativelanguage.googleapis.com/v1beta"),
    ("openrouter", "https://openrouter.ai/api/v1"),
    ("deepseek", "https://api.deepseek.com"),
    ("vercel", "https://ai-gateway.vercel.sh/v1"),
    ("ollama", "http://localhost:11434/v1"),
    ("lmstudio", "http://localhost:1234/v1"),
    ("vllm", "http://localhost:8000/v1"),
    ("openai-compatible", "http://localhost:8000/v1"),
];

/// Settings `./freefall.toml` may not change: it can ride along with a
/// cloned repository.
const CWD_UNTRUSTED: &[&str] = &[
    "base_urls",
    "keys",
    "key_envs",
    "provider",
    "decider",
    "allowed_providers",
    "allowed_deciders",
    "risk_check",
    "risk_threshold",
    "risk_timeout_s",
    "risk_fast_path",
    "confirmations",
    "drive_allowed",
    "data_dir",
    "app_notes",
    "reasoning_effort",
];

/// One setting's type: how a file and a variable write it.
trait Setting: Sized {
    const WHAT: &'static str;
    fn from_toml(v: &Value) -> Option<Self>;
    fn from_env(raw: &str) -> Option<Self>;
}

impl Setting for bool {
    const WHAT: &'static str = "a boolean";
    fn from_toml(v: &Value) -> Option<bool> {
        v.as_bool()
    }
    fn from_env(raw: &str) -> Option<bool> {
        Some(["1", "true", "yes", "on"].contains(&raw.to_lowercase().as_str()))
    }
}

impl Setting for i64 {
    const WHAT: &'static str = "an integer";
    fn from_toml(v: &Value) -> Option<i64> {
        v.as_integer()
    }
    fn from_env(raw: &str) -> Option<i64> {
        raw.trim().parse().ok()
    }
}

impl Setting for f64 {
    const WHAT: &'static str = "a number";
    fn from_toml(v: &Value) -> Option<f64> {
        v.as_float()
            .or_else(|| v.as_integer().map(|i| i as f64))
            .filter(|v| v.is_finite())
    }
    fn from_env(raw: &str) -> Option<f64> {
        raw.trim().parse().ok().filter(|v: &f64| v.is_finite())
    }
}

impl Setting for String {
    const WHAT: &'static str = "a string";
    fn from_toml(v: &Value) -> Option<String> {
        v.as_str().map(str::to_string)
    }
    fn from_env(raw: &str) -> Option<String> {
        Some(raw.to_string())
    }
}

impl Setting for Vec<String> {
    const WHAT: &'static str = "a list of strings";
    fn from_toml(v: &Value) -> Option<Vec<String>> {
        v.as_array()?.iter().map(|i| i.as_str().map(str::to_string)).collect()
    }
    fn from_env(raw: &str) -> Option<Vec<String>> {
        Some(raw.split(',').filter(|p| !p.is_empty()).map(str::to_string).collect())
    }
}

fn shown(v: &Value) -> String {
    match v {
        Value::String(s) => repr(s),
        Value::Integer(i) => i.to_string(),
        Value::Float(f) => f.to_string(),
        Value::Boolean(b) => b.to_string(),
        other => format!("a {}", other.type_str()),
    }
}

macro_rules! settings {
    ($($(#[$doc:meta])* $name:ident: $ty:ty = $default:expr;)*) => {
        #[derive(Clone)]
        pub struct Config {
            $($(#[$doc])* pub $name: $ty,)*
            /// Ollama models that may think before they answer.
            pub ollama_think: Think,
            pub key_envs: BTreeMap<String, Vec<String>>,
            pub base_urls: BTreeMap<String, String>,
            /// Keys a host app hands over (the phone's own secure storage).
            pub host_keys: BTreeMap<String, String>,
        }

        impl Default for Config {
            fn default() -> Config {
                Config {
                    $($name: $default,)*
                    ollama_think: Think::Off,
                    key_envs: DEFAULT_KEY_ENVS.iter()
                        .map(|(k, v)| (k.to_string(), v.iter().map(|n| n.to_string()).collect())).collect(),
                    base_urls: DEFAULT_BASE_URLS.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect(),
                    host_keys: BTreeMap::new(),
                }
            }
        }

        impl Config {
            /// Set one plain setting. Names this brain does not have are
            /// ignored, as the Python brain does.
            fn set(&mut self, key: &str, v: &Value) -> Result<(), String> {
                match key {
                    $(stringify!($name) => self.$name = <$ty>::from_toml(v).ok_or_else(||
                        format!("config {} must be {}, got {}", repr(key), <$ty>::WHAT, shown(v)))?,)*
                    _ => {}
                }
                Ok(())
            }

            fn read_env(&mut self) -> Result<(), String> {
                $(
                    let env = format!("FREEFALL_{}", stringify!($name).to_uppercase());
                    if let Ok(raw) = std::env::var(&env) {
                        self.$name = <$ty>::from_env(&raw)
                            .ok_or_else(|| format!("{env} must be {}, got {}", <$ty>::WHAT, repr(&raw)))?;
                    }
                )*
                Ok(())
            }
        }
    };
}

settings! {
    provider: String = "openrouter:google/gemini-3.1-flash-lite".into();
    decider: String = "openai:gpt-6-luna".into();
    /// 0: the mode's default (10 in Drive, 6 otherwise).
    max_turns: i64 = 0;
    max_seconds: f64 = 120.0;
    max_tokens: i64 = 600;
    frames_per_turn: i64 = 1;
    ring_size: i64 = 8;
    app_response_timeout_s: f64 = 1.5;
    /// auto (per provider), pixels or norm1000.
    coordinate_space: String = "auto".into();
    risk_threshold: f64 = 0.6;
    risk_timeout_s: f64 = 2.5;
    /// "mutating" or "off".
    risk_check: String = "mutating".into();
    risk_fast_path: bool = true;
    confirmations: bool = true;
    allowed_providers: Vec<String> = vec![];
    allowed_deciders: Vec<String> = vec![];
    /// Drive mode for clients other than the app that started this brain.
    drive_allowed: bool = false;
    /// The user's language as an ISO 639-1 code; "" = detect.
    stt_language: String = String::new();
    reasoning_effort: String = String::new();
    data_dir: String = home().join(".freefall").to_string_lossy().into_owned();
    app_notes: bool = true;
}

#[derive(Debug, Clone, PartialEq)]
pub enum Think {
    Off,
    On,
    Models(Vec<String>),
}

pub fn home() -> PathBuf {
    let var = if cfg!(windows) { "USERPROFILE" } else { "HOME" };
    std::env::var_os(var).map_or_else(|| PathBuf::from("."), PathBuf::from)
}

/// A provider URL that would leak keys or screenshots is refused. The error
/// never repeats the URL, which may hold a credential.
fn check_base_url(vendor: &str, raw: &str) -> Result<(), String> {
    let v = repr(vendor);
    if raw.contains('@') && url::split(raw).is_none_or(|u| u.credentials) {
        return Err(format!("base URL for {v} must not contain credentials"));
    }
    let Some(u) = url::split(raw) else {
        return Err(format!("base URL for {v} is not a valid URL"));
    };
    if !["http", "https"].contains(&u.scheme.as_str()) || u.host.is_empty() {
        return Err(format!("base URL for {v} must be an http:// or https:// URL"));
    }
    let cleartext_ok = std::env::var("FREEFALL_ALLOW_CLEARTEXT_BASE_URL").is_ok_and(|x| x == "1");
    if u.scheme == "http" && !url::is_loopback(&u.host) && !cleartext_ok {
        return Err(format!(
            "base URL for {v} uses cleartext http:// to {}, which would send keys and screenshots \
             unencrypted; use https://, an SSH tunnel to a local port, or set FREEFALL_ALLOW_CLEARTEXT_BASE_URL=1",
            repr(&u.host)
        ));
    }
    Ok(())
}

fn strings(key: &str, v: &Value) -> Result<Vec<(String, String)>, String> {
    let rows = v.as_table().and_then(|t| {
        t.iter()
            .map(|(k, v)| Some((k.clone(), v.as_str()?.to_string())))
            .collect::<Option<Vec<_>>>()
    });
    rows.ok_or_else(|| format!("config {} must be a table of strings", repr(key)))
}

impl Config {
    pub fn api_key(&self, vendor: &str) -> Option<String> {
        if let Some(k) = self.host_keys.get(vendor).filter(|k| !k.is_empty()) {
            return Some(k.clone());
        }
        let names = self.key_envs.get(vendor)?;
        names
            .iter()
            .find_map(|n| std::env::var(n).ok().filter(|v| !v.is_empty()))
    }

    pub fn base_url(&self, vendor: &str) -> Result<String, String> {
        let env = format!("FREEFALL_{}_BASE_URL", vendor.to_uppercase().replace('-', "_"));
        let set = std::env::var(env).ok().filter(|v| !v.is_empty());
        let url = set.or_else(|| self.base_urls.get(vendor).cloned()).unwrap_or_default();
        let url = url.trim_end_matches('/').to_string();
        if url.is_empty() {
            return Err(format!("no base URL for {vendor}"));
        }
        check_base_url(vendor, &url)?;
        Ok(url)
    }

    pub fn set_key_env(&mut self, vendor: &str, name: &str) {
        if let Ok(v) = std::env::var(name) {
            redact::remember(&v); // scrubbed from provider errors
        }
        let names = self.key_envs.entry(vendor.to_string()).or_default();
        names.retain(|n| n != name);
        names.insert(0, name.to_string());
    }

    /// The turn limit for a run in `mode`.
    pub fn turns_for(&self, mode: &str) -> u32 {
        match (self.max_turns, mode) {
            (n @ 1.., _) => n as u32,
            (_, "drive") => 10,
            _ => 6,
        }
    }

    pub fn apply(&mut self, data: &Table) -> Result<(), String> {
        for (key, v) in data {
            match key.replace('-', "_").as_str() {
                "keys" => {
                    for (vendor, env) in strings(key, v)? {
                        self.set_key_env(&vendor, &env);
                    }
                }
                "base_urls" => self.base_urls.extend(strings(key, v)?),
                "ollama" => {
                    let think = v.as_table().and_then(|t| match t.get("think") {
                        None | Some(Value::Boolean(false)) => Some(Think::Off),
                        Some(Value::Boolean(true)) => Some(Think::On),
                        Some(v) => Vec::from_toml(v).map(Think::Models),
                    });
                    self.ollama_think =
                        think.ok_or("config 'ollama.think' must be true, false or a list of model names")?;
                }
                k => self.set(k, v)?,
            }
        }
        Ok(())
    }

    /// `path`: an explicit `--config`, fully trusted.
    pub fn load(path: Option<&Path>, overrides: &Table) -> Result<Config, String> {
        let mut cfg = Config::default();
        let user = home().join(".config").join("freefall").join("config.toml");
        let files = match path {
            Some(p) => vec![(p.to_path_buf(), true)],
            None => vec![(user, true), (PathBuf::from("freefall.toml"), false)],
        };
        for (p, trusted) in files {
            if path.is_none() && !p.is_file() {
                continue;
            }
            let why = |e: String| format!("cannot read config {}: {e}", p.display());
            let text = std::fs::read_to_string(&p).map_err(|e| why(e.to_string()))?;
            // Windows PowerShell 5.1 writes a leading BOM with -Encoding UTF8.
            let text = text.strip_prefix('\u{feff}').unwrap_or(&text);
            let mut data: Table = text
                .parse()
                .map_err(|e: toml::de::Error| why(e.message().to_string()))?;
            if !trusted {
                data.retain(|k, _| {
                    let keep = !CWD_UNTRUSTED.contains(&k.replace('-', "_").as_str());
                    if !keep {
                        eprintln!(
                            "warning: ignoring {k} from ./freefall.toml (a working-directory config may not change \
                             keys, endpoints or safety checks; use the user config or --config)"
                        );
                    }
                    keep
                });
            }
            cfg.apply(&data).map_err(why)?;
        }
        cfg.read_env()?;
        cfg.apply(overrides)?;
        cfg.check()?;
        Ok(cfg)
    }

    pub fn check(&self) -> Result<(), String> {
        let need = |ok: bool, why: &str| if ok { Ok(()) } else { Err(why.to_string()) };
        need(!self.data_dir.trim().is_empty(), "data_dir cannot be blank")?;
        need(
            (1..=1000).contains(&self.ring_size),
            "ring_size must be between 1 and 1000",
        )?;
        need(
            (0..=1000).contains(&self.max_turns),
            "max_turns must be 0 (the mode's default) or more",
        )?;
        need(self.frames_per_turn >= 1, "frames_per_turn must be at least 1")?;
        need(
            (1..=1_000_000).contains(&self.max_tokens),
            "max_tokens must be at least 1",
        )?;
        need(
            self.max_seconds > 0.0 && self.risk_timeout_s > 0.0 && self.app_response_timeout_s >= 0.0,
            "time limits must be positive",
        )?;
        need(
            ["mutating", "off"].contains(&self.risk_check.as_str()),
            "risk_check must be mutating or off",
        )?;
        need(
            ["auto", "pixels", "norm1000"].contains(&self.coordinate_space.as_str()),
            "coordinate_space must be auto, pixels or norm1000",
        )
    }
}

/// `"openrouter:google/gemini"` -> `("openrouter", "google/gemini")`.
pub fn split_spec(spec: &str) -> (String, String) {
    let (vendor, rest) = spec.split_once(':').unwrap_or((spec, ""));
    (vendor.trim().to_lowercase(), rest.trim().to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn table(text: &str) -> Table {
        text.parse().unwrap()
    }

    #[test]
    fn values_are_checked_against_their_type() {
        let mut c = Config::default();
        c.apply(&table(
            "max_turns = 4\nmax-seconds = 9\nprovider = \"fake:demo\"\nunknown = 1",
        ))
        .unwrap();
        assert_eq!((c.max_turns, c.max_seconds, c.provider.as_str()), (4, 9.0, "fake:demo"));
        let e = c.apply(&table("max_turns = \"4\"")).unwrap_err();
        assert_eq!(e, "config 'max_turns' must be an integer, got '4'");
        assert!(c.apply(&table("keys = { openai = 1 }")).is_err());
    }

    #[test]
    fn base_urls_never_leak() {
        for (url, ok) in [
            ("https://api.x.com/v1", true),
            ("http://127.0.0.1:1234/v1", true),
            ("http://api.x.com", false),
            ("https://user:pw@example.com", false),
            ("ftp://x", false),
            ("nonsense", false),
        ] {
            assert_eq!(check_base_url("x", url).is_ok(), ok, "{url}");
        }
        assert!(
            !check_base_url("x", "https://u:secret@h")
                .unwrap_err()
                .contains("secret")
        );
    }
}
