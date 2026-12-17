//! xovi-tripletap-rs: press the power button three times to start xovi again on a reMarkable tablet.
#![cfg_attr(not(target_os = "linux"), allow(dead_code))]

mod config;
mod persist;
mod setup;
mod watch;

use std::process::ExitCode;

const USAGE: &str = "\
xovi-tripletap: press the power button three times to start xovi again

Usage: xovi-tripletap <command> [--dry-run]

  run         watch the power button (what the service runs)
  install     install this binary, its config and its service, and start it
  repair      put the service back after an OS update, from the installed files
  uninstall   stop and remove the service and /home/root/xovi-tripletap
  status      one line: the version, and whether the service is in place, enabled and running
  version     the version

--dry-run with install, repair or uninstall says what would change and changes nothing.
Install, repair and uninstall never restart the interface.";

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let dry = args.iter().any(|a| a == "--dry-run" || a == "-n");
    let rest: Vec<&str> = args.iter().map(String::as_str).filter(|a| *a != "--dry-run" && *a != "-n").collect();
    let result = match rest.as_slice() {
        ["run"] => setup::run(),
        ["install"] => setup::install(dry, false),
        ["repair"] => setup::install(dry, true),
        ["uninstall"] => setup::uninstall(dry),
        ["status"] => setup::status(),
        ["version" | "--version" | "-V"] => {
            println!("{}", env!("CARGO_PKG_VERSION"));
            Ok(())
        }
        ["help" | "--help" | "-h"] => {
            println!("{USAGE}");
            Ok(())
        }
        _ => {
            eprintln!("{USAGE}");
            return ExitCode::from(2);
        }
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("xovi-tripletap: {e}");
            ExitCode::FAILURE
        }
    }
}
