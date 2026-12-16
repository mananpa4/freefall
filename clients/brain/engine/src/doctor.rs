//! `freefall-brain doctor`: what works here, and how to fix what does not.

use std::net::{Ipv4Addr, TcpListener};
use std::path::Path;

use serde_json::{Value, json};

use crate::config::Config;
use crate::http::default_http;
use crate::session::missing_key;
use crate::{acting, decide, providers};

#[derive(Debug, Clone, PartialEq)]
pub struct Check {
    pub name: &'static str,
    /// "ok", "warn" or "fail".
    pub state: &'static str,
    pub detail: String,
}

/// `cfg`: the loaded config, or why it does not load. Nothing is sent.
pub fn checks(cfg: &Result<Config, String>, port: u16) -> Vec<Check> {
    let mut out = vec![];
    let mut add = |name, state, detail: String| out.push(Check { name, state, detail });
    let cfg = match cfg {
        Ok(c) => {
            add("config", "ok", "read without errors".into());
            c
        }
        Err(e) => {
            add("config", "fail", e.clone());
            return out;
        }
    };
    let http = default_http();
    let mut model = |name, spec: &str, ready: Result<(), String>| match missing_key(cfg, spec) {
        Some((vendor, env)) => add(name, "fail", format!("{spec}: no key for {vendor} (set {env})")),
        None => match ready {
            Ok(()) => add(name, "ok", spec.to_string()),
            Err(e) => add(name, "fail", e),
        },
    };
    model(
        "provider",
        &cfg.provider,
        providers::get(&cfg.provider, cfg, &http).map(|_| ()),
    );
    model(
        "decider",
        &cfg.decider,
        decide::get(&cfg.decider, cfg, &http).map(|_| ()),
    );
    if !cfg!(feature = "https") {
        add(
            "https",
            "warn",
            "built without HTTPS: only models on this computer work".into(),
        );
    }
    match TcpListener::bind((Ipv4Addr::LOCALHOST, port)) {
        Ok(_) => add("port", "ok", format!("{port} is free")),
        Err(_) => add(
            "port",
            "warn",
            format!("{port} is in use: a brain may already be running (or use --port)"),
        ),
    }
    let dir = Path::new(&cfg.data_dir);
    let probe = dir.join(".doctor");
    match std::fs::create_dir_all(dir).and_then(|()| std::fs::write(&probe, b"")) {
        Ok(()) => {
            let _ = std::fs::remove_file(probe);
            add("data folder", "ok", dir.display().to_string());
        }
        Err(e) => add("data folder", "fail", format!("{} is not writable: {e}", dir.display())),
    }
    match acting::acquire(&acting::lock_path()) {
        Ok(_) => add("acting lock", "ok", "free".into()),
        Err(e) if e.code == "agent_acting" => add("acting lock", "warn", e.message),
        Err(e) => add("acting lock", "fail", e.message),
    }
    out
}

pub fn json(checks: &[Check]) -> Value {
    json!({
        "version": env!("CARGO_PKG_VERSION"),
        "os": std::env::consts::OS,
        "arch": std::env::consts::ARCH,
        "ok": checks.iter().all(|c| c.state != "fail"),
        "checks": checks.iter()
            .map(|c| json!({"name": c.name, "state": c.state, "detail": c.detail}))
            .collect::<Vec<_>>(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn says_what_is_missing() {
        let dir = std::env::temp_dir().join(format!("freefall-doctor-{}", std::process::id()));
        let mut cfg = Config {
            provider: "fake:demo".into(),
            decider: "local".into(),
            data_dir: dir.to_string_lossy().into(),
            ..Config::default()
        };
        let state = |checks: &[Check], name| checks.iter().find(|c| c.name == name).unwrap().state;
        let all = checks(&Ok(cfg.clone()), 0);
        assert_eq!((state(&all, "provider"), state(&all, "decider")), ("ok", "ok"));
        assert_eq!(state(&all, "data folder"), "ok");
        cfg.provider = "nobody:x".into();
        let all = checks(&Ok(cfg), 0);
        assert_eq!(state(&all, "provider"), "fail");
        assert_eq!(json(&all)["ok"], false);
        assert_eq!(checks(&Err("bad".into()), 0).len(), 1);
        std::fs::remove_dir_all(dir).unwrap();
    }
}
