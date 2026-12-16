//! `freefall-brain`: the brain as a program of its own.

use std::path::PathBuf;
use std::process::ExitCode;

use freefall_brain::config::Config;
use freefall_brain::doctor;
use freefall_brain::http::default_http;
use freefall_brain::server::{Server, take_owner_token};
use freefall_brain::session::Host;

const USAGE: &str = "freefall-brain: looks at the screen, asks a model, checks each command before a client runs it

  freefall-brain serve  [--port N] [options]   listen on ws://127.0.0.1:8765/v1/session
  freefall-brain doctor [--json] [options]     what works here and what is missing

Options
  --config FILE      a settings file (default: ~/.config/freefall/config.toml)
  --provider SPEC    the planner model, e.g. openrouter:google/gemini-3.1-flash-lite, fake:demo
  --decider SPEC     the model that judges risk, e.g. openai:gpt-6-luna, local
  --data-dir DIR     where notes for apps live (default: ~/.freefall)
  --until-eof        stop when stdin closes (for programs that start the brain)
  --version, --help

Port 0 picks a free port and prints it as `PORT <n>`.";

#[derive(Default)]
struct Args {
    command: String,
    port: Option<u16>,
    config: Option<PathBuf>,
    overrides: toml::Table,
    json: bool,
    until_eof: bool,
}

fn parse(args: impl IntoIterator<Item = String>) -> Result<Args, String> {
    let mut a = Args::default();
    let mut it = args.into_iter();
    while let Some(arg) = it.next() {
        let mut value = || it.next().ok_or_else(|| format!("{arg} needs a value"));
        match arg.as_str() {
            "--port" => a.port = Some(value()?.parse().map_err(|_| "--port needs a number up to 65535")?),
            "--config" => a.config = Some(value()?.into()),
            "--provider" | "--decider" | "--data-dir" => {
                let key = arg[2..].replace('-', "_");
                a.overrides.insert(key, value()?.into());
            }
            "--json" => a.json = true,
            "--until-eof" => a.until_eof = true,
            "-h" | "--help" | "--version" | "serve" | "doctor" if a.command.is_empty() => a.command = arg,
            _ => return Err(format!("unknown argument {arg}")),
        }
    }
    Ok(a)
}

fn run() -> Result<bool, String> {
    let owner = take_owner_token();
    let args = parse(std::env::args().skip(1))?;
    let cfg = || Config::load(args.config.as_deref(), &args.overrides);
    let port = args.port.unwrap_or(8765);
    match args.command.as_str() {
        "--version" => println!("freefall-brain {}", env!("CARGO_PKG_VERSION")),
        "serve" => {
            let server = Server::bind(port, cfg()?, Host::new(default_http()), owner)?;
            let addr = server.addr();
            if port == 0 {
                println!("PORT {}", addr.port());
            } else {
                eprintln!("listening on ws://{addr}/v1/session");
            }
            if args.until_eof {
                std::thread::spawn(|| server.run());
                let _ = std::io::copy(&mut std::io::stdin(), &mut std::io::sink());
            } else {
                server.run();
            }
        }
        "doctor" => {
            let checks = doctor::checks(&cfg(), port);
            if args.json {
                println!("{:#}", doctor::json(&checks));
            } else {
                for c in &checks {
                    println!("{:<5} {:<12} {}", c.state, c.name, c.detail);
                }
            }
            return Ok(checks.iter().all(|c| c.state != "fail"));
        }
        _ => println!("{USAGE}"),
    }
    Ok(true)
}

fn main() -> ExitCode {
    match run() {
        Ok(true) => ExitCode::SUCCESS,
        Ok(false) => ExitCode::from(1),
        Err(e) => {
            eprintln!("freefall-brain: {e}");
            ExitCode::from(2)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn arguments() {
        let p = |s: &str| parse(s.split_whitespace().map(String::from));
        let a = p("serve --port 0 --provider fake:demo --data-dir x --until-eof").unwrap();
        assert!(a.command == "serve" && a.port == Some(0) && a.until_eof);
        assert_eq!(a.overrides["data_dir"].as_str(), Some("x"));
        assert!(p("serve --port").is_err() && p("serve --port 99999").is_err() && p("fly").is_err());
        assert!(p("doctor --json").unwrap().json);
    }
}
