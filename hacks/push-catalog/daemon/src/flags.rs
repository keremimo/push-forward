//! flags, same rules as Go's flag package: one or two dashes, `-x v` and `-x=v`. words end with 2.

use std::ffi::{OsStr, OsString};
use std::os::unix::ffi::OsStrExt;
use std::path::PathBuf;

#[derive(Debug, PartialEq)]
pub enum Run {
    Version,
    Help,
    Once(Verb),
    Daemon {
        config: PathBuf,
        addr: Option<String>,
    },
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Verb {
    Repair,
    Suspend,
    Resume,
}

impl Verb {
    pub fn name(self) -> &'static str {
        match self {
            Verb::Repair => "repair",
            Verb::Suspend => "suspend",
            Verb::Resume => "resume",
        }
    }
}

/// args without program name. Err: exit code and text for stderr.
pub fn parse(args: &[OsString]) -> Result<Run, (i32, String)> {
    let wrong = |text: String| Err((2, text));
    let (mut version, mut verbs) = (false, [false; 3]);
    let (mut config, mut addr) = (OsString::from("hack.json"), OsString::new());
    let mut args = args.iter();
    while let Some(arg) = args.next() {
        let Some(flag) = arg.as_bytes().strip_prefix(b"-").filter(|f| !f.is_empty()) else {
            return wrong(format!("not a flag: {}", arg.display()));
        };
        let flag = flag.strip_prefix(b"-").unwrap_or(flag);
        if flag.is_empty() {
            // --: only words can follow
            match args.next() {
                Some(word) => return wrong(format!("not a flag: {}", word.display())),
                None => break,
            }
        }
        let (name, value) = match flag.iter().position(|b| *b == b'=') {
            Some(i) => (&flag[..i], Some(OsStr::from_bytes(&flag[i + 1..]))),
            None => (flag, None),
        };
        let switch = match name {
            b"h" | b"help" => return Ok(Run::Help),
            b"version" => &mut version,
            b"repair" => &mut verbs[0],
            b"suspend" => &mut verbs[1],
            b"resume" => &mut verbs[2],
            b"config" | b"addr" => {
                let Some(value) = value.or_else(|| args.next().map(OsString::as_os_str)) else {
                    return wrong(format!("flag needs a value: {}", arg.display()));
                };
                *(if name == b"config" {
                    &mut config
                } else {
                    &mut addr
                }) = value.into();
                continue;
            }
            _ => return wrong(format!("unknown flag: {}", arg.display())),
        };
        *switch = match value.map(OsStr::as_bytes) {
            None | Some(b"1" | b"t" | b"T" | b"true" | b"TRUE" | b"True") => true,
            Some(b"0" | b"f" | b"F" | b"false" | b"FALSE" | b"False") => false,
            _ => return wrong(format!("not true or false: {}", arg.display())),
        };
    }
    if version {
        return Ok(Run::Version);
    }
    let asked: Vec<Verb> = [Verb::Repair, Verb::Suspend, Verb::Resume]
        .into_iter()
        .zip(verbs)
        .filter_map(|(verb, on)| on.then_some(verb))
        .collect();
    match asked[..] {
        [] => Ok(Run::Daemon {
            config: config.into(),
            addr: (!addr.is_empty()).then(|| addr.to_string_lossy().into_owned()),
        }),
        [verb] => Ok(Run::Once(verb)),
        _ => {
            // they undo each other
            let names: Vec<_> = asked.iter().map(|v| v.name()).collect();
            let names = names.join(", ");
            Err((
                1,
                format!("use only one of -repair, -suspend, -resume (got {names})"),
            ))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(args: &[&str]) -> Result<Run, (i32, String)> {
        parse(&args.iter().map(OsString::from).collect::<Vec<_>>())
    }

    fn code(args: &[&str]) -> i32 {
        run(args).expect_err(&format!("{args:?}")).0
    }

    fn daemon(config: &str, addr: Option<&str>) -> Result<Run, (i32, String)> {
        Ok(Run::Daemon {
            config: config.into(),
            addr: addr.map(String::from),
        })
    }

    // main_test.go, TestPickVerb
    #[test]
    fn one_command_at_a_time() {
        assert_eq!(run(&[]), daemon("hack.json", None));
        assert_eq!(run(&["-repair"]), Ok(Run::Once(Verb::Repair)));
        assert_eq!(run(&["-suspend"]), Ok(Run::Once(Verb::Suspend)));
        assert_eq!(run(&["-resume"]), Ok(Run::Once(Verb::Resume)));
        let two = "use only one of -repair, -suspend, -resume (got suspend, resume)";
        assert_eq!(run(&["-resume", "-suspend"]), Err((1, two.into())));
        assert_eq!(code(&["-repair", "-suspend", "-resume"]), 1);
    }

    #[test]
    fn one_or_two_dashes_and_both_ways_to_give_a_value() {
        for a in [
            &["-config", "f"][..],
            &["--config", "f"],
            &["-config=f"],
            &["--config=f"],
        ] {
            assert_eq!(run(a), daemon("f", None), "{a:?}");
        }
        for a in [
            &["-addr", ":1"][..],
            &["--addr", ":1"],
            &["-addr=:1"],
            &["--addr=:1"],
        ] {
            assert_eq!(run(a), daemon("hack.json", Some(":1")), "{a:?}");
        }
        for a in ["--repair", "-repair=true", "-repair=1", "--repair=T"] {
            assert_eq!(run(&[a]), Ok(Run::Once(Verb::Repair)), "{a}");
        }
        assert_eq!(
            run(&["-repair=false", "-config=a=b", "-addr="]),
            daemon("a=b", None)
        );
        // a value may look like a flag, last one counts, -- ends the flags
        assert_eq!(
            run(&["-config", "-x", "-addr", "a", "-addr", "b", "--"]),
            daemon("-x", Some("b"))
        );
        assert_eq!(run(&["-repair", "-repair=0"]), daemon("hack.json", None));
    }

    #[test]
    fn version_and_help() {
        for a in [
            &["-version"][..],
            &["--version"],
            &["-version=true"],
            &["-version", "-repair"],
            &["-repair", "-resume", "-version"],
        ] {
            assert_eq!(run(a), Ok(Run::Version), "{a:?}");
        }
        for a in [
            &["-h"][..],
            &["--h"],
            &["-help"],
            &["--help"],
            &["-repair", "-h", "-x"],
        ] {
            assert_eq!(run(a), Ok(Run::Help), "{a:?}");
        }
    }

    // install.sh --repair knows an old program by the 2
    #[test]
    fn unknown_flags_end_with_2() {
        for a in [
            &["-x"][..],
            &["--unknown"],
            &["-repair", "-x"],
            &["-repairs"],
            &["-Repair"],
            &["-config"],
            &["-addr"],
            &["-repair=perhaps"],
            &["-repair="],
            &["---repair"],
            &["-=x"],
            &["-x", "-h"],
        ] {
            assert_eq!(code(a), 2, "{a:?}");
        }
    }

    // W16
    #[test]
    fn words_end_with_2() {
        for a in [
            &["word"][..],
            &["-"],
            &[""],
            &["repair"],
            &["-repair", "true"],
            &["-version", "x"],
            &["--", "-repair"],
        ] {
            assert_eq!(code(a), 2, "{a:?}");
        }
    }

    #[test]
    fn a_path_can_be_any_bytes() {
        let odd = OsStr::from_bytes(b"/data/\xff");
        let args = [OsString::from("-config"), odd.into()];
        assert_eq!(
            parse(&args),
            Ok(Run::Daemon {
                config: odd.into(),
                addr: None
            })
        );
        assert_eq!(parse(&[odd.into()]).unwrap_err().0, 2);
    }
}
