//! Which providers and deciders keep everything on this computer. Port of
//! `is_local` in `freefall/safety/egress.py`.

use crate::config::{Config, split_spec};
use crate::url;

const SELF_HOSTED: &[&str] = &["openai-compatible", "ollama", "lmstudio", "vllm"];

pub fn is_local_provider(spec: &str, cfg: &Config) -> bool {
    let (vendor, _) = split_spec(spec);
    let here = |u: String| url::split(&u).is_some_and(|u| url::is_loopback(&u.host));
    vendor == "fake" || SELF_HOSTED.contains(&vendor.as_str()) && cfg.base_url(&vendor).is_ok_and(here)
}

pub fn is_local_decider(spec: &str, cfg: &Config) -> bool {
    let (vendor, rest) = split_spec(spec);
    match vendor.as_str() {
        "local" | "heuristic" | "none" | "fake" => true,
        "structured" => !rest.is_empty() && is_local_provider(&rest, cfg),
        _ => false,
    }
}
