//! `starlings pause [--reason TEXT]`, `starlings pause --status` and
//! `starlings unpause`: the emergency stop for every agent of this
//! installation.

use kernel::config::Config;
use kernel::estop;

const USAGE: &str = "\
starlings pause [--reason TEXT]   Stop every agent: no new tool call or turn starts,
                                  on any surface, until `starlings unpause`
starlings pause --status          Show whether the stop is engaged
starlings unpause                 Release the stop";

/// One line describing `stop`.
pub fn describe(stop: Option<&estop::Stop>) -> String {
    match stop {
        Some(stop) => format!(
            "Emergency stop engaged by {} at {}{}.",
            stop.by,
            stop.at,
            if stop.reason.is_empty() {
                String::new()
            } else {
                format!(": {}", stop.reason)
            }
        ),
        None => "No emergency stop is engaged.".into(),
    }
}

/// Engage (`Some(reason)`) or release (`None`) the stop for `data_dir`.
pub fn switch(data_dir: &std::path::Path, engage: Option<&str>, by: &str) -> String {
    match engage {
        Some(reason) => match estop::engage(data_dir, reason, by) {
            Ok(stop) => format!(
                "{} No agent starts a tool call or turn until it is released.",
                describe(Some(&stop))
            ),
            Err(error) => format!("The stop could not be engaged: {error}"),
        },
        None => match estop::release(data_dir) {
            Ok(Some(_)) => "Emergency stop released.".into(),
            Ok(None) => "No emergency stop was engaged.".into(),
            Err(error) => format!("The stop could not be released: {error}"),
        },
    }
}

/// `starlings pause ARGS` (`resume` = false) or `starlings unpause`.
pub fn run(resume: bool, args: &[String]) -> i32 {
    if args
        .iter()
        .any(|arg| matches!(arg.as_str(), "-h" | "--help"))
    {
        println!("{USAGE}");
        return 0;
    }
    let config = match Config::try_load() {
        Ok(config) => config,
        Err(error) => {
            eprintln!("starlings: {error}");
            return 1;
        }
    };
    if resume {
        if !args.is_empty() {
            eprintln!("starlings unpause takes no arguments\n\n{USAGE}");
            return 2;
        }
        println!("{}", switch(&config.data_dir, None, "cli"));
        return 0;
    }
    match args {
        [] => println!("{}", switch(&config.data_dir, Some(""), "cli")),
        [flag] if flag == "--status" => {
            println!("{}", describe(estop::status_at(&config.data_dir).as_ref()))
        }
        [flag, reason] if flag == "--reason" => {
            println!("{}", switch(&config.data_dir, Some(reason), "cli"))
        }
        _ => {
            eprintln!("{USAGE}");
            return 2;
        }
    }
    0
}
