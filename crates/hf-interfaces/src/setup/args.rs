//! The command line of `harflow-setup`, with the argparse behaviour the Mac client relies on:
//! exact long options, `--opt=value`, `--`, repeated flags, mutual exclusion between `--status`
//! and `--uninstall`, and unrecognized arguments reported last. Unique-prefix abbreviations are
//! not accepted.
use hf_domain::ctl::text::py_repr;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Options {
    pub client: Vec<String>,
    pub desktop_config: Option<String>,
    pub dry_run: bool,
    pub status: bool,
    pub uninstall: bool,
    pub json: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Parsed {
    Help,
    Run(Options),
    /// The text after `harflow-setup: error: `.
    Usage(String),
}

enum Class<'a> {
    Positional,
    Unknown,
    Known {
        name: &'static str,
        explicit: Option<&'a str>,
    },
    /// `-h` followed by more text, which argparse reads as combined short flags.
    ShortHelp(&'a str),
}

const KNOWN: [&str; 8] = [
    "-h",
    "--help",
    "--client",
    "--desktop-config",
    "--dry-run",
    "--status",
    "--uninstall",
    "--json",
];

fn known(name: &str) -> Option<&'static str> {
    KNOWN.into_iter().find(|candidate| *candidate == name)
}

/// `^-\d+$|^-\d*\.\d+$`: a negative number is a value, not an option.
fn is_negative_number(token: &str) -> bool {
    let Some(rest) = token.strip_prefix('-') else {
        return false;
    };
    let digits = |text: &str| text.bytes().all(|b| b.is_ascii_digit());
    match rest.split_once('.') {
        None => !rest.is_empty() && digits(rest),
        Some((whole, fraction)) => digits(whole) && !fraction.is_empty() && digits(fraction),
    }
}

fn classify(token: &str) -> Class<'_> {
    if !token.starts_with('-') || token == "-" {
        return Class::Positional;
    }
    if let Some(name) = known(token) {
        return Class::Known {
            name,
            explicit: None,
        };
    }
    if let Some((name, explicit)) = token
        .split_once('=')
        .and_then(|(name, rest)| Some((known(name)?, rest)))
    {
        return Class::Known {
            name,
            explicit: Some(explicit),
        };
    }
    if !token.starts_with("--") && token.starts_with("-h") {
        return Class::ShortHelp(&token[2..]);
    }
    if is_negative_number(token) || token.contains(' ') {
        return Class::Positional;
    }
    Class::Unknown
}

fn ignored(explicit: &str) -> Parsed {
    Parsed::Usage(format!(
        "argument -h/--help: ignored explicit argument {}",
        py_repr(explicit)
    ))
}

/// `-h` plus trailing text: more `h` are more help requests, `=` starts an explicit argument that
/// help refuses, and any other letter still ends in help.
fn short_help(mut rest: &str) -> Parsed {
    loop {
        match rest.chars().next() {
            Some('h') => rest = &rest[1..],
            Some('=') => return ignored(&rest[1..]),
            _ => return Parsed::Help,
        }
    }
}

fn display(name: &str) -> &str {
    if name == "--help" || name == "-h" {
        "-h/--help"
    } else {
        name
    }
}

struct State {
    options: Options,
    extras: Vec<String>,
}

impl State {
    fn flag(&mut self, name: &str) -> Result<(), String> {
        let conflict = |other: &str| format!("argument {name}: not allowed with argument {other}");
        match name {
            "--dry-run" => self.options.dry_run = true,
            "--json" => self.options.json = true,
            "--status" if self.options.uninstall => return Err(conflict("--uninstall")),
            "--status" => self.options.status = true,
            "--uninstall" if self.options.status => return Err(conflict("--status")),
            _ => self.options.uninstall = true,
        }
        Ok(())
    }

    fn value(&mut self, name: &str, value: String) {
        if name == "--client" {
            self.options.client.push(value);
        } else {
            self.options.desktop_config = Some(value);
        }
    }
}

/// The value of an option that takes one: the explicit `=value`, else the next token if it is
/// not itself an option or `--`.
fn take_value(
    name: &str,
    explicit: Option<&str>,
    next: Option<&String>,
) -> Result<(String, usize), String> {
    if let Some(explicit) = explicit {
        return Ok((explicit.to_owned(), 0));
    }
    match next {
        Some(token) if token != "--" && matches!(classify(token), Class::Positional) => {
            Ok((token.clone(), 1))
        }
        _ => Err(format!("argument {name}: expected one argument")),
    }
}

fn known_option(
    state: &mut State,
    argv: &[String],
    at: usize,
    name: &'static str,
    explicit: Option<&str>,
) -> Result<Option<usize>, Parsed> {
    let usage = |message: String| Parsed::Usage(message);
    match name {
        "-h" | "--help" => match explicit {
            None => Err(Parsed::Help),
            Some(text) => Err(Parsed::Usage(format!(
                "argument {}: ignored explicit argument {}",
                display(name),
                py_repr(text)
            ))),
        },
        "--client" | "--desktop-config" => {
            let (value, used) = take_value(name, explicit, argv.get(at + 1)).map_err(usage)?;
            state.value(name, value);
            Ok(Some(at + 1 + used))
        }
        _ => {
            if let Some(text) = explicit {
                return Err(Parsed::Usage(format!(
                    "argument {name}: ignored explicit argument {}",
                    py_repr(text)
                )));
            }
            state.flag(name).map_err(usage)?;
            Ok(Some(at + 1))
        }
    }
}

/// Reads the arguments in order; help and the first error end the parse where argparse's would.
pub fn parse(argv: &[String]) -> Parsed {
    let mut state = State {
        options: Options::default(),
        extras: Vec::new(),
    };
    let mut at = 0;
    while at < argv.len() {
        let token = &argv[at];
        if token == "--" {
            state.extras.extend(argv[at..].iter().cloned());
            break;
        }
        match classify(token) {
            Class::Positional | Class::Unknown => {
                state.extras.push(token.clone());
                at += 1;
            }
            Class::ShortHelp(rest) => return short_help(rest),
            Class::Known { name, explicit } => {
                match known_option(&mut state, argv, at, name, explicit) {
                    Ok(next) => at = next.unwrap_or(at + 1),
                    Err(done) => return done,
                }
            }
        }
    }
    if state.extras.is_empty() {
        Parsed::Run(state.options)
    } else {
        Parsed::Usage(format!(
            "unrecognized arguments: {}",
            state.extras.join(" ")
        ))
    }
}

#[cfg(test)]
#[path = "args_tests.rs"]
mod tests;
