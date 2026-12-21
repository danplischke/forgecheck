//! Command-line arguments for the project's tools. Phase plan E0, 2.2:
//! "`Args::{flag, value, positional, finish}`; unknown arguments are errors",
//! and, since step B1, [`Args::values`] for an option that may be repeated.
//!
//! A tool takes what it knows and then calls [`Args::finish`], which rejects
//! whatever is left. Take options with a value first, then flags, then
//! positionals: the value of `--name V` is the argument after `--name`
//! whatever it looks like, and it is gone once [`Args::value`] has taken it.
//!
//! An argument that is exactly `--` ends the options. What follows it is
//! positional, even when it begins with a dash, and is never searched for
//! options.

use std::fmt;

/// Why a command line was rejected.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ArgsError {
    /// An argument that nothing asked for.
    Unknown(String),
    /// An option that takes a value stood last, without one.
    MissingValue(String),
    /// A flag or an option was given more than once.
    Repeated(String),
    /// A flag was given a value (`--flag=x`).
    UnexpectedValue(String),
}

impl fmt::Display for ArgsError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ArgsError::Unknown(argument) => write!(f, "unknown argument `{argument}`"),
            ArgsError::MissingValue(name) => write!(f, "`{name}` needs a value"),
            ArgsError::Repeated(name) => write!(f, "`{name}` is given more than once"),
            ArgsError::UnexpectedValue(argument) => {
                write!(f, "`{argument}`: this flag takes no value")
            }
        }
    }
}

impl std::error::Error for ArgsError {}

/// The arguments not yet taken. A call that returns an error leaves them as
/// they were.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Args {
    /// Arguments before the first `--`, in order.
    options: Vec<String>,
    /// Arguments after the first `--`, in order.
    literal: std::collections::VecDeque<String>,
}

/// The value of `argument` when it is `name=value`.
fn inline_value<'a>(argument: &'a str, name: &str) -> Option<&'a str> {
    argument.strip_prefix(name)?.strip_prefix('=')
}

impl Args {
    /// Wraps the arguments of a command, the program name not included.
    pub fn new<I, S>(arguments: I) -> Args
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        let mut arguments = arguments.into_iter().map(Into::into);
        let options = arguments.by_ref().take_while(|a| a != "--").collect();
        Args {
            options,
            literal: arguments.collect(),
        }
    }

    /// Takes the flag `name` (written with its dashes, as in `"--all"`).
    /// `Ok(true)` when it was given once, `Ok(false)` when it was not given.
    pub fn flag(&mut self, name: &str) -> Result<bool, ArgsError> {
        if let Some(argument) = self
            .options
            .iter()
            .find(|a| inline_value(a, name).is_some())
        {
            return Err(ArgsError::UnexpectedValue(argument.clone()));
        }
        match self.options.iter().filter(|a| *a == name).count() {
            0 => Ok(false),
            1 => {
                self.options.retain(|a| a != name);
                Ok(true)
            }
            _ => Err(ArgsError::Repeated(name.to_string())),
        }
    }

    /// Takes the option `name` and its value, written `name value` or
    /// `name=value`. `Ok(None)` when the option was not given.
    pub fn value(&mut self, name: &str) -> Result<Option<String>, ArgsError> {
        let mut found = None;
        let mut kept = Vec::with_capacity(self.options.len());
        let mut arguments = self.options.iter();
        while let Some(argument) = arguments.next() {
            let value = if argument == name {
                arguments
                    .next()
                    .ok_or_else(|| ArgsError::MissingValue(name.to_string()))?
            } else if let Some(value) = inline_value(argument, name) {
                value
            } else {
                kept.push(argument.clone());
                continue;
            };
            if found.replace(value.to_string()).is_some() {
                return Err(ArgsError::Repeated(name.to_string()));
            }
        }
        self.options = kept;
        Ok(found)
    }

    /// Takes every value of the option `name`, which may be given more than
    /// once, in either form, in the order given. Empty when it was not
    /// given.
    pub fn values(&mut self, name: &str) -> Result<Vec<String>, ArgsError> {
        let mut found = Vec::new();
        let mut kept = Vec::with_capacity(self.options.len());
        let mut arguments = self.options.iter();
        while let Some(argument) = arguments.next() {
            if argument == name {
                let value = arguments
                    .next()
                    .ok_or_else(|| ArgsError::MissingValue(name.to_string()))?;
                found.push(value.clone());
            } else if let Some(value) = inline_value(argument, name) {
                found.push(value.to_string());
            } else {
                kept.push(argument.clone());
            }
        }
        self.options = kept;
        Ok(found)
    }

    /// Takes the next positional argument. `Ok(None)` when none is left. An
    /// argument before `--` that begins with a dash and is longer than the
    /// dash alone is an option nobody took, and an error.
    pub fn positional(&mut self) -> Result<Option<String>, ArgsError> {
        match self.options.first() {
            Some(argument) if argument.starts_with('-') && argument != "-" => {
                Err(ArgsError::Unknown(argument.clone()))
            }
            Some(_) => Ok(Some(self.options.remove(0))),
            None => Ok(self.literal.pop_front()),
        }
    }

    /// Ends the parse: whatever was not taken is an error.
    pub fn finish(self) -> Result<(), ArgsError> {
        match self.options.first().or_else(|| self.literal.front()) {
            Some(argument) => Err(ArgsError::Unknown(argument.clone())),
            None => Ok(()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(words: &[&str]) -> Args {
        Args::new(words.iter().copied())
    }

    // spec: none - phase plan E0, 2.2: `Args::flag`. A flag that was given is
    // reported and consumed, so that `finish` does not see it again.
    #[test]
    fn flag_given_once_is_true_and_consumed() {
        let mut a = args(&["--all"]);
        assert_eq!(a.flag("--all"), Ok(true));
        assert_eq!(a.flag("--all"), Ok(false));
        assert_eq!(a.finish(), Ok(()));
    }

    // spec: none - phase plan E0, 2.2: `Args::flag`. Absence is `false`, and
    // other arguments stay where they are.
    #[test]
    fn flag_not_given_is_false_and_takes_nothing() {
        let mut a = args(&["--other"]);
        assert_eq!(a.flag("--all"), Ok(false));
        assert_eq!(a.flag("--other"), Ok(true));
    }

    // spec: none - phase plan E0, 2.2: a command line that says the same
    // thing twice is a mistake of the caller; our tools refuse it instead of
    // guessing (the same decision as for repeated JSON names, 4.1).
    #[test]
    fn flag_given_twice_is_an_error() {
        let mut a = args(&["--all", "x", "--all"]);
        assert_eq!(a.flag("--all"), Err(ArgsError::Repeated("--all".into())));
    }

    // spec: none - phase plan E0, 2.2: a flag has no value.
    #[test]
    fn flag_with_a_value_is_an_error() {
        let mut a = args(&["--all=yes"]);
        assert_eq!(
            a.flag("--all"),
            Err(ArgsError::UnexpectedValue("--all=yes".into()))
        );
        // A longer name that merely begins with the flag's name is another
        // argument.
        let mut b = args(&["--allow"]);
        assert_eq!(b.flag("--all"), Ok(false));
        assert_eq!(b.flag("--allow"), Ok(true));
    }

    // spec: none - phase plan E0, 2.2: `Args::value`, the form `name value`.
    #[test]
    fn value_in_two_arguments() {
        let mut a = args(&["x", "--tier", "fast", "y"]);
        assert_eq!(a.value("--tier"), Ok(Some("fast".into())));
        assert_eq!(a.positional(), Ok(Some("x".into())));
        assert_eq!(a.positional(), Ok(Some("y".into())));
        assert_eq!(a.finish(), Ok(()));
    }

    // spec: none - phase plan E0, 2.2: `Args::value`, the form `name=value`.
    // The value is everything after the first `=`, and may be empty.
    #[test]
    fn value_in_one_argument() {
        let mut a = args(&["--out=a=b", "--empty="]);
        assert_eq!(a.value("--out"), Ok(Some("a=b".into())));
        assert_eq!(a.value("--empty"), Ok(Some(String::new())));
        assert_eq!(a.finish(), Ok(()));
    }

    // spec: none - phase plan E0, 2.2: `Args::value`. An option that was not
    // given is `None`; one whose name is a prefix of the asked name, or the
    // other way round, is a different option.
    #[test]
    fn value_not_given_is_none() {
        let mut a = args(&["--tiers", "x", "--tie=1"]);
        assert_eq!(a.value("--tier"), Ok(None));
        assert_eq!(a.value("--tiers"), Ok(Some("x".into())));
        assert_eq!(a.value("--tie"), Ok(Some("1".into())));
    }

    // spec: none - phase plan E0, 2.2: `Args::value`. The option as the last
    // argument has no value.
    #[test]
    fn value_missing_is_an_error() {
        let mut a = args(&["x", "--tier"]);
        assert_eq!(
            a.value("--tier"),
            Err(ArgsError::MissingValue("--tier".into()))
        );
        // An error leaves the arguments as they were.
        assert_eq!(a, args(&["x", "--tier"]));
        // `--` ends the options: what follows it is not the value.
        let mut b = args(&["--tier", "--", "fast"]);
        assert_eq!(
            b.value("--tier"),
            Err(ArgsError::MissingValue("--tier".into()))
        );
    }

    // spec: none - phase plan E0, 2.2 (as changed in step B1): `Args::values`
    // takes every value of an option that may be given more than once, in
    // either form, in the order given; other arguments stay where they are.
    #[test]
    fn values_of_a_repeated_option_are_taken_in_order() {
        let mut a = args(&["--tree", "a", "x", "--tree=b", "--other", "--tree", "c"]);
        assert_eq!(
            a.values("--tree"),
            Ok(vec!["a".to_string(), "b".to_string(), "c".to_string()])
        );
        assert_eq!(a.values("--tree"), Ok(Vec::new()));
        assert_eq!(a.flag("--other"), Ok(true));
        assert_eq!(a.positional(), Ok(Some("x".into())));
        assert_eq!(a.finish(), Ok(()));
    }

    // spec: none - phase plan E0, 2.2 (as changed in step B1): `Args::values`.
    // An option standing last without its value is an error, which leaves
    // the arguments as they were; what follows `--` is never a value.
    #[test]
    fn values_with_one_missing_is_an_error() {
        let mut a = args(&["--tree", "a", "--tree"]);
        assert_eq!(
            a.values("--tree"),
            Err(ArgsError::MissingValue("--tree".into()))
        );
        assert_eq!(a, args(&["--tree", "a", "--tree"]));
        let mut b = args(&["--tree", "--", "a"]);
        assert_eq!(
            b.values("--tree"),
            Err(ArgsError::MissingValue("--tree".into()))
        );
    }

    // spec: none - phase plan E0, 2.2: `Args::value`. Twice is an error in
    // either form and in both.
    #[test]
    fn value_given_twice_is_an_error() {
        for words in [
            &["--tier", "a", "--tier", "b"][..],
            &["--tier=a", "--tier=b"][..],
            &["--tier", "a", "--tier=b"][..],
            &["--tier=a", "--tier", "b"][..],
        ] {
            let mut a = args(words);
            assert_eq!(
                a.value("--tier"),
                Err(ArgsError::Repeated("--tier".into())),
                "{words:?}"
            );
        }
    }

    // spec: none - phase plan E0, 2.2: `Args::value`. The value is the next
    // argument whatever it looks like: a negative number, or a word that
    // happens to equal the option's own name.
    #[test]
    fn value_is_the_next_argument_verbatim() {
        let mut a = args(&["--offset", "-3"]);
        assert_eq!(a.value("--offset"), Ok(Some("-3".into())));
        assert_eq!(a.finish(), Ok(()));
        let mut b = args(&["--name", "--name"]);
        assert_eq!(b.value("--name"), Ok(Some("--name".into())));
        assert_eq!(b.finish(), Ok(()));
    }

    // spec: none - phase plan E0, 2.2: `Args::positional` yields the
    // arguments in the order given, then `None`.
    #[test]
    fn positionals_come_in_order() {
        let mut a = args(&["one", "two"]);
        assert_eq!(a.positional(), Ok(Some("one".into())));
        assert_eq!(a.positional(), Ok(Some("two".into())));
        assert_eq!(a.positional(), Ok(None));
        assert_eq!(a.positional(), Ok(None));
    }

    // spec: none - phase plan E0, 2.2: "unknown arguments are errors". An
    // option nobody took is not handed out as a positional. A lone dash is
    // the conventional name of standard input and is positional.
    #[test]
    fn positional_refuses_an_untaken_option() {
        let mut a = args(&["--bogus", "x"]);
        assert_eq!(a.positional(), Err(ArgsError::Unknown("--bogus".into())));
        let mut b = args(&["-x"]);
        assert_eq!(b.positional(), Err(ArgsError::Unknown("-x".into())));
        let mut c = args(&["-"]);
        assert_eq!(c.positional(), Ok(Some("-".into())));
    }

    // spec: none - phase plan E0, 2.1: `cargo xtask linux --arch arm64 --
    // check --tier fast`: everything after `--` belongs to the inner command
    // and is handed out untouched.
    #[test]
    fn arguments_after_double_dash_are_positional_and_never_options() {
        let mut a = args(&["--arch", "arm64", "--", "check", "--tier", "fast", "--"]);
        assert_eq!(a.value("--tier"), Ok(None));
        assert_eq!(a.flag("--tier"), Ok(false));
        assert_eq!(a.value("--arch"), Ok(Some("arm64".into())));
        let mut rest = Vec::new();
        while let Some(word) = a.positional().unwrap() {
            rest.push(word);
        }
        assert_eq!(rest, ["check", "--tier", "fast", "--"]);
        assert_eq!(a.finish(), Ok(()));
    }

    // spec: none - phase plan E0, 2.1: positionals before `--` come before
    // those after it.
    #[test]
    fn positionals_before_double_dash_come_first() {
        let mut a = args(&["linux", "--", "check"]);
        assert_eq!(a.positional(), Ok(Some("linux".into())));
        assert_eq!(a.positional(), Ok(Some("check".into())));
        assert_eq!(a.positional(), Ok(None));
    }

    // spec: none - phase plan E0, 2.2: "unknown arguments are errors".
    // `finish` names the first argument that is left, option or not, before
    // or after `--`.
    #[test]
    fn finish_rejects_whatever_is_left() {
        assert_eq!(args(&[]).finish(), Ok(()));
        assert_eq!(
            args(&["--bogus", "x"]).finish(),
            Err(ArgsError::Unknown("--bogus".into()))
        );
        assert_eq!(
            args(&["extra"]).finish(),
            Err(ArgsError::Unknown("extra".into()))
        );
        assert_eq!(
            args(&["--", "inner"]).finish(),
            Err(ArgsError::Unknown("inner".into()))
        );
        // A bare `--` with nothing after it leaves nothing.
        assert_eq!(args(&["--"]).finish(), Ok(()));
        let mut a = args(&["--all", "extra"]);
        assert_eq!(a.flag("--all"), Ok(true));
        assert_eq!(a.finish(), Err(ArgsError::Unknown("extra".into())));
    }

    // spec: none - phase plan E0, section 2, conventions for every tool: an
    // error is one line of text for a person and names the argument.
    #[test]
    fn errors_name_the_argument() {
        assert_eq!(
            ArgsError::Unknown("--bogus".into()).to_string(),
            "unknown argument `--bogus`"
        );
        assert_eq!(
            ArgsError::MissingValue("--tier".into()).to_string(),
            "`--tier` needs a value"
        );
        assert_eq!(
            ArgsError::Repeated("--tier".into()).to_string(),
            "`--tier` is given more than once"
        );
        assert_eq!(
            ArgsError::UnexpectedValue("--all=yes".into()).to_string(),
            "`--all=yes`: this flag takes no value"
        );
    }
}
