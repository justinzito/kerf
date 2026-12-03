//! Typed values with arithmetic: `2*pi*10`, `125/2`, `(40-3)/2`, `-1.5`.
//! Numbers, + - * / and parentheses, `pi` (or π), and a number right before
//! `pi` or `(` multiplies (`2pi`, `3(4+1)`).

/// The value of `s`, or why it isn't one.
pub fn eval(s: &str) -> Result<f64, String> {
    let toks = tokens(s)?;
    if toks.is_empty() {
        return Err("nothing typed".into());
    }
    let mut p = Parser { toks: &toks, at: 0 };
    let v = p.sum()?;
    if p.at != toks.len() {
        return Err(format!("`{}` isn't a number", s.trim()));
    }
    if !v.is_finite() {
        return Err(format!("`{}` doesn't give a number", s.trim()));
    }
    Ok(v)
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum Tok {
    Num(f64),
    Op(char),
    Open,
    Close,
}

fn tokens(s: &str) -> Result<Vec<Tok>, String> {
    let mut out = Vec::new();
    let cs: Vec<char> = s.chars().collect();
    let mut i = 0;
    while i < cs.len() {
        let c = cs[i];
        // A degree sign is just decoration: `90°` is 90.
        if c.is_whitespace() || c == '°' {
            i += 1;
        } else if c.is_ascii_digit() || c == '.' {
            let start = i;
            while i < cs.len() && (cs[i].is_ascii_digit() || cs[i] == '.') {
                i += 1;
            }
            // 1e-3 style exponents.
            if i < cs.len() && (cs[i] == 'e' || cs[i] == 'E') && i + 1 < cs.len() && (cs[i + 1].is_ascii_digit() || cs[i + 1] == '-' || cs[i + 1] == '+') {
                i += 2;
                while i < cs.len() && cs[i].is_ascii_digit() {
                    i += 1;
                }
            }
            let t: String = cs[start..i].iter().collect();
            out.push(Tok::Num(t.parse().map_err(|_| format!("`{t}` isn't a number"))?));
        } else if c == 'π' {
            out.push(Tok::Num(std::f64::consts::PI));
            i += 1;
        } else if c.is_ascii_alphabetic() {
            let start = i;
            while i < cs.len() && cs[i].is_ascii_alphabetic() {
                i += 1;
            }
            let w: String = cs[start..i].iter().collect::<String>().to_ascii_lowercase();
            match w.as_str() {
                "pi" => out.push(Tok::Num(std::f64::consts::PI)),
                _ => return Err(format!("`{w}` isn't something I can calculate (try pi)")),
            }
        } else if matches!(c, '+' | '-' | '*' | '/' | '×') {
            out.push(Tok::Op(if c == '×' { '*' } else { c }));
            i += 1;
        } else if c == '(' {
            out.push(Tok::Open);
            i += 1;
        } else if c == ')' {
            out.push(Tok::Close);
            i += 1;
        } else {
            return Err(format!("`{c}` isn't something I can calculate"));
        }
    }
    // A number right before pi, a number or `(` multiplies: 2pi, 3(4+1), 2pi10.
    let mut joined: Vec<Tok> = Vec::with_capacity(out.len());
    for t in out {
        if let (Some(Tok::Num(_) | Tok::Close), Tok::Num(_) | Tok::Open) = (joined.last(), t) {
            joined.push(Tok::Op('*'));
        }
        joined.push(t);
    }
    Ok(joined)
}

struct Parser<'a> {
    toks: &'a [Tok],
    at: usize,
}

impl Parser<'_> {
    fn peek(&self) -> Option<Tok> {
        self.toks.get(self.at).copied()
    }

    fn sum(&mut self) -> Result<f64, String> {
        let mut v = self.product()?;
        while let Some(Tok::Op(op @ ('+' | '-'))) = self.peek() {
            self.at += 1;
            let r = self.product()?;
            v = if op == '+' { v + r } else { v - r };
        }
        Ok(v)
    }

    fn product(&mut self) -> Result<f64, String> {
        let mut v = self.unary()?;
        while let Some(Tok::Op(op @ ('*' | '/'))) = self.peek() {
            self.at += 1;
            let r = self.unary()?;
            v = if op == '/' { v / r } else { v * r };
        }
        Ok(v)
    }

    fn unary(&mut self) -> Result<f64, String> {
        match self.peek() {
            Some(Tok::Op('-')) => {
                self.at += 1;
                Ok(-self.unary()?)
            }
            Some(Tok::Op('+')) => {
                self.at += 1;
                self.unary()
            }
            _ => self.atom(),
        }
    }

    fn atom(&mut self) -> Result<f64, String> {
        match self.peek() {
            Some(Tok::Num(v)) => {
                self.at += 1;
                Ok(v)
            }
            Some(Tok::Open) => {
                self.at += 1;
                let v = self.sum()?;
                if self.peek() != Some(Tok::Close) {
                    return Err("a `(` isn't closed".into());
                }
                self.at += 1;
                Ok(v)
            }
            _ => Err("that isn't a complete calculation".into()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::f64::consts::PI;

    #[test]
    fn calculates() {
        let near = |s: &str, v: f64| assert!((eval(s).unwrap() - v).abs() < 1e-12, "{s}");
        near("12.5", 12.5);
        near("-3", -3.0);
        near("2*pi*10", 2.0 * PI * 10.0);
        near("2pi10", 2.0 * PI * 10.0);
        near("125/2", 62.5);
        near("(40-3)/2", 18.5);
        near("3(4+1)", 15.0);
        near("2 + 3 * 4", 14.0);
        near("-(2+3)", -5.0);
        near("1e-3", 0.001);
        near("π", PI);
        assert!(eval("").is_err());
        assert!(eval("2*").is_err());
        assert!(eval("(2").is_err());
        assert!(eval("abc").is_err());
        assert!(eval("1/0").is_err());
    }
}
