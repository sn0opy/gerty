use std::path::PathBuf;

use anyhow::{Context, Result, bail};

const DEFAULT_CONFIG: &str = "/etc/gerty/config.toml";

pub const HELP: &str = "\
HA DHCPv4 server with built-in DNS and NTP

Usage: gerty [OPTIONS]

Options:
  -c, --config <FILE>  Path to the configuration file [default: /etc/gerty/config.toml]
      --example-config Print an example configuration and exit
      --check          Validate the configuration and exit
  -h, --help           Print help
  -V, --version        Print version

Log levels come from RUST_LOG, e.g. RUST_LOG=debug or RUST_LOG=info,gerty::dhcp=debug.";

pub enum Command {
    Run(PathBuf),
    Check(PathBuf),
    ExampleConfig,
    Help,
    Version,
}

pub fn parse(mut args: impl Iterator<Item = String>) -> Result<Command> {
    let mut config = PathBuf::from(DEFAULT_CONFIG);
    let mut check = false;
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "-c" | "--config" => {
                config = args.next().context("--config needs a file")?.into();
            }
            _ if arg.starts_with("--config=") => config = arg["--config=".len()..].into(),
            "--check" => check = true,
            "--example-config" => return Ok(Command::ExampleConfig),
            "-h" | "--help" => return Ok(Command::Help),
            "-V" | "--version" => return Ok(Command::Version),
            _ => bail!("unexpected argument '{arg}'; see gerty --help"),
        }
    }
    Ok(if check {
        Command::Check(config)
    } else {
        Command::Run(config)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse_args(args: &[&str]) -> Result<Command> {
        parse(args.iter().map(|a| a.to_string()))
    }

    #[test]
    fn arguments() {
        let path = |cmd| match cmd {
            Command::Run(p) | Command::Check(p) => p,
            _ => panic!("no path"),
        };
        assert_eq!(
            path(parse_args(&[]).unwrap()),
            PathBuf::from(DEFAULT_CONFIG)
        );
        assert_eq!(
            path(parse_args(&["-c", "a.toml"]).unwrap()),
            PathBuf::from("a.toml")
        );
        assert!(matches!(
            parse_args(&["--check", "--config=b.toml"]).unwrap(),
            Command::Check(p) if p.as_os_str() == "b.toml"
        ));
        assert!(matches!(
            parse_args(&["--example-config"]).unwrap(),
            Command::ExampleConfig
        ));
        assert!(parse_args(&["-c"]).is_err());
        assert!(parse_args(&["--verbose"]).is_err());
    }
}
