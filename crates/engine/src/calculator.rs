//! Small, bounded arithmetic evaluator. No dynamic code execution or eval.

use std::fmt;

const MAX_EXPR_BYTES: usize = 4_096;
const MAX_TOKENS: usize = 512;
const MAX_DEPTH: usize = 64;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CalcError {
    Empty,
    TooLarge,
    Syntax,
    DivisionByZero,
    NotFinite,
}

impl fmt::Display for CalcError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            CalcError::Empty => write!(f, "empty expression"),
            CalcError::TooLarge => write!(f, "expression is too large"),
            CalcError::Syntax => write!(f, "invalid expression"),
            CalcError::DivisionByZero => write!(f, "division by zero"),
            CalcError::NotFinite => write!(f, "result is not a finite number"),
        }
    }
}

impl std::error::Error for CalcError {}

#[derive(Debug, Clone, PartialEq)]
enum Token {
    Number(f64),
    Ident(String),
    Plus,
    Minus,
    Star,
    Slash,
    Percent,
    Caret,
    LParen,
    RParen,
    Comma,
}

fn tokenize(input: &str) -> Result<Vec<Token>, CalcError> {
    let chars: Vec<char> = input.chars().collect();
    let mut tokens = Vec::new();
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        if c.is_whitespace() {
            i += 1;
            continue;
        }
        if tokens.len() >= MAX_TOKENS {
            return Err(CalcError::TooLarge);
        }
        match c {
            '+' => {
                tokens.push(Token::Plus);
                i += 1;
            }
            '-' => {
                tokens.push(Token::Minus);
                i += 1;
            }
            '*' => {
                tokens.push(Token::Star);
                i += 1;
            }
            '/' => {
                tokens.push(Token::Slash);
                i += 1;
            }
            '%' => {
                tokens.push(Token::Percent);
                i += 1;
            }
            '^' => {
                tokens.push(Token::Caret);
                i += 1;
            }
            '(' => {
                tokens.push(Token::LParen);
                i += 1;
            }
            ')' => {
                tokens.push(Token::RParen);
                i += 1;
            }
            ',' => {
                tokens.push(Token::Comma);
                i += 1;
            }
            _ if c.is_ascii_digit() || c == '.' => {
                let start = i;
                if c == '0' && i + 1 < chars.len() && (chars[i + 1] == 'x' || chars[i + 1] == 'X') {
                    i += 2;
                    let hex_start = i;
                    while i < chars.len() && chars[i].is_ascii_hexdigit() {
                        i += 1;
                    }
                    if i == hex_start {
                        return Err(CalcError::Syntax);
                    }
                    let text: String = chars[hex_start..i].iter().collect();
                    let value = u64::from_str_radix(&text, 16).map_err(|_| CalcError::TooLarge)?;
                    tokens.push(Token::Number(value as f64));
                    continue;
                }
                let mut seen_dot = false;
                let mut seen_digit = false;
                while i < chars.len() {
                    let ch = chars[i];
                    if ch.is_ascii_digit() {
                        seen_digit = true;
                        i += 1;
                    } else if ch == '.' && !seen_dot {
                        seen_dot = true;
                        i += 1;
                    } else {
                        break;
                    }
                }
                if !seen_digit {
                    return Err(CalcError::Syntax);
                }
                if i < chars.len() && (chars[i] == 'e' || chars[i] == 'E') {
                    let mut j = i + 1;
                    if j < chars.len() && (chars[j] == '+' || chars[j] == '-') {
                        j += 1;
                    }
                    let digit_start = j;
                    while j < chars.len() && chars[j].is_ascii_digit() {
                        j += 1;
                    }
                    if j > digit_start {
                        i = j;
                    } else {
                        return Err(CalcError::Syntax);
                    }
                }
                let text: String = chars[start..i].iter().collect();
                let value: f64 = text.parse().map_err(|_| CalcError::Syntax)?;
                if !value.is_finite() {
                    return Err(CalcError::NotFinite);
                }
                tokens.push(Token::Number(value));
            }
            _ if c.is_ascii_alphabetic() || c == '_' => {
                let start = i;
                while i < chars.len() && (chars[i].is_ascii_alphanumeric() || chars[i] == '_') {
                    i += 1;
                }
                let ident: String = chars[start..i].iter().collect();
                tokens.push(Token::Ident(ident.to_ascii_lowercase()));
            }
            _ => return Err(CalcError::Syntax),
        }
    }
    Ok(tokens)
}

struct Parser {
    tokens: Vec<Token>,
    pos: usize,
    depth: usize,
}

impl Parser {
    fn new(tokens: Vec<Token>) -> Self {
        Self {
            tokens,
            pos: 0,
            depth: 0,
        }
    }

    fn peek(&self) -> Option<&Token> {
        self.tokens.get(self.pos)
    }

    fn next(&mut self) -> Option<Token> {
        let token = self.tokens.get(self.pos).cloned();
        if token.is_some() {
            self.pos += 1;
        }
        token
    }

    fn enter(&mut self) -> Result<(), CalcError> {
        self.depth += 1;
        if self.depth > MAX_DEPTH {
            Err(CalcError::TooLarge)
        } else {
            Ok(())
        }
    }

    fn leave(&mut self) {
        self.depth = self.depth.saturating_sub(1);
    }

    fn parse_expr(&mut self) -> Result<f64, CalcError> {
        self.enter()?;
        let mut value = self.parse_term()?;
        loop {
            match self.peek() {
                Some(Token::Plus) => {
                    self.next();
                    value += self.parse_term()?;
                }
                Some(Token::Minus) => {
                    self.next();
                    value -= self.parse_term()?;
                }
                _ => break,
            }
        }
        self.leave();
        Ok(value)
    }

    fn parse_term(&mut self) -> Result<f64, CalcError> {
        self.enter()?;
        let mut value = self.parse_power()?;
        loop {
            match self.peek() {
                Some(Token::Star) => {
                    self.next();
                    value *= self.parse_power()?;
                }
                Some(Token::Slash) => {
                    self.next();
                    let rhs = self.parse_power()?;
                    if rhs == 0.0 {
                        return Err(CalcError::DivisionByZero);
                    }
                    value /= rhs;
                }
                Some(Token::Percent) => {
                    self.next();
                    let rhs = self.parse_power()?;
                    if rhs == 0.0 {
                        return Err(CalcError::DivisionByZero);
                    }
                    value %= rhs;
                }
                _ => break,
            }
        }
        self.leave();
        Ok(value)
    }

    fn parse_power(&mut self) -> Result<f64, CalcError> {
        self.enter()?;
        let base = self.parse_unary()?;
        let result = if matches!(self.peek(), Some(Token::Caret)) {
            self.next();
            let exponent = self.parse_power()?;
            base.powf(exponent)
        } else {
            base
        };
        self.leave();
        Ok(result)
    }

    fn parse_unary(&mut self) -> Result<f64, CalcError> {
        self.enter()?;
        let result = match self.peek() {
            Some(Token::Plus) => {
                self.next();
                self.parse_unary()?
            }
            Some(Token::Minus) => {
                self.next();
                -self.parse_unary()?
            }
            _ => self.parse_primary()?,
        };
        self.leave();
        Ok(result)
    }

    fn parse_primary(&mut self) -> Result<f64, CalcError> {
        self.enter()?;
        let result = match self.next() {
            Some(Token::Number(value)) => Ok(value),
            Some(Token::Ident(name)) => self.parse_ident(name),
            Some(Token::LParen) => {
                let value = self.parse_expr()?;
                match self.next() {
                    Some(Token::RParen) => Ok(value),
                    _ => Err(CalcError::Syntax),
                }
            }
            _ => Err(CalcError::Syntax),
        };
        self.leave();
        result
    }

    fn parse_ident(&mut self, name: String) -> Result<f64, CalcError> {
        if matches!(self.peek(), Some(Token::LParen)) {
            self.next();
            let mut args = Vec::new();
            if matches!(self.peek(), Some(Token::RParen)) {
                self.next();
            } else {
                loop {
                    let arg = self.parse_expr()?;
                    args.push(arg);
                    if args.len() > 8 {
                        return Err(CalcError::TooLarge);
                    }
                    match self.next() {
                        Some(Token::Comma) => continue,
                        Some(Token::RParen) => break,
                        _ => return Err(CalcError::Syntax),
                    }
                }
            }
            apply_function(&name, &args)
        } else {
            match name.as_str() {
                "pi" => Ok(std::f64::consts::PI),
                "e" => Ok(std::f64::consts::E),
                "tau" => Ok(std::f64::consts::TAU),
                _ => Err(CalcError::Syntax),
            }
        }
    }
}

fn require_args(args: &[f64], expected: usize) -> Result<(), CalcError> {
    if args.len() == expected {
        Ok(())
    } else {
        Err(CalcError::Syntax)
    }
}

fn apply_function(name: &str, args: &[f64]) -> Result<f64, CalcError> {
    let value = match name {
        "sqrt" => {
            require_args(args, 1)?;
            args[0].sqrt()
        }
        "abs" => {
            require_args(args, 1)?;
            args[0].abs()
        }
        "ln" => {
            require_args(args, 1)?;
            args[0].ln()
        }
        "log" | "log10" => {
            require_args(args, 1)?;
            args[0].log10()
        }
        "exp" => {
            require_args(args, 1)?;
            args[0].exp()
        }
        "sin" => {
            require_args(args, 1)?;
            args[0].sin()
        }
        "cos" => {
            require_args(args, 1)?;
            args[0].cos()
        }
        "tan" => {
            require_args(args, 1)?;
            args[0].tan()
        }
        "asin" => {
            require_args(args, 1)?;
            args[0].asin()
        }
        "acos" => {
            require_args(args, 1)?;
            args[0].acos()
        }
        "atan" => {
            require_args(args, 1)?;
            args[0].atan()
        }
        "floor" => {
            require_args(args, 1)?;
            args[0].floor()
        }
        "ceil" => {
            require_args(args, 1)?;
            args[0].ceil()
        }
        "round" => {
            require_args(args, 1)?;
            args[0].round()
        }
        "min" => {
            require_args(args, 2)?;
            args[0].min(args[1])
        }
        "max" => {
            require_args(args, 2)?;
            args[0].max(args[1])
        }
        "pow" => {
            require_args(args, 2)?;
            args[0].powf(args[1])
        }
        "hypot" => {
            require_args(args, 2)?;
            args[0].hypot(args[1])
        }
        _ => return Err(CalcError::Syntax),
    };
    if value.is_nan() || value.is_infinite() {
        Err(CalcError::NotFinite)
    } else {
        Ok(value)
    }
}

/// Evaluate an arithmetic expression (without the leading `=`).
pub fn evaluate(expr: &str) -> Result<String, CalcError> {
    let trimmed = expr.trim();
    if trimmed.is_empty() {
        return Err(CalcError::Empty);
    }
    if trimmed.len() > MAX_EXPR_BYTES {
        return Err(CalcError::TooLarge);
    }
    let tokens = tokenize(trimmed)?;
    if tokens.is_empty() {
        return Err(CalcError::Empty);
    }
    let mut parser = Parser::new(tokens);
    let value = parser.parse_expr()?;
    if parser.pos != parser.tokens.len() {
        return Err(CalcError::Syntax);
    }
    if !value.is_finite() {
        return Err(CalcError::NotFinite);
    }
    format_result(value)
}

fn trim_float_text(text: String) -> String {
    if !text.contains('.') {
        return text;
    }
    let trimmed = text.trim_end_matches('0');
    let trimmed = trimmed.trim_end_matches('.');
    if trimmed.is_empty() || trimmed == "-" {
        "0".to_owned()
    } else {
        trimmed.to_owned()
    }
}

/// Format a finite result without noisy trailing zeroes or negative zero.
pub fn format_result(value: f64) -> Result<String, CalcError> {
    if !value.is_finite() {
        return Err(CalcError::NotFinite);
    }
    if value == 0.0 {
        return Ok("0".to_owned());
    }
    let abs = value.abs();
    if !(1e-6..1e15).contains(&abs) {
        let text = format!("{value:.10e}");
        let (mantissa, exponent) = text.split_once('e').ok_or(CalcError::NotFinite)?;
        let mantissa = trim_float_text(mantissa.to_owned());
        let exponent_number: i32 = exponent.parse().map_err(|_| CalcError::NotFinite)?;
        return Ok(format!("{mantissa}e{exponent_number}"));
    }
    let rounded = value.round();
    if (value - rounded).abs() <= 1e-9 * abs.max(1.0) {
        return Ok(format!("{rounded:.0}"));
    }
    let text = format!("{value:.10}");
    Ok(trim_float_text(
        text.trim_end_matches('0').trim_end_matches('.').to_owned(),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn basic_arithmetic() {
        assert_eq!(evaluate("2+2").unwrap(), "4");
        assert_eq!(evaluate("2 + 3 * 4").unwrap(), "14");
        assert_eq!(evaluate("(2 + 3) * 4").unwrap(), "20");
        assert_eq!(evaluate("10 / 4").unwrap(), "2.5");
        assert_eq!(evaluate("10 % 3").unwrap(), "1");
        assert_eq!(evaluate("-3 + 5").unwrap(), "2");
        assert_eq!(evaluate("--3").unwrap(), "3");
        assert_eq!(evaluate("2 ^ 10").unwrap(), "1024");
        assert_eq!(evaluate("2 ^ 3 ^ 2").unwrap(), "512");
        assert_eq!(evaluate("0.1 + 0.2").unwrap(), "0.3");
        assert_eq!(evaluate("1/3").unwrap(), "0.3333333333");
    }

    #[test]
    fn constants_and_functions() {
        assert_eq!(evaluate("sqrt(16)").unwrap(), "4");
        assert_eq!(evaluate("abs(-7)").unwrap(), "7");
        assert_eq!(evaluate("min(4, 9)").unwrap(), "4");
        assert_eq!(evaluate("max(4, 9)").unwrap(), "9");
        assert_eq!(evaluate("pow(2, 8)").unwrap(), "256");
        assert_eq!(evaluate("round(2.6)").unwrap(), "3");
        assert_eq!(evaluate("floor(2.9)").unwrap(), "2");
        assert_eq!(evaluate("ceil(2.1)").unwrap(), "3");
        assert!((evaluate("sin(pi/2)").unwrap().parse::<f64>().unwrap() - 1.0).abs() < 1e-9);
        assert_eq!(evaluate("0xff + 1").unwrap(), "256");
        assert_eq!(evaluate("1e3 + 1").unwrap(), "1001");
    }

    #[test]
    fn errors_are_reported_not_panics() {
        assert_eq!(evaluate("").unwrap_err(), CalcError::Empty);
        assert_eq!(evaluate("   ").unwrap_err(), CalcError::Empty);
        assert_eq!(evaluate("2+").unwrap_err(), CalcError::Syntax);
        assert_eq!(evaluate("2 + * 3").unwrap_err(), CalcError::Syntax);
        assert_eq!(evaluate("foo(2)").unwrap_err(), CalcError::Syntax);
        assert_eq!(evaluate("sqrt(1, 2)").unwrap_err(), CalcError::Syntax);
        assert_eq!(evaluate("1/0").unwrap_err(), CalcError::DivisionByZero);
        assert_eq!(evaluate("1%0").unwrap_err(), CalcError::DivisionByZero);
        assert_eq!(evaluate("sqrt(-1)").unwrap_err(), CalcError::NotFinite);
        assert_eq!(evaluate("ln(0)").unwrap_err(), CalcError::NotFinite);
        assert_eq!(evaluate("2^1024").unwrap_err(), CalcError::NotFinite);
        assert_eq!(evaluate("(1").unwrap_err(), CalcError::Syntax);
        assert_eq!(evaluate("1)").unwrap_err(), CalcError::Syntax);
        assert_eq!(evaluate("1..2").unwrap_err(), CalcError::Syntax);
    }

    #[test]
    fn bounds_are_enforced() {
        let deep = format!("{}1{}", "(".repeat(100), ")".repeat(100));
        assert!(evaluate(&deep).is_err());
        let long = "1+".repeat(3_000) + "1";
        assert_eq!(evaluate(&long).unwrap_err(), CalcError::TooLarge);
        let many_tokens = "1+".repeat(600) + "1";
        assert!(evaluate(&many_tokens).is_err());
    }

    #[test]
    fn formats_negative_zero_and_scientific() {
        assert_eq!(evaluate("-0").unwrap(), "0");
        assert_eq!(evaluate("-0.0").unwrap(), "0");
        assert!(evaluate("1e20").unwrap().contains('e'));
        assert!(evaluate("1e-8").unwrap().contains('e'));
        assert_eq!(format_result(f64::NAN).unwrap_err(), CalcError::NotFinite);
    }
}
