//! `commit-lint` as a library: flags in, an [`Outcome`] out. Every
//! host parses the same flags here and only supplies git.

use std::ffi::OsString;
use std::io::Write;
use std::path::PathBuf;

use ariadne::{ColorGenerator, Label, Report, ReportKind, Source};
use clap::Parser;
use clap_stdin::FileOrStdin;

use crate::config::{self, CommitConfig};
use crate::range::{self, Git};
use crate::{Ambiguous, ExtraContext, ExtraError, Tokens};

/// How a run ended; each host maps it to its own exit status.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Outcome {
    /// Every message is valid, or there was nothing to enforce.
    Clean,
    /// A message failed linting, or was empty within a range.
    Violations,
    /// Invalid flags, input, config or revisions.
    UsageError,
    /// The host cannot run git, which a range needs.
    Unavailable,
    /// Anything else, e.g. a diagnostic that cannot be written.
    InternalError,
}

impl Outcome {
    /// The exit status, loosely following ESLint.
    #[must_use]
    pub const fn code(self) -> u8 {
        match self {
            Self::Clean => 0,
            Self::Violations => 1,
            Self::UsageError | Self::Unavailable | Self::InternalError => 2,
        }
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
          1  failed linting, or an empty message in a range
          2  usage error, no commit message to lint, git unavailable,
             or an error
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

/// Why a run stopped before giving a verdict.
#[derive(Debug)]
pub enum Error {
    Config(atypical_config::Error),
    Invalid(config::Invalid),
    Ambiguous(Ambiguous),
    Range(range::Error),
    Io(std::io::Error),
}

impl core::fmt::Display for Error {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            Self::Config(error) => error.fmt(f),
            Self::Invalid(error) => error.fmt(f),
            Self::Ambiguous(error) => error.fmt(f),
            Self::Range(error) => error.fmt(f),
            Self::Io(error) => error.fmt(f),
        }
    }
}

impl core::error::Error for Error {
    fn source(&self) -> Option<&(dyn core::error::Error + 'static)> {
        match self {
            Self::Config(error) => error.source(),
            Self::Invalid(_)
            | Self::Ambiguous(_)
            | Self::Range(_)
            | Self::Io(_) => None,
        }
    }
}

impl From<&Error> for Outcome {
    fn from(error: &Error) -> Self {
        match error {
            Error::Range(range::Error::Unavailable(_)) => Self::Unavailable,
            Error::Io(_) => Self::InternalError,
            Error::Config(_)
            | Error::Invalid(_)
            | Error::Ambiguous(_)
            | Error::Range(_) => Self::UsageError,
        }
    }
}

/// Parse `args` (the program name first) and lint what they name,
/// writing diagnostics to `to`. Help, version and flag errors go
/// where clap sends them.
pub fn run<I, T>(args: I, git: &mut impl Git, to: &mut impl Write) -> Outcome
where
    I: IntoIterator<Item = T>,
    T: Into<OsString> + Clone,
{
    let args = match Args::try_parse_from(args) {
        Ok(args) => args,
        Err(error) => {
            let printed = error.print();

            return match (printed, error.use_stderr()) {
                (Err(_), _) => Outcome::InternalError,
                (Ok(()), false) => Outcome::Clean,
                (Ok(()), true) => Outcome::UsageError,
            };
        }
    };

    match lint_args(args, git, to) {
        Ok(outcome) => outcome,
        Err(error) => {
            let outcome = Outcome::from(&error);

            match describe(&error, to) {
                Ok(()) => outcome,
                Err(_) => Outcome::InternalError,
            }
        }
    }
}

fn describe(error: &Error, to: &mut impl Write) -> std::io::Result<()> {
    writeln!(to, "Error: {error}")?;

    let mut source = core::error::Error::source(error);

    while let Some(cause) = source {
        writeln!(to, "  {cause}")?;
        source = cause.source();
    }

    Ok(())
}

fn lint_args(
    args: Args,
    git: &mut impl Git,
    to: &mut impl Write,
) -> Result<Outcome, Error> {
    // A range with nothing to enforce must not demand a repository:
    // the config decides before git is ever asked anything.
    if args.last || args.from.is_some() || args.to.is_some() {
        let Some(config) = commit_config(args.config)? else {
            return Ok(Outcome::Clean);
        };

        let commits = if args.last {
            range::last(git)
        } else {
            range::commits(git, args.from.as_deref(), args.to.as_deref())
        }
        .map_err(Error::Range)?;

        return lint(&commits, recorded_header, &config, to);
    }

    let Some(input) = args.input else {
        writeln!(to, "No input provided.").map_err(Error::Io)?;
        return Ok(Outcome::UsageError);
    };

    let filename = input.filename().to_owned();
    let contents = input
        .contents()
        .map_err(|error| Error::Io(std::io::Error::other(error)))?;

    if message_header(&contents).is_none() {
        writeln!(to, "No commit message to lint.").map_err(Error::Io)?;
        return Ok(Outcome::UsageError);
    }

    let Some(config) = commit_config(args.config)? else {
        return Ok(Outcome::Clean);
    };

    lint(&[(filename, contents)], message_header, &config, to)
}

/// The `[commit]` section of the nearest (or given) atypical.toml.
/// `None` — no config file, or no `[commit]` section in it — means
/// there is no convention to enforce.
fn commit_config(path: Option<PathBuf>) -> Result<Option<CommitConfig>, Error> {
    let path = match path {
        Some(path) => Some(path),
        None => {
            atypical_config::find(std::env::current_dir().map_err(Error::Io)?)
        }
    };

    match path {
        Some(path) => {
            atypical_config::load(path, config::SECTION).map_err(Error::Config)
        }
        None => Ok(None),
    }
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

fn report<'i>(
    name: &str,
    source: &str,
    offset: usize,
    header: &str,
    errors: impl Iterator<Item = &'i ExtraError<'i>>,
    to: &mut impl Write,
) -> std::io::Result<()> {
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

    report.finish().write((name, Source::from(source)), to)
}

/// Lints each `(name, message)`, reporting every failure before
/// giving the verdict for all of them.
fn lint(
    messages: &[(String, String)],
    header_of: fn(&str) -> Option<(usize, &str)>,
    config: &CommitConfig,
    to: &mut impl Write,
) -> Result<Outcome, Error> {
    use chumsky::Parser;

    let tokens = Tokens::try_from(config).map_err(Error::Invalid)?;
    let context = ExtraContext::new(&tokens).map_err(Error::Ambiguous)?;
    let parser = crate::header().with_ctx(context);
    let mut failed = false;

    for (name, message) in messages {
        let Some((offset, header)) = header_of(message) else {
            writeln!(to, "{name}: no commit message to lint.")
                .map_err(Error::Io)?;
            failed = true;
            continue;
        };

        let ignored = config.default_ignores
            && crate::ignore::is_ignored(header)
            || config
                .ignores
                .iter()
                .any(|pattern| crate::ignore::matches(pattern, header));

        if ignored {
            continue;
        }

        let result = Parser::<'_, &str, crate::Header, crate::Extra>::parse(
            &parser, header,
        );

        if result.has_errors() {
            report(name, message, offset, header, result.errors(), to)
                .map_err(Error::Io)?;
            failed = true;
        }
    }

    Ok(if failed {
        Outcome::Violations
    } else {
        Outcome::Clean
    })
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

    #[test]
    fn every_outcome_has_its_exit_code() {
        assert_eq!(Outcome::Clean.code(), 0);
        assert_eq!(Outcome::Violations.code(), 1);
        assert_eq!(Outcome::UsageError.code(), 2);
        assert_eq!(Outcome::Unavailable.code(), 2);
        assert_eq!(Outcome::InternalError.code(), 2);
    }
}
