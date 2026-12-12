//! Speak common arithmetic expressions in the client language. Unsupported
//! TeX returns null, which asks the reader to use the original formula.
use super::*;
use std::{iter::Peekable, str::Chars};

struct Reader<'a> {
    chars: Peekable<Chars<'a>>,
    ko: bool,
}
impl Reader<'_> {
    fn group(&mut self, depth: usize, braced: bool) -> Option<String> {
        if depth > 32 {
            return None;
        }
        let mut s = vec![];
        loop {
            while self.chars.peek().is_some_and(|c| c.is_whitespace()) {
                self.chars.next();
            }
            match self.chars.peek() {
                Some('}') if braced => {
                    self.chars.next();
                    break;
                }
                None if !braced => break,
                Some('}') | None => return None,
                _ => s.push(self.atom(depth + 1)?),
            }
        }
        Some(s.join(" "))
    }
    fn operand(&mut self, depth: usize) -> Option<String> {
        while self.chars.peek().is_some_and(|c| c.is_whitespace()) {
            self.chars.next();
        }
        self.atom(depth + 1)
    }
    fn atom(&mut self, depth: usize) -> Option<String> {
        if depth > 32 {
            return None;
        }
        let ch = self.chars.next()?;
        let ko = self.ko;
        let mut key = ch.to_string();
        if ch == '{' {
            return self.group(depth + 1, true);
        }
        if ch == '\\' {
            key.clear();
            while self.chars.peek().is_some_and(char::is_ascii_alphabetic) {
                key.push(self.chars.next()?);
            }
        }
        let word = |en: &str, kr: &str| if ko { kr.to_string() } else { en.to_string() };
        Some(match key.as_str() {
            "frac" | "dfrac" | "tfrac" => {
                let a = self.operand(depth)?;
                let b = self.operand(depth)?;
                if ko {
                    format!("{b}분의 {a}")
                } else {
                    format!("{a} over {b}")
                }
            }
            "sqrt" => format!(
                "{} {}",
                word("square root of", "루트"),
                self.operand(depth)?
            ),
            "^" => match self.operand(depth)?.as_str() {
                "2" => word("squared", "제곱"),
                "3" => word("cubed", "세제곱"),
                other => {
                    if ko {
                        format!("{other}승")
                    } else {
                        format!("to the power of {other}")
                    }
                }
            },
            "_" => format!("{} {}", word("sub", "아래 첨자"), self.operand(depth)?),
            "+" => word("plus", "더하기"),
            "-" => word("minus", "빼기"),
            "=" => word("equals", "는"),
            "times" | "cdot" | "*" => word("times", "곱하기"),
            "div" | "/" => word("divided by", "나누기"),
            "infty" => word("infinity", "무한대"),
            "sum" => word("sum", "합"),
            "int" => word("integral", "적분"),
            "pi" => word("pi", "파이"),
            "theta" => word("theta", "세타"),
            "le" | "leq" => word("less than or equal to", "이하"),
            "ge" | "geq" => word("greater than or equal to", "이상"),
            "left" | "right" => String::new(),
            "alpha" | "beta" | "gamma" | "delta" | "sigma" | "omega" | "sin" | "cos" | "tan"
            | "log" | "lim" => key,
            _ if ch.is_ascii_digit() => {
                while self
                    .chars
                    .peek()
                    .is_some_and(|c| c.is_ascii_digit() || *c == '.')
                {
                    key.push(self.chars.next()?);
                }
                key
            }
            _ if ch != '\\' && ch != '}' => key,
            _ => return None,
        })
    }
}
pub fn words(input: &Value) -> Result<Value> {
    let ko = required(input, "language")?.starts_with("ko");
    let expressions = input["formulas"].as_array().context("Missing formulas")?;
    ensure!(expressions.len() <= 1000, "Too many formulas");
    let list = expressions
        .iter()
        .map(|expr| {
            let mut reader = Reader {
                chars: expr["tex"].as_str()?.chars().peekable(),
                ko,
            };
            reader.group(0, false).filter(|s| !s.trim().is_empty())
        })
        .collect::<Vec<_>>();
    Ok(json!({"words":list}))
}
