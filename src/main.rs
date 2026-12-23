// SPDX-License-Identifier: GPL-3.0-or-later
//! `sigmaos-calculator` — a safe arithmetic expression evaluator for SigmaOS.
//!
//! Usage:
//!   sigmaos-calculator 'EXPR'   evaluate one expression and print the result
//!   sigmaos-calculator          read expressions from stdin, one per line (REPL)
//!
//! Grammar (recursive descent, standard precedence):
//!   expr    := term (('+' | '-') term)*
//!   term    := factor (('*' | '/' | '%') factor)*
//!   factor  := unary ('^' factor)?        // right-associative power
//!   unary   := ('-' | '+') unary | primary
//!   primary := number | constant | call | '(' expr ')'
//!
//! Functions: sqrt sin cos tan asin acos atan ln log2 log10 exp abs floor
//!            ceil round pow min max
//! Constants: pi e tau
//! Numbers:   decimal with optional exponent (1.5e3, .5, 2.)
#![forbid(unsafe_code)]

use std::io::{BufRead, Write};
use std::process::ExitCode;

const VERSION: &str = "sigmaos-calculator 0.2.0";

const HELP: &str = "\
sigmaos-calculator — evaluate arithmetic expressions

Usage:
  sigmaos-calculator 'EXPR'    evaluate EXPR and print the result
  sigmaos-calculator           interactive mode: one expression per line
  sigmaos-calculator --version  print version
  sigmaos-calculator --help     print this help

Operators: + - * / % ^ ( )
Functions: sqrt sin cos tan asin acos atan ln log2 log10 exp abs
           floor ceil round pow min max
Constants: pi e tau

Examples:
  sigmaos-calculator '2 + 3 * 4'
  sigmaos-calculator 'sqrt(2) ^ 2'
  sigmaos-calculator 'pow(2, 10) + min(3, 7)'
";

// ---------- lexer ----------

#[derive(Debug, Clone, PartialEq)]
enum Tok {
    Num(f64),
    Ident(String),
    Op(char),
    LParen,
    RParen,
    Comma,
    Eof,
}

fn lex(src: &str) -> Result<Vec<Tok>, String> {
    let b = src.as_bytes();
    let mut i = 0;
    let mut out = Vec::new();
    while i < b.len() {
        let c = b[i] as char;
        match c {
            ' ' | '\t' => i += 1,
            '0'..='9' | '.' => {
                let start = i;
                let mut seen_digit = false;
                let mut seen_dot = false;
                while i < b.len() {
                    let d = b[i] as char;
                    if d.is_ascii_digit() {
                        seen_digit = true;
                        i += 1;
                    } else if d == '.' && !seen_dot {
                        seen_dot = true;
                        i += 1;
                    } else {
                        break;
                    }
                }
                // exponent
                if i < b.len() && (b[i] as char) == 'e' || (i < b.len() && (b[i] as char) == 'E') {
                    let mut j = i + 1;
                    if j < b.len() && (b[j] as char) == '+'
                        || (j < b.len() && (b[j] as char) == '-')
                    {
                        j += 1;
                    }
                    if j < b.len() && (b[j] as char).is_ascii_digit() {
                        i = j;
                        while i < b.len() && (b[i] as char).is_ascii_digit() {
                            i += 1;
                        }
                    }
                }
                if !seen_digit {
                    return Err(format!("invalid number at byte {}", start));
                }
                let text = &src[start..i];
                let v: f64 = text
                    .parse()
                    .map_err(|_| format!("invalid number '{}'", text))?;
                out.push(Tok::Num(v));
            }
            'a'..='z' | 'A'..='Z' | '_' => {
                let start = i;
                while i < b.len() {
                    let d = b[i] as char;
                    if d.is_ascii_alphanumeric() || d == '_' {
                        i += 1;
                    } else {
                        break;
                    }
                }
                out.push(Tok::Ident(src[start..i].to_string()));
            }
            '+' | '-' | '*' | '/' | '%' | '^' => {
                out.push(Tok::Op(c));
                i += 1;
            }
            '(' => {
                out.push(Tok::LParen);
                i += 1;
            }
            ')' => {
                out.push(Tok::RParen);
                i += 1;
            }
            ',' => {
                out.push(Tok::Comma);
                i += 1;
            }
            _ => return Err(format!("unexpected character '{}'", c)),
        }
    }
    out.push(Tok::Eof);
    Ok(out)
}

// ---------- parser / evaluator ----------

struct Parser {
    toks: Vec<Tok>,
    pos: usize,
}

impl Parser {
    fn peek(&self) -> &Tok {
        &self.toks[self.pos.min(self.toks.len() - 1)]
    }
    fn next(&mut self) -> Tok {
        let t = self.toks[self.pos.min(self.toks.len() - 1)].clone();
        if self.pos < self.toks.len() - 1 {
            self.pos += 1;
        }
        t
    }
    fn eat_op(&mut self, op: char) -> bool {
        if *self.peek() == Tok::Op(op) {
            self.next();
            true
        } else {
            false
        }
    }

    fn parse_expr(&mut self) -> Result<f64, String> {
        let mut v = self.parse_term()?;
        loop {
            if self.eat_op('+') {
                v += self.parse_term()?;
            } else if self.eat_op('-') {
                v -= self.parse_term()?;
            } else {
                return Ok(v);
            }
        }
    }

    fn parse_term(&mut self) -> Result<f64, String> {
        let mut v = self.parse_factor()?;
        loop {
            if self.eat_op('*') {
                v *= self.parse_factor()?;
            } else if self.eat_op('/') {
                let d = self.parse_factor()?;
                if d == 0.0 {
                    return Err("division by zero".into());
                }
                v /= d;
            } else if self.eat_op('%') {
                let d = self.parse_factor()?;
                if d == 0.0 {
                    return Err("division by zero (modulo)".into());
                }
                v %= d;
            } else {
                return Ok(v);
            }
        }
    }

    fn parse_factor(&mut self) -> Result<f64, String> {
        self.parse_unary()
    }

    // power := primary ('^' unary)?  — exponent binds tighter than unary
    // minus (bc convention: -2^2 = -4) and is right-associative.
    fn parse_power(&mut self) -> Result<f64, String> {
        let base = self.parse_primary()?;
        if self.eat_op('^') {
            let exp = self.parse_unary()?;
            Ok(base.powf(exp))
        } else {
            Ok(base)
        }
    }

    fn parse_unary(&mut self) -> Result<f64, String> {
        if self.eat_op('-') {
            Ok(-self.parse_unary()?)
        } else if self.eat_op('+') {
            self.parse_unary()
        } else {
            self.parse_power()
        }
    }

    fn parse_primary(&mut self) -> Result<f64, String> {
        match self.next() {
            Tok::Num(v) => Ok(v),
            Tok::LParen => {
                let v = self.parse_expr()?;
                match self.next() {
                    Tok::RParen => Ok(v),
                    _ => Err("expected ')'".into()),
                }
            }
            Tok::Ident(name) => self.parse_ident(name),
            Tok::Eof => Err("unexpected end of expression".into()),
            t => Err(format!("unexpected token {:?}", t)),
        }
    }

    fn parse_ident(&mut self, name: String) -> Result<f64, String> {
        // function call?
        if *self.peek() == Tok::LParen {
            self.next(); // '('
            let mut args = Vec::new();
            if *self.peek() != Tok::RParen {
                loop {
                    args.push(self.parse_expr()?);
                    if *self.peek() == Tok::Comma {
                        self.next();
                    } else {
                        break;
                    }
                }
            }
            if self.next() != Tok::RParen {
                return Err(format!("expected ')' after arguments to {}", name));
            }
            return call_fn(&name, &args);
        }
        // constant?
        match name.as_str() {
            "pi" => Ok(std::f64::consts::PI),
            "tau" => Ok(std::f64::consts::TAU),
            "e" => Ok(std::f64::consts::E),
            _ => Err(format!("unknown name '{}' (constants: pi, e, tau)", name)),
        }
    }
}

fn call_fn(name: &str, args: &[f64]) -> Result<f64, String> {
    let arity = |n: usize| -> Result<(), String> {
        if args.len() == n {
            Ok(())
        } else {
            Err(format!(
                "{} expects {} argument(s), got {}",
                name,
                n,
                args.len()
            ))
        }
    };
    let unary = |f: fn(f64) -> f64| -> Result<f64, String> {
        arity(1)?;
        Ok(f(args[0]))
    };
    match name {
        "sqrt" => unary(f64::sqrt),
        "sin" => unary(f64::sin),
        "cos" => unary(f64::cos),
        "tan" => unary(f64::tan),
        "asin" => unary(f64::asin),
        "acos" => unary(f64::acos),
        "atan" => unary(f64::atan),
        "ln" => unary(f64::ln),
        "log2" => unary(f64::log2),
        "log10" => unary(f64::log10),
        "exp" => unary(f64::exp),
        "abs" => unary(f64::abs),
        "floor" => unary(f64::floor),
        "ceil" => unary(f64::ceil),
        "round" => unary(f64::round),
        "pow" => {
            arity(2)?;
            Ok(args[0].powf(args[1]))
        }
        "min" => {
            arity(2)?;
            Ok(args[0].min(args[1]))
        }
        "max" => {
            arity(2)?;
            Ok(args[0].max(args[1]))
        }
        _ => Err(format!("unknown function '{}'", name)),
    }
}

fn eval(src: &str) -> Result<f64, String> {
    let toks = lex(src)?;
    let mut p = Parser { toks, pos: 0 };
    let v = p.parse_expr()?;
    if *p.peek() != Tok::Eof {
        return Err("trailing tokens after expression".into());
    }
    if v.is_nan() {
        return Err("result is not a number".into());
    }
    Ok(v)
}

fn fmt(v: f64) -> String {
    if v == v.trunc() && v.abs() < 1e15 {
        format!("{:.0}", v)
    } else {
        // trim trailing zeros for readability
        let s = format!("{:.10}", v);
        let s = s.trim_end_matches('0').trim_end_matches('.').to_string();
        s
    }
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.iter().any(|a| a == "--help" || a == "-h") {
        print!("{}", HELP);
        return ExitCode::SUCCESS;
    }
    if args.iter().any(|a| a == "--version" || a == "-V") {
        println!("{}", VERSION);
        return ExitCode::SUCCESS;
    }

    if !args.is_empty() {
        let src = args.join(" ");
        match eval(&src) {
            Ok(v) => {
                println!("{}", fmt(v));
                ExitCode::SUCCESS
            }
            Err(e) => {
                eprintln!("sigmaos-calculator: error: {}", e);
                ExitCode::FAILURE
            }
        }
    } else {
        // interactive REPL over stdin
        let stdin = std::io::stdin();
        let mut out = std::io::stdout();
        let _ = writeln!(out, "{} — type expressions, Ctrl-D to quit", VERSION);
        let _ = out.flush();
        for line in stdin.lock().lines() {
            let line = match line {
                Ok(l) => l,
                Err(_) => break,
            };
            let line = line.trim();
            if line.is_empty() || line == "quit" || line == "exit" {
                if line == "quit" || line == "exit" {
                    break;
                }
                continue;
            }
            match eval(line) {
                Ok(v) => {
                    let _ = writeln!(out, "{}", fmt(v));
                }
                Err(e) => {
                    let _ = writeln!(out, "error: {}", e);
                }
            }
            let _ = out.flush();
        }
        ExitCode::SUCCESS
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ok(src: &str) -> f64 {
        eval(src).unwrap()
    }

    #[test]
    fn arithmetic_precedence() {
        assert_eq!(ok("2 + 3 * 4"), 14.0);
        assert_eq!(ok("(2 + 3) * 4"), 20.0);
        assert_eq!(ok("10 - 4 - 3"), 3.0);
        assert_eq!(ok("20 / 4 / 5"), 1.0);
        assert_eq!(ok("17 % 5"), 2.0);
    }

    #[test]
    fn power_right_associative() {
        assert_eq!(ok("2 ^ 3 ^ 2"), 512.0); // 2^(3^2)=2^9
        assert_eq!(ok("-2 ^ 2"), -4.0); // bc convention: exponent binds tighter than unary minus
    }

    #[test]
    fn unary_and_parens() {
        assert_eq!(ok("--5"), 5.0);
        assert_eq!(ok("-(3 + 4)"), -7.0);
        assert_eq!(ok("+2.5"), 2.5);
    }

    #[test]
    fn functions_and_constants() {
        assert!((ok("sqrt(16)") - 4.0).abs() < 1e-9);
        assert!((ok("sin(0)")).abs() < 1e-9);
        assert!((ok("ln(e)") - 1.0).abs() < 1e-9);
        assert_eq!(ok("pow(2, 10)"), 1024.0);
        assert_eq!(ok("min(3, 7)"), 3.0);
        assert_eq!(ok("max(3, 7)"), 7.0);
        assert!((ok("pi") - std::f64::consts::PI).abs() < 1e-12);
    }

    #[test]
    fn errors_are_fail_fast() {
        assert!(eval("1 +").is_err());
        assert!(eval("(1 + 2").is_err());
        assert!(eval("1 / 0").is_err());
        assert!(eval("foo(1)").is_err());
        assert!(eval("1 2").is_err());
        assert!(eval("").is_err());
        assert!(eval("sqrt()").is_err());
    }

    #[test]
    fn fmt_trims() {
        assert_eq!(fmt(14.0), "14");
        assert_eq!(fmt(0.5), "0.5");
        assert_eq!(fmt(1.0 / 3.0), "0.3333333333");
    }
}
