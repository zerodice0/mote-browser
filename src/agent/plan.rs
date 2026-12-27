use std::collections::BTreeMap;

use crate::page::Page;

use super::{Opts, Step, View, exec, snapshot};

const OPTIONAL: &str = "?";

pub fn step_from_args(args: &[String]) -> Result<Step, String> {
    let mut step = Step::default();
    let mut positional = false;
    let mut args = args.iter();
    while let Some(arg) = args.next() {
        if !positional && arg == "--" {
            positional = true;
            continue;
        }
        let raw = matches!(step.cmd.as_str(), "fill" | "type") && step.args.len() == 1
            || step.cmd == "eval" && step.args.is_empty();
        if !positional && !raw {
            let flag = arg
                .strip_prefix("--")
                .or_else(|| matches!(arg.as_str(), "-o" | "-t" | "-s" | "-n" | "-q").then(|| &arg[1..]));
            if let Some(flag) = flag {
                let (name, value) = flag.split_once('=').unwrap_or((flag, ""));
                if name.is_empty() || !name.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'-') {
                    return Err("Invalid flag name".into());
                }
                let takes_value =
                    matches!(name, "max" | "from" | "in" | "find" | "timeout" | "wait" | "o" | "save" | "t" | "s");
                let value = if takes_value && !flag.contains('=') {
                    args.next().ok_or_else(|| format!("{arg} needs a value"))?.clone()
                } else if takes_value || flag.contains('=') {
                    value.to_owned()
                } else {
                    "true".into()
                };
                step.flags.insert(name.to_owned(), value);
                continue;
            }
        }
        if step.cmd.is_empty() {
            if arg.is_empty() {
                return Err("Empty command; see mote help".into());
            }
            step.cmd = arg.clone();
        } else {
            step.args.push(arg.clone());
        }
    }
    if step.cmd.is_empty() {
        return Err("Missing command; see mote help".into());
    }
    Ok(step)
}

pub fn parse(text: &str, vars: &BTreeMap<String, String>) -> Result<Vec<Step>, String> {
    let mut steps = Vec::new();
    let mut args = Vec::new();
    let mut token = String::new();
    let mut expansions = Vec::new();
    let mut started = false;
    let mut quote = None;
    let mut optional = false;
    let mut line_start = true;
    let mut chars = text.char_indices().peekable();
    while let Some((_, c)) = chars.next() {
        if quote.is_none() {
            if line_start && c == '#' {
                while chars.peek().is_some_and(|&(_, ch)| ch != '\n') {
                    chars.next();
                }
                continue;
            }
            if c == ';' || c == '\n' || c.is_whitespace() {
                if started {
                    args.push(expand(std::mem::take(&mut token), &mut expansions, vars)?);
                    started = false;
                }
                if c == ';' || c == '\n' {
                    finish(&mut steps, &mut args, &mut optional)?;
                    line_start = c == '\n';
                }
                continue;
            }
            line_start = false;
            if c == '?' && !started && args.is_empty() && !optional {
                optional = true;
                continue;
            }
        }
        if Some(c) == quote {
            quote = None;
            continue;
        }
        if quote.is_none() && matches!(c, '\'' | '"') {
            quote = Some(c);
            started = true;
            continue;
        }
        if c == '\\' && quote != Some('\'') {
            let (_, next) = chars.peek().copied().ok_or("Trailing escape in plan")?;
            if quote.is_none() || matches!(next, '$' | '"' | '\\' | '\n') {
                chars.next();
                if next != '\n' {
                    token.push(next);
                    started = true;
                }
                continue;
            }
        }
        if c == '$'
            && quote != Some('\'')
            && let Some(&(start, next)) = chars.peek()
        {
            let name = if next == '{' {
                chars.next();
                let end = loop {
                    match chars.next() {
                        Some((end, '}')) => break end,
                        Some(_) => (),
                        None => return Err("Unclosed ${variable} in plan".into()),
                    }
                };
                let name = &text[start + 1..end];
                if !identifier(name) {
                    return Err(format!("Invalid variable name: {name}"));
                }
                Some(name)
            } else if ident_start(next) {
                chars.next();
                let mut end = start + next.len_utf8();
                while let Some(&(i, ch)) = chars.peek() {
                    if !ident_char(ch) {
                        break;
                    }
                    chars.next();
                    end = i + ch.len_utf8();
                }
                Some(&text[start..end])
            } else {
                None
            };
            if let Some(name) = name {
                expansions.push((token.len(), name));
                started = true;
                continue;
            }
        }
        token.push(c);
        started = true;
    }
    if quote.is_some() {
        return Err("Unclosed quote in plan".into());
    }
    if started {
        args.push(expand(token, &mut expansions, vars)?);
    }
    finish(&mut steps, &mut args, &mut optional)?;
    Ok(steps)
}

fn ident_start(c: char) -> bool {
    c.is_alphabetic() || c == '_'
}

fn ident_char(c: char) -> bool {
    ident_start(c) || c.is_numeric()
}

fn identifier(name: &str) -> bool {
    let mut chars = name.chars();
    chars.next().is_some_and(ident_start) && chars.all(ident_char)
}

fn expand(
    token: String,
    expansions: &mut Vec<(usize, &str)>,
    vars: &BTreeMap<String, String>,
) -> Result<String, String> {
    if expansions.is_empty() {
        return Ok(token);
    }
    let mut out = String::with_capacity(token.len());
    let mut from = 0;
    for (at, name) in expansions.drain(..) {
        let value = vars.get(name).ok_or_else(|| format!("Missing plan variable: {name}"))?;
        out.push_str(&token[from..at]);
        out.push_str(value);
        from = at;
    }
    out.push_str(&token[from..]);
    Ok(out)
}

fn finish(steps: &mut Vec<Step>, args: &mut Vec<String>, optional: &mut bool) -> Result<(), String> {
    if args.is_empty() {
        if *optional {
            return Err("Missing command after ?".into());
        }
        return Ok(());
    }
    let mut step = step_from_args(args).map_err(|err| format!("Step {}: {err}", steps.len() + 1))?;
    if std::mem::take(optional) {
        step.flags.insert(OPTIONAL.into(), "true".into());
    }
    args.clear();
    steps.push(step);
    Ok(())
}

pub fn run(p: &mut Page, v: &mut View, steps: &[Step]) -> Result<String, String> {
    if steps.is_empty() {
        return Err("No steps to run; supply a mote run plan".into());
    }
    let mut out = String::new();
    for (index, step) in steps.iter().enumerate() {
        let result = if step.cmd == "run" {
            Err("Nested run is not supported; list its steps here".into())
        } else if step.cmd == "open" && step.flags.contains_key("n") {
            Err("A plan stays in one tab; use mote open -n before running it".into())
        } else if step.cmd == "handoff" {
            Err("handoff prints its own result; run it by itself after the plan".into())
        } else {
            exec(p, v, step)
        };
        match result {
            Ok(text) => out = text,
            Err(err) if step.flags.contains_key(OPTIONAL) => {
                if index + 1 == steps.len() {
                    out = format!("Step {} skipped: {err}", index + 1);
                }
            }
            Err(err) => {
                let screen = snapshot(p, v, &Opts::default());
                return Err(format!("Step {} ({}): {err}\n{screen}", index + 1, super::clean(&step.cmd, 80)));
            }
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn splits_only_unquoted_separators_and_expands_after_tokenizing() {
        let vars = BTreeMap::from([(String::from("name"), String::from("A; reload\nB"))]);
        let steps =
            parse(" # comment\nfill 'textbox:User name' \"x${name}y\"; ?click button:Go\neval 'a; $name'", &vars)
                .unwrap();
        assert_eq!(steps.len(), 3);
        assert_eq!(steps[0].args, ["textbox:User name", "xA; reload\nBy"]);
        assert!(steps[1].flags.contains_key(OPTIONAL));
        assert_eq!(steps[2].args, ["a; $name"]);
        assert!(parse("fill e1 $missing", &vars).unwrap_err().contains("missing"));
        let vars = BTreeMap::from([("이름".into(), "Lee".into())]);
        assert_eq!(parse("fill e1 $이름", &vars).unwrap()[0].args[1], "Lee");
    }

    #[test]
    fn parses_global_flags_and_keeps_dash_prefixed_text() {
        let steps =
            parse("-t 2 fill e1 --literal --wait done -q; eval -; select e2 -- --all", &BTreeMap::new()).unwrap();
        assert_eq!(steps[0].args, ["e1", "--literal"]);
        assert_eq!(steps[0].flags["wait"], "done");
        assert_eq!(steps[0].flags["t"], "2");
        assert!(steps[0].flags.contains_key("q"));
        assert_eq!(steps[1].args, ["-"]);
        assert_eq!(steps[2].args, ["e2", "--all"]);
    }
}
