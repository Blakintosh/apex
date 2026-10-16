//! Field defaults of an asset type scraped from its deffile (C# `DeffileDefaults`), for evaluating GDT fields (a
//! GDT stores only values that differ from these). The script is not executed: each line's `AddEntry_*( … )` is
//! read for its default argument (or a `.SetDefaultValue( … )` after it), combos default to their first choice
//! (resolving `string x = "…"` variables), check boxes to 0/1, and vectors expand into their component keys. When an
//! entry is declared in several branches the last declaration wins. This reproduces the `material.awi` defaults APE
//! evaluates materials with.

use std::collections::HashMap;

use crate::loader::Source;
use crate::num::{Style, format_r, parse_double};
use crate::text::{decode_text, lines};

/// Defaults of `<type>.awi` in `source`; empty when the file is missing.
pub fn for_type(source: &dyn Source, type_name: &str) -> HashMap<String, String> {
    match source.read(&format!("{type_name}.awi")) {
        Some(bytes) => parse(&decode_text(&bytes)),
        None => HashMap::new(),
    }
}

/// Scrapes a deffile's text.
pub fn parse(text: &str) -> HashMap<String, String> {
    let mut vars: HashMap<String, String> = HashMap::new();
    let mut result = HashMap::new();
    for raw in lines(text) {
        let line = raw.trim();
        if line.starts_with("//") {
            continue;
        }
        if let Some((name, value)) = string_var(line) {
            vars.entry(name).or_insert(value);
        }
        let Some((kind, args, tail)) = entry_call(line) else { continue };
        let args = split_args(args);
        // Names built at run time ("cg" + Digit + "_x") can't be scraped.
        if args.is_empty() || !is_literal(&args[0]) {
            continue;
        }
        let name = trim_quotes(&args[0]).to_owned();
        let def = tail.and_then(set_default_value);
        let lit = |i: usize| args.get(i).is_some_and(|a| is_literal(a));
        let mut put = |k: &str, v: String| {
            result.insert(k.to_owned(), v);
        };
        match kind {
            "Color" if args.len() >= 5 => put(&name, args[1..5].iter().map(|a| num(a)).collect::<Vec<_>>().join(" ")),
            "Float" | "Int" if args.len() >= 2 => put(&name, num(&args[1])),
            "CheckBox" if args.len() >= 2 => put(&name, if args[1].trim() == "true" { "1" } else { "0" }.to_owned()),
            "Vector2" if args.len() >= 4 && lit(1) => {
                put(&name, num(&args[2]));
                put(trim_quotes(&args[1]), num(&args[3]));
            }
            "Vector3" if args.len() >= 6 && lit(1) && lit(2) => {
                put(&name, num(&args[3]));
                put(trim_quotes(&args[1]), num(&args[4]));
                put(trim_quotes(&args[2]), num(&args[5]));
            }
            "Vector4" if args.len() >= 8 && lit(1) && lit(2) && lit(3) => {
                put(&name, num(&args[4]));
                put(trim_quotes(&args[1]), num(&args[5]));
                put(trim_quotes(&args[2]), num(&args[6]));
                put(trim_quotes(&args[3]), num(&args[7]));
            }
            "Combo" if args.len() >= 2 => match &def {
                Some(d) => put(&name, d.clone()),
                None => {
                    let list = if args[1].starts_with('"') {
                        trim_quotes(&args[1]).to_owned()
                    } else {
                        vars.get(args[1].trim()).cloned().unwrap_or_default()
                    };
                    put(&name, list.split('|').next().unwrap_or("").trim().to_owned());
                }
            },
            "String" if args.len() >= 2 && lit(1) => put(&name, trim_quotes(&args[1]).to_owned()),
            _ => {}
        }
        if let Some(d) = def
            && kind != "Combo"
        {
            put(&name, d);
        }
    }
    result
}

/// A number as invariant "R" text; anything that isn't one stays as written (trimmed).
fn num(s: &str) -> String {
    let t = s.trim();
    parse_double(t, Style::Float).map_or_else(|| t.to_owned(), format_r)
}

/// `Trim('"')`: every leading and trailing quote.
fn trim_quotes(s: &str) -> &str {
    s.trim_matches('"')
}

/// A whole quoted literal: quotes at both ends and none between.
fn is_literal(arg: &str) -> bool {
    arg.len() >= 2 && arg.starts_with('"') && arg.ends_with('"') && arg[1..].find('"') == Some(arg.len() - 2)
}

fn is_word(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

/// Regex `string\s+(\w+)\s*=\s*"([^"]*)"`, first match in the line.
fn string_var(line: &str) -> Option<(String, String)> {
    let mut from = 0;
    while let Some(at) = line[from..].find("string") {
        let start = from + at;
        from = start + 1;
        let rest = &line[start + "string".len()..];
        let after_ws = rest.trim_start();
        if after_ws.len() == rest.len() {
            continue;
        }
        let name_len = after_ws.find(|c: char| !is_word(c)).unwrap_or(after_ws.len());
        if name_len == 0 {
            continue;
        }
        let name = &after_ws[..name_len];
        let Some(rest) = after_ws[name_len..].trim_start().strip_prefix('=') else { continue };
        let Some(rest) = rest.trim_start().strip_prefix('"') else { continue };
        let Some(close) = rest.find('"') else { continue };
        return Some((name.to_owned(), rest[..close].to_owned()));
    }
    None
}

/// Regex `AddEntry_(\w+)\s*\((.*?)\)\s*(\..*)?$`: the factory, its argument text (up to the first `)` after which
/// only white space or a `.` chain follows) and that chain.
fn entry_call(line: &str) -> Option<(&str, &str, Option<&str>)> {
    let mut from = 0;
    while let Some(at) = line[from..].find("AddEntry_") {
        let start = from + at + "AddEntry_".len();
        from = from + at + 1;
        let rest = &line[start..];
        let kind_len = rest.find(|c: char| !is_word(c)).unwrap_or(rest.len());
        if kind_len == 0 {
            continue;
        }
        let kind = &rest[..kind_len];
        let Some(args_start) = rest[kind_len..].trim_start().strip_prefix('(') else { continue };
        let mut search = 0;
        while let Some(close) = args_start[search..].find(')') {
            let close = search + close;
            let after = args_start[close + 1..].trim_start();
            if after.is_empty() {
                return Some((kind, &args_start[..close], None));
            }
            if after.starts_with('.') {
                return Some((kind, &args_start[..close], Some(after)));
            }
            search = close + 1;
        }
    }
    None
}

/// Regex `SetDefaultValue\(\s*"([^"]*)"\s*\)`, first match.
fn set_default_value(tail: &str) -> Option<String> {
    let mut from = 0;
    while let Some(at) = tail[from..].find("SetDefaultValue(") {
        let start = from + at + "SetDefaultValue(".len();
        from = start;
        let Some(rest) = tail[start..].trim_start().strip_prefix('"') else { continue };
        let Some(close) = rest.find('"') else { continue };
        if rest[close + 1..].trim_start().starts_with(')') {
            return Some(rest[..close].to_owned());
        }
    }
    None
}

/// Splits an argument list at top-level commas (outside quotes and parentheses), each trimmed.
fn split_args(s: &str) -> Vec<String> {
    let mut list = Vec::new();
    let (mut depth, mut start, mut quoted) = (0i32, 0usize, false);
    for (i, c) in s.char_indices() {
        match c {
            '"' => quoted = !quoted,
            '(' if !quoted => depth += 1,
            ')' if !quoted => depth -= 1,
            ',' if !quoted && depth == 0 => {
                list.push(s[start..i].trim().to_owned());
                start = i + 1;
            }
            _ => {}
        }
    }
    list.push(s[start..].trim().to_owned());
    list
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scrapes_defaults_like_the_render_data_reader() {
        let src = "string Blends = \"Replace|Add|Blend\";
                   // Asset.AddEntry_Float( \"skipped\", 9 ).SetTitle( \"T\" );
                   Asset.AddEntry_Float( \"alphaTest\", 0.50 ).SetTitle( \"A\" );
                   Asset.AddEntry_Int( \"count\", 3 ).SetTitle( \"T\" );
                   Asset.AddEntry_CheckBox( \"on\", true ).SetTitle( \"T\" );
                   Asset.AddEntry_CheckBox( \"off\", false ).SetTitle( \"T\" );
                   Asset.AddEntry_Color( \"tint\", 1, 0.5, 0, 1.0 ).SetTitle( \"T\" );
                   Asset.AddEntry_Vector3( \"x\", \"y\", \"z\", 1, 2e20, .5 ).SetTitle( \"T\" );
                   Asset.AddEntry_Combo( \"blend\", Blends ).SetTitle( \"T\" );
                   Asset.AddEntry_Combo( \"mode\", \" a | b \" ).SetTitle( \"T\" );
                   Asset.AddEntry_Combo( \"picked\", \"a|b\" ).SetDefaultValue( \"b\" );
                   Asset.AddEntry_String( \"name\", \"hello\" ).SetTitle( \"T\" );
                   Asset.AddEntry_String( \"over\", \"x\" ).SetDefaultValue( \"y\" );
                   Asset.AddEntry_Float( \"cg\" + Digit, 1 ).SetTitle( \"T\" );
                   Asset.AddEntry_Float( \"alphaTest\", 0.25 ).SetTitle( \"A\" );
                   Asset.AddEntry_Float( \"inner\", Max( 1, 2 ) ).SetTitle( \"T\" );
                   Asset.AddEntry_Float( \"bare\", 4 );
                   Asset.AddEntry_Float( \"open\", 4 )
";
        let d = parse(src);
        assert_eq!(d["alphaTest"], "0.25");
        assert_eq!(d["count"], "3");
        assert_eq!(d["on"], "1");
        assert_eq!(d["off"], "0");
        assert_eq!(d["tint"], "1 0.5 0 1");
        assert_eq!(d["x"], "1");
        assert_eq!(d["y"], "2E+20");
        assert_eq!(d["z"], "0.5");
        assert_eq!(d["blend"], "Replace");
        assert_eq!(d["mode"], "a");
        assert_eq!(d["picked"], "b");
        assert_eq!(d["name"], "hello");
        assert_eq!(d["over"], "y");
        assert_eq!(d["inner"], "Max( 1, 2 )");
        assert_eq!(d["open"], "4");
        // The C# regex needs the call to end the line or be followed by a `.` chain: a bare `…);` is not read.
        assert!(!d.contains_key("bare"));
        assert!(!d.contains_key("skipped"));
        assert_eq!(d.len(), 15);
    }

    #[test]
    fn regex_emulation() {
        assert_eq!(string_var("const string Foo = \"a|b\";"), Some(("Foo".into(), "a|b".into())));
        assert_eq!(string_var("string x = y;"), None);
        assert_eq!(entry_call("A.AddEntry_Float( \"a\", f(1) ) + 1"), None);
        assert_eq!(entry_call("A.AddEntry_Float( \"a\", f(1) ).X()"), Some(("Float", " \"a\", f(1) ", Some(".X()"))));
        assert_eq!(entry_call("A.AddEntry_Float(\"a\") ;"), None);
        assert_eq!(set_default_value(".SetDefaultValue( \"v\" ).Show()"), Some("v".into()));
        assert!(is_literal("\"a\""));
        assert!(!is_literal("\"a\" + \"b\""));
    }
}
