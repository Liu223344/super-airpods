#![forbid(unsafe_code)]

mod mcp;

use std::process::ExitCode;
use wair_core::control::{Reply, Request};
use wair_core::mac;

const HELP: &str = "wair-cli — control the running super-airpods tray app

Usage: wair-cli <command> [argument]
  status              Connected AirPods, listening mode, battery, in-ear and heart rate
  devices             List paired devices and their Bluetooth addresses
  battery             Charge levels and charging state of the active pair
  connect <address>   Request connection to a paired device (12 hex digits)
  disconnect          Request disconnection of the active pair
  mode <mode>         Set off, transparency, adaptive or anc
  mcp                 Serve MCP tools over stdin/stdout
  --version           Show version
  --help              Show this help

Device commands print JSON. Use status to check asynchronous changes.";

fn connect(address: &str) -> Result<Request, &'static str> {
    let address = mac::parse(address).ok_or("Expected a Bluetooth address from 'wair-cli devices'.")?;
    Ok(Request::Connect { address })
}

fn mode(value: &str) -> Result<Request, &'static str> {
    let mode = value.parse().map_err(|_| "Expected off, transparency, adaptive or anc.")?;
    Ok(Request::SetListeningMode { mode })
}

fn parse(args: &[&str]) -> Result<Request, &'static str> {
    match args {
        ["status"] => Ok(Request::Status),
        ["devices"] => Ok(Request::Devices),
        ["battery"] => Ok(Request::Battery),
        ["connect", address] => connect(address),
        ["disconnect"] => Ok(Request::Disconnect),
        ["mode", value] => mode(value),
        _ => Err("Invalid command or arguments. Run 'wair-cli --help'."),
    }
}

fn execute(request: Request) -> Reply {
    let bytes = serde_json::to_vec(&request).map_err(|e| e.to_string())?;
    let response = wair_win::pipe::tray::request(&bytes).map_err(|e| match e.kind() {
        std::io::ErrorKind::NotFound => "Start the matching wair-pods.exe tray app first.".to_string(),
        _ => format!("Cannot communicate with the tray app: {e}"),
    })?;
    serde_json::from_slice(&response).map_err(|e| format!("Invalid tray response: {e}"))?
}

fn main() -> ExitCode {
    let args: Vec<_> = std::env::args().skip(1).collect();
    let args: Vec<_> = args.iter().map(String::as_str).collect();
    let result = match args.as_slice() {
        [] | ["-h" | "--help" | "help"] => Ok(println!("{HELP}")),
        ["-V" | "--version"] => Ok(println!("wair-cli {}", env!("CARGO_PKG_VERSION"))),
        ["mcp"] => mcp::run().map_err(|e| e.to_string()),
        args => match parse(args) {
            Ok(request) => execute(request).map(|value| println!("{value}")),
            Err(message) => {
                eprintln!("{message}");
                return ExitCode::from(2);
            }
        },
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(message) => {
            eprintln!("{message}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use wair_core::device::ListeningMode;

    #[test]
    fn commands_validate_before_contacting_the_tray() {
        let address = 0xAABBCCDDEEFF;
        assert_eq!(parse(&["connect", &mac::format(address)]), Ok(Request::Connect { address }));
        for name in ["ANC", "noiseCancellation", "noise-cancellation"] {
            assert_eq!(parse(&["mode", name]), Ok(Request::SetListeningMode { mode: ListeningMode::NoiseCancellation }));
        }
        assert!(parse(&["mode", "unknown"]).is_err());
        assert!(parse(&["connect", "0011"]).is_err());
        assert!(parse(&["disconnect", "ignored"]).is_err());
    }
}
