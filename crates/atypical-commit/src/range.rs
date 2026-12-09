//! Commit ranges read through a [`Git`] the host supplies.

/// Record and field separators, chosen because a commit message is
/// far likelier to hold a newline than either. A message that does
/// hold one splits early: the sha and the header before it survive,
/// since git writes them first, and the remnant is dropped for having
/// no field separator of its own.
const RECORD: char = '\x1e';
const FIELD: char = '\x1f';

/// What one run of git produced. `code` is `None` when git was
/// killed by a signal.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Output {
    pub code: Option<i32>,
    pub stdout: Vec<u8>,
    pub stderr: Vec<u8>,
}

impl Output {
    fn stderr(&self) -> String {
        String::from_utf8_lossy(&self.stderr).trim().to_owned()
    }
}

/// Runs git for a range. The host owns spawning; everything else,
/// from argument order to reading the output, stays here.
pub trait Git {
    /// Run `git` with `args`.
    ///
    /// # Errors
    ///
    /// [`Unavailable`] when git cannot be run at all.
    fn run(&mut self, args: &[&str]) -> Result<Output, Unavailable>;
}

/// Git cannot be run: not on `PATH`, or a host without processes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Unavailable(pub String);

impl core::fmt::Display for Unavailable {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        write!(f, "Cannot run `git`: {}", self.0)
    }
}

impl core::error::Error for Unavailable {}

/// A range that cannot be read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Error {
    Unavailable(Unavailable),
    /// `from` and `to` share no history, as in a shallow clone.
    NoMergeBase {
        from: String,
        to: String,
    },
    /// Git ran and failed, e.g. on an unknown revision.
    Git(String),
}

impl core::fmt::Display for Error {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            Self::Unavailable(error) => error.fmt(f),
            Self::NoMergeBase { from, to } => write!(
                f,
                "Cannot find merge-base between '{from}' and '{to}'. This \
                 typically indicates incomplete git history (e.g. a shallow \
                 clone). Consider fetching more history."
            ),
            Self::Git(stderr) => f.write_str(stderr),
        }
    }
}

impl core::error::Error for Error {}

impl From<Unavailable> for Error {
    fn from(error: Unavailable) -> Self {
        Self::Unavailable(error)
    }
}

/// The `<sha><FIELD><message><RECORD>` records `git log` wrote, which
/// it separates from one another with a newline of its own.
fn records(log: &str) -> Vec<(String, String)> {
    log.split_terminator(RECORD)
        .filter_map(|commit| commit.trim_start_matches('\n').split_once(FIELD))
        .map(|(sha, message)| (sha.to_owned(), message.to_owned()))
        .collect()
}

/// `from..to` as `git log` spells it; without `from`, everything
/// reachable from `to`.
fn range(from: Option<&str>, to: &str) -> String {
    match from {
        Some(from) => format!("{from}..{to}"),
        None => to.to_owned(),
    }
}

/// The commits in `from..to`, newest first: `from` is excluded and
/// `to` included, as `git log from..to` walks them. `to` defaults to
/// `HEAD`; without `from` the whole history reachable from `to` is
/// walked.
///
/// # Errors
///
/// [`Error`] when git cannot be run, `from` and `to` share no history,
/// or git rejects a revision.
pub fn commits(
    git: &mut impl Git,
    from: Option<&str>,
    to: Option<&str>,
) -> Result<Vec<(String, String)>, Error> {
    let to = to.unwrap_or("HEAD");

    if let Some(from) = from {
        // Without a common ancestor `from..to` yields only the commits
        // that happen to be present, as in a shallow clone.
        // `--end-of-options`, not `--`, which would make git read the
        // revisions as paths.
        let base = git.run(&["merge-base", "--end-of-options", from, to])?;

        match base.code {
            Some(0) => {}
            Some(1) => {
                return Err(Error::NoMergeBase {
                    from: from.to_owned(),
                    to: to.to_owned(),
                });
            }
            _ => return Err(Error::Git(base.stderr())),
        }
    }

    log(git, &[], &range(from, to))
}

/// The commit at `HEAD`.
///
/// # Errors
///
/// [`Error`] when git cannot be run or there is no `HEAD` yet.
pub fn last(git: &mut impl Git) -> Result<Vec<(String, String)>, Error> {
    log(git, &["-1"], "HEAD")
}

fn log(
    git: &mut impl Git,
    options: &[&str],
    revision: &str,
) -> Result<Vec<(String, String)>, Error> {
    let format = format!("--format=%h{FIELD}%B{RECORD}");
    let log = git.run(
        &[&["log", &format], options, &["--end-of-options", revision]].concat(),
    )?;

    if log.code != Some(0) {
        return Err(Error::Git(log.stderr()));
    }

    // Git stores message bytes as they were given, so a commit made
    // under another encoding must still lint rather than abort.
    Ok(records(&String::from_utf8_lossy(&log.stdout)))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn log(commits: &[(&str, &str)]) -> String {
        commits
            .iter()
            .map(|(sha, message)| format!("{sha}{FIELD}{message}{RECORD}"))
            .collect::<Vec<_>>()
            .join("\n")
    }

    #[test]
    fn records_splits_every_commit() {
        let log = log(&[("abc1234", "add: one\n"), ("def5678", "fix: two\n")]);

        assert_eq!(
            records(&log),
            [
                ("abc1234".to_owned(), "add: one\n".to_owned()),
                ("def5678".to_owned(), "fix: two\n".to_owned()),
            ]
        );
    }

    #[test]
    fn records_keeps_bodies_whole() {
        let message = "add: one\n\nA body, with a blank line and a \x1c.\n";
        let log = log(&[("abc1234", message)]);

        assert_eq!(records(&log), [("abc1234".to_owned(), message.to_owned())]);
    }

    #[test]
    fn records_keeps_empty_messages() {
        let log = log(&[("abc1234", ""), ("def5678", "fix: two\n")]);

        assert_eq!(records(&log).first().unwrap().1, "");
    }

    #[test]
    fn records_of_an_empty_range_are_empty() {
        assert!(records("").is_empty());
    }

    #[test]
    fn records_keep_every_commit_around_a_stray_separator() {
        let log = log(&[
            ("abc1234", "add: one\x1e\nbody\n"),
            ("def5678", "fix: two"),
        ]);

        assert_eq!(
            records(&log),
            [
                ("abc1234".to_owned(), "add: one".to_owned()),
                ("def5678".to_owned(), "fix: two".to_owned()),
            ]
        );
    }

    #[test]
    fn range_excludes_from() {
        assert_eq!(range(Some("abc1234"), "HEAD"), "abc1234..HEAD");
        assert_eq!(range(None, "HEAD"), "HEAD");
    }
}
