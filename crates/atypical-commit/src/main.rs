use std::io::Write;
use std::path::PathBuf;
use std::process::{ExitCode, Termination};

use anyhow::Result;
use ariadne::{ColorGenerator, Label, Report, ReportKind, Source};
use atypical_commit::config::{self, CommitConfig};
use clap::Parser;
use clap_stdin::FileOrStdin;

mod range;

#[repr(u8)]
enum Exit {
    /// The commit message is valid.
    Success = 0,
    /// A commit message failed linting, or was empty within a range.
    /// Unexpected errors (e.g. unreadable input) also exit with 1,
    /// via the std `Termination` impl for `Result`.
    Invalid = 1,
    /// Nothing to lint, or an invalid invocation (clap also uses 2).
    Usage = 2,
}

impl Termination for Exit {
    fn report(self) -> ExitCode {
        ExitCode::from(self as u8)
    }
}

#[derive(Debug)]
#[derive(Parser)]
#[command(
    version,
    about = "Lint commit messages with atypical.",
    long_about = indoc::indoc! {r#"
        Lint commit messages with atypical.
        https://github.com/kekkon-nexus/atypical
    "#},
    after_help = indoc::indoc! {r#"
        Exit codes:
          0  valid
          1  failed linting, an empty message in a range, or an error
          2  usage error, or no commit message to lint
    "#}
)]
struct Args {
    /// Commit message file, or `-` for stdin.
    input: Option<FileOrStdin>,

    /// Path to atypical.toml; the nearest one from the current
    /// directory upward is used when omitted.
    #[arg(short, long, value_name = "FILE")]
    config: Option<PathBuf>,

    /// Lower end of the commit range to lint; excluded, as in
    /// `git log <from>..<to>`.
    #[arg(long, value_name = "REV", conflicts_with = "input")]
    from: Option<String>,

    /// Upper end of the commit range to lint; included, defaults to
    /// HEAD.
    #[arg(long, value_name = "REV", conflicts_with = "input")]
    to: Option<String>,

    /// Lint only the commit at HEAD.
    #[arg(long, conflicts_with_all = ["input", "from", "to"])]
    last: bool,
}

/// The `[commit]` section of the nearest (or given) atypical.toml.
/// `None` — no config file, or no `[commit]` section in it — means
/// there is no convention to enforce.
fn commit_config(path: Option<PathBuf>) -> Result<Option<CommitConfig>> {
    let path = match path {
        Some(path) => Some(path),
        None => atypical_config::find(std::env::current_dir()?),
    };

    let config = match path {
        Some(path) => atypical_config::load(path, config::SECTION)?,
        None => None,
    };

    Ok(config)
}

/// The header is the first line git keeps: leading blank lines and
/// `#` comments are stripped from the recorded message.
fn message_header(input: &str) -> Option<(usize, &str)> {
    let mut offset = 0;

    for line in input.split_inclusive('\n') {
        let content = line.trim_end_matches(['\n', '\r']);

        if !content.trim().is_empty() && !content.trim_start().starts_with('#')
        {
            return Some((offset, content));
        }

        offset += line.len();
    }

    None
}

/// A recorded message is already cleaned up, so its first line is the
/// header even when it starts with `#`.
fn recorded_header(message: &str) -> Option<(usize, &str)> {
    message
        .lines()
        .next()
        .filter(|line| !line.trim().is_empty())
        .map(|line| (0, line))
}

fn header_parser<'i>(
    tokens: &atypical_commit::Tokens,
) -> Result<
    impl chumsky::Parser<
        'i,
        &'i str,
        atypical_commit::Header<'i>,
        atypical_commit::Extra<'i>,
    > + use<'i>,
> {
    use chumsky::Parser;

    let context = atypical_commit::ExtraContext::new(tokens)?;

    Ok(atypical_commit::header().with_ctx(context))
}

fn report<'i>(
    name: &str,
    source: &str,
    offset: usize,
    header: &str,
    errors: impl Iterator<Item = &'i atypical_commit::ExtraError<'i>>,
    to: &mut impl Write,
) -> Result<()> {
    let mut report =
        Report::build(ReportKind::Error, (name, offset..offset + header.len()))
            .with_message("Failed to parse commit message")
            .with_code(3);

    let mut colors = ColorGenerator::new();

    for error in errors {
        let range = error.span().into_range();

        report = report.with_label(
            Label::new((name, offset + range.start..offset + range.end))
                .with_message(error.to_string())
                .with_color(colors.next()),
        );
    }

    report.finish().write((name, Source::from(source)), to)?;

    Ok(())
}

/// Lints each `(name, message)`, reporting every failure before
/// giving the verdict for all of them.
fn lint(
    messages: &[(String, String)],
    header_of: fn(&str) -> Option<(usize, &str)>,
    config: &CommitConfig,
    to: &mut impl Write,
) -> Result<Exit> {
    use chumsky::Parser;

    let tokens = atypical_commit::Tokens::try_from(config)?;
    let parser = header_parser(&tokens)?;
    let mut failed = false;

    for (name, message) in messages {
        let Some((offset, header)) = header_of(message) else {
            writeln!(to, "{name}: no commit message to lint.")?;
            failed = true;
            continue;
        };

        let ignored = config.default_ignores
            && atypical_commit::ignore::is_ignored(header)
            || config.ignores.iter().any(|pattern| {
                atypical_commit::ignore::matches(pattern, header)
            });

        if ignored {
            continue;
        }

        let result = parser.parse(header);

        if result.has_errors() {
            report(name, message, offset, header, result.errors(), to)?;
            failed = true;
        }
    }

    Ok(if failed { Exit::Invalid } else { Exit::Success })
}

fn main() -> Result<Exit> {
    let args = Args::parse();

    // A range with nothing to enforce must not demand a repository:
    // the config decides before git is ever asked anything.
    if args.last || args.from.is_some() || args.to.is_some() {
        let Some(config) = commit_config(args.config)? else {
            return Ok(Exit::Success);
        };

        let commits = if args.last {
            range::last()?
        } else {
            range::commits(args.from.as_deref(), args.to.as_deref())?
        };

        return lint(
            &commits,
            recorded_header,
            &config,
            &mut std::io::stderr(),
        );
    }

    let Some(input) = args.input else {
        eprintln!("No input provided.");
        return Ok(Exit::Usage);
    };

    let filename = input.filename().to_owned();
    let contents = input.contents()?;

    if message_header(&contents).is_none() {
        eprintln!("No commit message to lint.");
        return Ok(Exit::Usage);
    }

    let Some(config) = commit_config(args.config)? else {
        return Ok(Exit::Success);
    };

    lint(
        &[(filename, contents)],
        message_header,
        &config,
        &mut std::io::stderr(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_diagnostic_that_cannot_be_written_fails() {
        let config: CommitConfig = toml::from_str(indoc::indoc! {r#"
            [[slots]]
            name = "keywords"
            kind = "word"
            values = ["add"]
            required = true
        "#})
        .unwrap();

        // A `&mut [u8]` fails once it is full, and an empty one is.
        let mut full: &mut [u8] = &mut [];

        for message in ["feat: not standard\n", "\n"] {
            let messages = [("msg".to_owned(), message.to_owned())];

            assert!(
                lint(&messages, message_header, &config, &mut full).is_err(),
                "wrote {message:?} anyway"
            );
        }
    }
}
