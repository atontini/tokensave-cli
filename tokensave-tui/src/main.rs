use std::ffi::OsString;
use std::io;
use std::process::{self, Command};

fn cli_command(args: impl IntoIterator<Item = OsString>) -> Command {
    let mut command = Command::new("tokensave");
    command.args(args);
    command
}

#[cfg(unix)]
fn run(mut command: Command) -> io::Error {
    use std::os::unix::process::CommandExt;

    command.exec()
}

#[cfg(not(unix))]
fn run(mut command: Command) -> io::Error {
    match command.status() {
        Ok(status) => process::exit(status.code().unwrap_or(1)),
        Err(error) => error,
    }
}

fn main() {
    let error = run(cli_command(std::env::args_os().skip(1)));
    eprintln!("Could not run `tokensave`: {error}");
    process::exit(match error.kind() {
        io::ErrorKind::NotFound => 127,
        _ => 126,
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn forwards_every_argument_without_parsing() {
        for args in [
            vec![],
            vec!["--help"],
            vec!["--version"],
            vec!["status", "--json"],
            vec![
                "monitor",
                "--json",
                "--project",
                "two words",
                "--limit",
                "3",
            ],
            vec!["grep", "--", "--literal", "file name"],
            vec!["unknown-command"],
        ] {
            let command = cli_command(args.iter().map(OsString::from));
            assert_eq!(command.get_program(), "tokensave");
            assert_eq!(command.get_args().collect::<Vec<_>>(), args);
        }
    }

    #[cfg(unix)]
    #[test]
    fn forwards_non_utf8_arguments() {
        use std::os::unix::ffi::OsStringExt;

        let path = OsString::from_vec(vec![b'a', 0xff]);
        let command = cli_command([OsString::from("status"), path.clone()]);
        assert_eq!(command.get_args().nth(1), Some(path.as_os_str()));
    }
}
