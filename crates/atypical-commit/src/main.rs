use std::process::{Command, ExitCode};

use atypical_commit::cli;
use atypical_commit::range::{Git, Output, Unavailable};

/// Git as a child process.
struct Process;

impl Git for Process {
    fn run(&mut self, args: &[&str]) -> Result<Output, Unavailable> {
        let output = Command::new("git")
            .args(args)
            .output()
            .map_err(|error| Unavailable(format!("is it on PATH? {error}")))?;

        Ok(Output {
            code: output.status.code(),
            stdout: output.stdout,
            stderr: output.stderr,
        })
    }
}

fn main() -> ExitCode {
    let outcome =
        cli::run(std::env::args_os(), &mut Process, &mut std::io::stderr());

    ExitCode::from(outcome.code())
}
