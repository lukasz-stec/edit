//! Code formatting (Code › Format File). For now: JSON pretty printing.
//!
//! The JSON formatter works on tokens, not on a parsed value, so the text keeps what a
//! parser would lose: key order, duplicate keys, numbers exactly as written
//! (`1.50`, `1e3`, huge integers), and the comments and trailing commas of JSONC files
//! (VS Code settings, tsconfig.json). The grammar is checked first: invalid JSON is
//! left alone and reported with its line.

#[derive(Clone, Copy, PartialEq, Debug)]
enum Kind {
    Open(char),
    Close(char),
    Colon,
    Comma,
    Str,
    Scalar,
    LineComment,
    BlockComment,
}

struct Tok<'a> {
    kind: Kind,
    text: &'a str,
    line: usize,
    /// A line break between this token and the one before (comments keep their own line).
    nl_before: bool,
}

fn lex(src: &str) -> Result<Vec<Tok<'_>>, String> {
    let b = src.as_bytes();
    let mut toks = vec![];
    let (mut i, mut line, mut nl) = (0, 1, false);
    // a byte-order mark is not part of the JSON
    if src.starts_with('\u{feff}') {
        i = 3;
    }
    while i < b.len() {
        let c = b[i];
        let start = i;
        let kind = match c {
            b'\n' => {
                line += 1;
                nl = true;
                i += 1;
                continue;
            }
            b' ' | b'\t' | b'\r' => {
                i += 1;
                continue;
            }
            b'{' | b'[' => {
                i += 1;
                Kind::Open(c as char)
            }
            b'}' | b']' => {
                i += 1;
                Kind::Close(c as char)
            }
            b':' => {
                i += 1;
                Kind::Colon
            }
            b',' => {
                i += 1;
                Kind::Comma
            }
            b'"' => {
                i += 1;
                loop {
                    match b.get(i) {
                        None | Some(b'\n') => return Err(format!("line {line}: unterminated string")),
                        Some(b'\\') => i += 2,
                        Some(b'"') => {
                            i += 1;
                            break;
                        }
                        _ => i += 1,
                    }
                }
                Kind::Str
            }
            b'/' if b.get(i + 1) == Some(&b'/') => {
                while i < b.len() && b[i] != b'\n' {
                    i += 1;
                }
                Kind::LineComment
            }
            b'/' if b.get(i + 1) == Some(&b'*') => {
                let Some(end) = src[i + 2..].find("*/") else {
                    return Err(format!("line {line}: unterminated comment"));
                };
                i += 2 + end + 2;
                Kind::BlockComment
            }
            _ => {
                while i < b.len() && !b" \t\r\n{}[]:,\"/".contains(&b[i]) {
                    i += 1;
                }
                if i == start {
                    return Err(format!("line {line}: unexpected `{}`", c as char));
                }
                Kind::Scalar
            }
        };
        let text = src[start..i].trim_end_matches('\r');
        toks.push(Tok { kind, text, line, nl_before: nl });
        line += text.matches('\n').count();
        nl = false;
    }
    Ok(toks)
}

fn scalar_ok(s: &str) -> bool {
    if matches!(s, "true" | "false" | "null") {
        return true;
    }
    // -?int(.frac)?(e[+-]?digits)?
    let s = s.strip_prefix('-').unwrap_or(s);
    let (mant, exp) = match s.find(['e', 'E']) {
        Some(p) => (&s[..p], Some(&s[p + 1..])),
        None => (s, None),
    };
    let (int, frac) = match mant.split_once('.') {
        Some((a, b)) => (a, Some(b)),
        None => (mant, None),
    };
    let digits = |d: &str| !d.is_empty() && d.bytes().all(|c| c.is_ascii_digit());
    digits(int)
        && (int == "0" || !int.starts_with('0'))
        && frac.map_or(true, digits)
        && exp.map_or(true, |e| digits(e.strip_prefix(['+', '-']).unwrap_or(e)))
}

/// Checks the token stream against the JSON grammar (comments and trailing commas allowed).
fn check(toks: &[Tok]) -> Result<(), String> {
    #[derive(PartialEq)]
    enum Want {
        Value,
        /// a value or the closing bracket (right after `[` or a comma in an array)
        ValueOrClose,
        KeyOrClose,
        Colon,
        CommaOrClose,
        End,
    }
    let mut stack: Vec<char> = vec![];
    let mut want = Want::Value;
    let mut last_line = 1;
    for t in toks.iter().filter(|t| !matches!(t.kind, Kind::LineComment | Kind::BlockComment)) {
        last_line = t.line;
        let bad = || Err(format!("line {}: unexpected `{}`", t.line, t.text.chars().take(20).collect::<String>()));
        let after_value = |stack: &Vec<char>| if stack.is_empty() { Want::End } else { Want::CommaOrClose };
        want = match (&want, t.kind) {
            (Want::Value | Want::ValueOrClose, Kind::Open('{')) => {
                stack.push('}');
                Want::KeyOrClose
            }
            (Want::Value | Want::ValueOrClose, Kind::Open(_)) => {
                stack.push(']');
                Want::ValueOrClose
            }
            (Want::Value | Want::ValueOrClose, Kind::Str) => after_value(&stack),
            (Want::Value | Want::ValueOrClose, Kind::Scalar) if scalar_ok(t.text) => after_value(&stack),
            (Want::KeyOrClose, Kind::Str) => Want::Colon,
            (Want::Colon, Kind::Colon) => Want::Value,
            (Want::CommaOrClose, Kind::Comma) => {
                if stack.last() == Some(&'}') {
                    Want::KeyOrClose
                } else {
                    Want::ValueOrClose
                }
            }
            (Want::CommaOrClose | Want::KeyOrClose | Want::ValueOrClose, Kind::Close(c)) if stack.last() == Some(&c) => {
                // `[,]` / `{,}`-style emptiness is caught because a comma needs a value before it
                stack.pop();
                after_value(&stack)
            }
            _ => return bad(),
        };
    }
    match want {
        Want::End => Ok(()),
        _ if toks.is_empty() => Err("the file is empty".into()),
        _ => Err(format!("line {last_line}: the JSON ends too early (missing `{}`?)", stack.last().copied().unwrap_or('"'))),
    }
}

/// Pretty-prints JSON with one value per line, indented by `indent`; every line after the
/// first also starts with `base` (the indentation of a selection's first line).
pub fn json(src: &str, indent: &str, base: &str) -> Result<String, String> {
    let toks = lex(src)?;
    check(&toks)?;
    let mut out = String::with_capacity(src.len() * 2);
    let mut depth = 0usize;
    let mut pending_nl = false;
    let newline = |out: &mut String, depth: usize| {
        let trimmed = out.trim_end_matches([' ', '\t']).len();
        out.truncate(trimmed);
        out.push('\n');
        out.push_str(base);
        for _ in 0..depth {
            out.push_str(indent);
        }
    };
    let mut i = 0;
    while i < toks.len() {
        let t = &toks[i];
        match t.kind {
            Kind::LineComment | Kind::BlockComment => {
                if out.is_empty() {
                } else if t.nl_before || pending_nl && t.kind == Kind::BlockComment {
                    newline(&mut out, depth);
                } else {
                    out.push(' '); // a comment at the end of a line stays there
                }
                out.push_str(t.text);
                pending_nl = pending_nl || t.kind == Kind::LineComment;
            }
            Kind::Close(_) => {
                depth = depth.saturating_sub(1);
                newline(&mut out, depth);
                out.push_str(t.text);
                pending_nl = false;
            }
            _ => {
                if pending_nl {
                    newline(&mut out, depth);
                    pending_nl = false;
                }
                match t.kind {
                    Kind::Open(o) => {
                        let close = if o == '{' { '}' } else { ']' };
                        if toks.get(i + 1).is_some_and(|n| n.kind == Kind::Close(close)) {
                            out.push(o); // empty: {} / []
                            out.push(close);
                            i += 1;
                        } else {
                            out.push(o);
                            depth += 1;
                            pending_nl = true;
                        }
                    }
                    Kind::Colon => out.push_str(": "),
                    Kind::Comma => {
                        out.push(',');
                        pending_nl = true;
                    }
                    _ => out.push_str(t.text),
                }
            }
        }
        i += 1;
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn json_pretty() {
        let src = r#"{"name":"edit","n":[1,2.50,-3e10],"empty":{},"list":[],"nested":{"a":[{"b":null}],"t":true}}"#;
        let want = "{\n  \"name\": \"edit\",\n  \"n\": [\n    1,\n    2.50,\n    -3e10\n  ],\n  \"empty\": {},\n  \"list\": [],\n  \"nested\": {\n    \"a\": [\n      {\n        \"b\": null\n      }\n    ],\n    \"t\": true\n  }\n}";
        assert_eq!(json(src, "  ", "").unwrap(), want);
        // formatting again changes nothing
        assert_eq!(json(want, "  ", "").unwrap(), want);
    }

    #[test]
    fn json_strings_and_scalars() {
        assert_eq!(json(r#"["a,b:{c}", "q\"x", "\\"]"#, "\t", "").unwrap(), "[\n\t\"a,b:{c}\",\n\t\"q\\\"x\",\n\t\"\\\\\"\n]");
        assert_eq!(json("123456789012345678901234567890", "  ", "").unwrap(), "123456789012345678901234567890");
        assert_eq!(json("\u{feff}{\"a\":1}", "  ", "").unwrap(), "{\n  \"a\": 1\n}");
    }

    #[test]
    fn jsonc_comments_and_trailing_commas() {
        let src = "// settings\n{\n\"a\": 1, // one\n/* block */\n\"b\": [2,],\n}";
        let want = "// settings\n{\n  \"a\": 1, // one\n  /* block */\n  \"b\": [\n    2,\n  ],\n}";
        assert_eq!(json(src, "  ", "").unwrap(), want);
    }

    #[test]
    fn json_errors() {
        assert!(json("{\"a\" 1}", "  ", "").unwrap_err().contains("line 1"));
        assert!(json("{\"a\": 1,\n\"b\": tru}", "  ", "").unwrap_err().contains("line 2"));
        assert!(json("[1, 2", "  ", "").unwrap_err().contains("ends too early"));
        assert!(json("[1]]", "  ", "").is_err());
        assert!(json("{\"a\": \"x}", "  ", "").unwrap_err().contains("unterminated"));
        assert!(json("[01]", "  ", "").is_err());
        assert!(json("{} {}", "  ", "").is_err()); // JSON Lines: one value only
        assert!(json("", "  ", "").is_err());
    }

    #[test]
    fn json_base_indent() {
        assert_eq!(json("{\"a\":1}", "  ", "    ").unwrap(), "{\n      \"a\": 1\n    }");
    }
}
