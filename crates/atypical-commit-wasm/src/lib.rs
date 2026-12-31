//! `commit-lint` as a component: `run` takes the flags and returns
//! the outcome for the host to map, with git supplied by the host
//! through `atypical:commit/git`.

use atypical_commit::cli;
use atypical_commit::range::{Git, Output, Unavailable};

wit_bindgen::generate!({ world: "commit-lint", path: "wit" });

use atypical::commit::git;

/// Git as the host runs it.
struct Host;

impl Git for Host {
    fn run(&mut self, args: &[&str]) -> Result<Output, Unavailable> {
        let args: Vec<String> =
            args.iter().map(|&arg| arg.to_owned()).collect();
        let output = git::run(&args).map_err(Unavailable)?;

        Ok(Output {
            code: output.code,
            stdout: output.stdout,
            stderr: output.stderr,
        })
    }
}

struct Component;

impl Guest for Component {
    fn run(args: Vec<String>) -> Outcome {
        match cli::run(args, &mut Host, &mut std::io::stderr()) {
            cli::Outcome::Clean => Outcome::Clean,
            cli::Outcome::Violations => Outcome::Violations,
            cli::Outcome::UsageError => Outcome::UsageError,
            cli::Outcome::Unavailable => Outcome::Unavailable,
            cli::Outcome::InternalError => Outcome::InternalError,
        }
    }
}

export!(Component);
