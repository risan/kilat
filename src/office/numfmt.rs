//! Excel number format codes: parsed once, then applied to many values.

use super::sheet::MAX_CELL_TEXT;
use std::fmt::Write;

/// What Excel shows for a date that does not exist. It fills the cell; eight are enough here.
const INVALID_DATE: &str = "########";
/// Excel allows 255 characters.
const MAX_CODE: usize = 1024;

/// A code without what no real one has, so that it is cheap to keep and to compare.
pub(super) fn clamp_code(code: &str) -> &str {
    &code[..code.floor_char_boundary(MAX_CODE)]
}

pub struct NumberFormat {
    pub code: String,
    /// For numbers: positive, negative, zero, or as their conditions say.
    sections: Vec<Section>,
    /// For numbers that meet no condition.
    fallback: Section,
    text: Option<Section>,
}

#[derive(Clone, Copy, PartialEq)]
enum Kind {
    General,
    Number,
    Scientific,
    Fraction,
    Date,
}

struct Section {
    kind: Kind,
    condition: Option<(Compare, f64)>,
    tokens: Vec<Token>,
    /// Placeholders before and after the decimal point.
    integers: usize,
    decimals: usize,
    thousands: bool,
    /// The value is multiplied by ten to this power (percent signs, scaling commas).
    shift: i32,
    /// Digits of the fractional seconds.
    subseconds: usize,
    shows_seconds: bool,
    twelve_hours: bool,
}

#[derive(Clone, Copy, PartialEq)]
enum Compare {
    Less,
    LessEqual,
    Equal,
    NotEqual,
    GreaterEqual,
    Greater,
}

#[derive(Clone, PartialEq, Debug)]
enum Token {
    Literal(String),
    General,
    Text,
    /// `0`, `#` or `?`.
    Digit(char),
    Point,
    Comma,
    Percent,
    Exponent {
        plus: bool,
    },
    /// The slash with what follows: a fixed denominator, or the number of placeholders.
    Fraction {
        denominator: Option<u32>,
        width: usize,
    },
    Year(usize),
    Month(usize),
    Day(usize),
    Hour(usize),
    Minute(usize),
    Second(usize),
    SubSecond(usize),
    /// The texts before and after noon.
    AmPm(&'static str, &'static str),
    Elapsed(char, usize),
}

struct Date {
    year: i64,
    month: usize,
    day: i64,
    /// 0 is Sunday.
    weekday: usize,
}

const MONTHS: [&str; 12] = [
    "January",
    "February",
    "March",
    "April",
    "May",
    "June",
    "July",
    "August",
    "September",
    "October",
    "November",
    "December",
];
const DAYS: [&str; 7] = [
    "Sunday",
    "Monday",
    "Tuesday",
    "Wednesday",
    "Thursday",
    "Friday",
    "Saturday",
];

/// The code of a built-in format, as the US version of Excel has it.
pub fn builtin(id: u16) -> &'static str {
    match id {
        1 => "0",
        2 => "0.00",
        3 => "#,##0",
        4 => "#,##0.00",
        5 => "\"$\"#,##0_);(\"$\"#,##0)",
        6 => "\"$\"#,##0_);[Red](\"$\"#,##0)",
        7 => "\"$\"#,##0.00_);(\"$\"#,##0.00)",
        8 => "\"$\"#,##0.00_);[Red](\"$\"#,##0.00)",
        9 => "0%",
        10 => "0.00%",
        11 => "0.00E+00",
        12 => "# ?/?",
        13 => "# ??/??",
        14 | 27..=31 | 34..=36 | 50..=58 => "m/d/yyyy",
        15 => "d-mmm-yy",
        16 => "d-mmm",
        17 => "mmm-yy",
        18 => "h:mm AM/PM",
        19 => "h:mm:ss AM/PM",
        20 | 32 => "h:mm",
        21 | 33 => "h:mm:ss",
        22 => "m/d/yyyy h:mm",
        37 => "#,##0_);(#,##0)",
        38 => "#,##0_);[Red](#,##0)",
        39 => "#,##0.00_);(#,##0.00)",
        40 => "#,##0.00_);[Red](#,##0.00)",
        41 => "_(* #,##0_);_(* (#,##0);_(* \"-\"_);_(@_)",
        42 => "_(\"$\"* #,##0_);_(\"$\"* (#,##0);_(\"$\"* \"-\"_);_(@_)",
        43 => "_(* #,##0.00_);_(* (#,##0.00);_(* \"-\"??_);_(@_)",
        44 => "_(\"$\"* #,##0.00_);_(\"$\"* (#,##0.00);_(\"$\"* \"-\"??_);_(@_)",
        45 => "mm:ss",
        46 => "[h]:mm:ss",
        47 => "mm:ss.0",
        48 => "##0.0E+0",
        49 => "@",
        _ => "General",
    }
}

impl NumberFormat {
    pub fn parse(code: &str) -> NumberFormat {
        let shown: String = code.chars().take(MAX_CODE).collect();
        let mut sections: Vec<Section> = split_sections(&shown).into_iter().map(parse_section).collect();
        let last_is_text = sections
            .last()
            .is_some_and(|section| section.tokens.contains(&Token::Text));
        let text = if last_is_text || sections.len() > 3 {
            sections.truncate(4);
            sections.pop()
        } else {
            None
        };

        if sections.is_empty() || code.is_empty() {
            sections = vec![parse_section("General")];
        }

        NumberFormat {
            code: code.to_string(),
            sections,
            fallback: parse_section("General"),
            text,
        }
    }

    pub fn text(&self, text: &str) -> String {
        let Some(section) = &self.text else {
            return text.to_string();
        };

        let mut out = String::with_capacity(text.len());
        for token in &section.tokens {
            match token {
                // A code can ask for the text many times over.
                Token::Text if out.len() <= MAX_CELL_TEXT => out.push_str(text),
                Token::Literal(literal) => out.push_str(literal),
                _ => {}
            }
        }

        out
    }

    pub fn number(&self, value: f64, date1904: bool) -> String {
        if !value.is_finite() {
            return "#NUM!".to_string();
        }

        let (section, with_minus) = self.section_for(value);
        let mut out = String::new();
        let shows_digits = match section.kind {
            Kind::Date => {
                // A section for negative numbers shows them without their sign. Only the 1904 system
                // has negative times.
                let days = if with_minus && !date1904 {
                    value
                } else {
                    value.abs()
                };
                if with_minus && date1904 {
                    out.push('-');
                }

                write_date(section, days, date1904, &mut out);
                return out;
            }
            Kind::General => {
                write_general(section, value.abs(), &mut out);
                value != 0.0
            }
            Kind::Number => write_number(section, value.abs(), &mut out),
            Kind::Scientific => write_scientific(section, value.abs(), &mut out),
            Kind::Fraction => write_fraction(section, value.abs(), &mut out),
        };

        if with_minus && shows_digits {
            out.insert(0, '-');
        }

        out
    }

    /// The section for a number, and whether a minus sign goes before a negative one.
    fn section_for(&self, value: f64) -> (&Section, bool) {
        let first = &self.sections[0];
        let second = self.sections.get(1);
        let conditions = (first.condition, second.and_then(|section| section.condition));
        if conditions == (None, None) {
            return match (second, self.sections.get(2)) {
                (Some(negative), _) if value < 0.0 => (negative, false),
                (Some(_), Some(zero)) if value == 0.0 => (zero, false),
                _ => (first, value < 0.0),
            };
        }

        let matches = |section: &Section, implied: Compare| {
            let (compare, limit) = section.condition.unwrap_or((implied, 0.0));
            compare.test(value, limit)
        };
        let chosen = match second {
            _ if matches(first, Compare::Greater) => first,
            Some(second) if matches(second, Compare::Less) => second,
            Some(second) => match (conditions, self.sections.get(2)) {
                ((Some(_), Some(_)), Some(third)) => third,
                _ => second,
            },
            None => &self.fallback,
        };
        // Such a section says itself how to show the sign.
        let only_negative = matches!(chosen.condition, Some((Compare::Less | Compare::LessEqual, 0.0)));

        (chosen, value < 0.0 && !only_negative)
    }
}

impl Compare {
    fn test(self, value: f64, limit: f64) -> bool {
        match self {
            Compare::Less => value < limit,
            Compare::LessEqual => value <= limit,
            Compare::Equal => value == limit,
            Compare::NotEqual => value != limit,
            Compare::GreaterEqual => value >= limit,
            Compare::Greater => value > limit,
        }
    }
}

fn split_sections(code: &str) -> Vec<&str> {
    let mut sections = Vec::new();
    let mut start = 0;
    let mut quoted = false;
    let mut bracket = false;
    let mut chars = code.char_indices();
    while let Some((at, char)) = chars.next() {
        match char {
            '"' => quoted = !quoted,
            _ if quoted => {}
            '[' => bracket = true,
            ']' => bracket = false,
            '\\' | '_' | '*' => {
                chars.next();
            }
            ';' if !bracket => {
                sections.push(&code[start..at]);
                start = at + 1;
            }
            _ => {}
        }
    }

    sections.push(&code[start..]);
    sections
}

fn parse_section(code: &str) -> Section {
    let chars: Vec<char> = code.chars().collect();
    let mut tokens = Vec::new();
    let mut condition = None;
    let mut at = 0;
    while at < chars.len() {
        let char = chars[at];
        at += 1;
        match char {
            '"' => {
                let end = chars[at..]
                    .iter()
                    .position(|c| *c == '"')
                    .map_or(chars.len(), |len| at + len);
                literal(&mut tokens, chars[at..end].iter().collect());
                at = end + 1;
            }
            '\\' => {
                literal(&mut tokens, chars.get(at).into_iter().collect());
                at += 1;
            }
            '_' => {
                literal(&mut tokens, " ".to_string());
                at += 1;
            }
            '*' => {
                // The fill needs the cell width; one space keeps a currency sign apart.
                if chars.get(at) == Some(&' ') {
                    literal(&mut tokens, " ".to_string());
                }

                at += 1;
            }
            '[' => {
                let end = chars[at..]
                    .iter()
                    .position(|c| *c == ']')
                    .map_or(chars.len(), |len| at + len);
                let content: String = chars[at..end].iter().collect();
                at = end + 1;
                match parse_bracket(&content) {
                    Bracket::Token(token) => tokens.push(token),
                    Bracket::Condition(compare, limit) => condition = Some((compare, limit)),
                    Bracket::Ignored => {}
                }
            }
            '0' | '#' | '?' => tokens.push(Token::Digit(char)),
            '.' => tokens.push(Token::Point),
            ',' => tokens.push(Token::Comma),
            '%' => tokens.push(Token::Percent),
            '@' => tokens.push(Token::Text),
            '/' if matches!(tokens.last(), Some(Token::Digit(_))) => {
                let end = chars[at..]
                    .iter()
                    .position(|c| !matches!(c, '0'..='9' | '#' | '?'))
                    .map_or(chars.len(), |len| at + len);
                let denominator: String = chars[at..end].iter().collect();
                if end == at {
                    literal(&mut tokens, "/".to_string());
                } else {
                    let fixed = denominator.parse().ok().filter(|value| *value > 0);
                    tokens.push(Token::Fraction {
                        denominator: fixed,
                        width: end - at,
                    });
                }

                at = end;
            }
            'E' | 'e' if matches!(chars.get(at), Some('+' | '-')) => {
                tokens.push(Token::Exponent {
                    plus: chars[at] == '+',
                });
                at += 1;
            }
            'G' | 'g' if starts_with(&chars[at - 1..], "general") => {
                tokens.push(Token::General);
                at += 6;
            }
            'A' | 'a' if starts_with(&chars[at - 1..], "am/pm") => {
                tokens.push(Token::AmPm("AM", "PM"));
                at += 4;
            }
            'A' | 'a' if starts_with(&chars[at - 1..], "a/p") => {
                tokens.push(if char == 'a' {
                    Token::AmPm("a", "p")
                } else {
                    Token::AmPm("A", "P")
                });
                at += 2;
            }
            'y' | 'Y' | 'm' | 'M' | 'd' | 'D' | 'h' | 'H' | 's' | 'S' | 'e' | 'E' | 'a' | 'A' => {
                let kind = char.to_ascii_lowercase();
                let more = chars[at..]
                    .iter()
                    .take_while(|c| c.to_ascii_lowercase() == kind)
                    .count();
                at += more;
                tokens.push(match kind {
                    'y' => Token::Year(more + 1),
                    'm' => Token::Month(more + 1),
                    'h' => Token::Hour(more + 1),
                    's' => Token::Second(more + 1),
                    'e' => Token::Year(4),
                    // Weekday names of the East Asian versions.
                    'a' => Token::Day((more + 1).clamp(3, 4)),
                    _ => Token::Day(more + 1),
                });
            }
            _ => literal(&mut tokens, char.to_string()),
        }
    }

    finish_section(tokens, condition)
}

fn starts_with(chars: &[char], word: &str) -> bool {
    let mut chars = chars.iter();
    word.chars().all(|expected| {
        chars
            .next()
            .is_some_and(|char| char.to_ascii_lowercase() == expected)
    })
}

fn literal(tokens: &mut Vec<Token>, text: String) {
    if let Some(Token::Literal(last)) = tokens.last_mut() {
        last.push_str(&text);
        return;
    }

    tokens.push(Token::Literal(text));
}

enum Bracket {
    Token(Token),
    Condition(Compare, f64),
    Ignored,
}

fn parse_bracket(content: &str) -> Bracket {
    if let Some(currency) = content.strip_prefix('$') {
        let symbol = currency.split('-').next().unwrap_or("");
        return Bracket::Token(Token::Literal(symbol.to_string()));
    }

    let compares = [
        ("<=", Compare::LessEqual),
        (">=", Compare::GreaterEqual),
        ("<>", Compare::NotEqual),
        ("<", Compare::Less),
        (">", Compare::Greater),
        ("=", Compare::Equal),
    ];
    for (sign, compare) in compares {
        if let Some(limit) = content.strip_prefix(sign) {
            return match limit.trim().parse() {
                Ok(limit) => Bracket::Condition(compare, limit),
                Err(_) => Bracket::Ignored,
            };
        }
    }

    let lower = content.to_ascii_lowercase();
    match lower.chars().next() {
        Some(unit @ ('h' | 'm' | 's')) if lower.chars().all(|char| char == unit) => {
            Bracket::Token(Token::Elapsed(unit, lower.len()))
        }
        // Colours, [DBNum1] and the like.
        _ => Bracket::Ignored,
    }
}

fn finish_section(tokens: Vec<Token>, condition: Option<(Compare, f64)>) -> Section {
    let kind = section_kind(&tokens);
    let mut section = Section {
        kind,
        condition,
        tokens,
        integers: 0,
        decimals: 0,
        thousands: false,
        shift: 0,
        subseconds: 0,
        shows_seconds: false,
        twelve_hours: false,
    };

    match kind {
        Kind::Date => finish_date(&mut section),
        Kind::General => {
            for token in &mut section.tokens {
                plain_literal(token);
            }
        }
        _ => finish_number(&mut section),
    }

    section
}

fn section_kind(tokens: &[Token]) -> Kind {
    let mut kind = Kind::Number;
    for token in tokens {
        match token {
            Token::General => return Kind::General,
            Token::Year(_)
            | Token::Month(_)
            | Token::Day(_)
            | Token::Hour(_)
            | Token::Second(_)
            | Token::AmPm(..)
            | Token::Elapsed(..) => return Kind::Date,
            Token::Exponent { .. } => kind = Kind::Scientific,
            Token::Fraction { .. } if kind == Kind::Number => kind = Kind::Fraction,
            _ => {}
        }
    }

    kind
}

/// Turns a token that has no meaning in its section into the text it was written as.
fn plain_literal(token: &mut Token) {
    let text = match token {
        Token::Digit(char) => char.to_string(),
        Token::Point => ".".to_string(),
        Token::Comma => ",".to_string(),
        Token::Percent => "%".to_string(),
        Token::Fraction { denominator, width } => {
            let digits = denominator.map_or_else(|| "?".repeat(*width), |value| value.to_string());
            format!("/{digits}")
        }
        Token::Exponent { plus } => if *plus { "E+" } else { "E-" }.to_string(),
        _ => return,
    };

    *token = Token::Literal(text);
}

fn finish_date(section: &mut Section) {
    let mut result: Vec<Token> = Vec::with_capacity(section.tokens.len());
    let mut last_is_hour = false;
    let mut seen_seconds = false;
    let tokens = std::mem::take(&mut section.tokens);
    let has_elapsed = tokens.iter().any(|token| matches!(token, Token::Elapsed(..)));
    let mut index = 0;
    while index < tokens.len() {
        let mut token = tokens[index].clone();
        index += 1;
        match token {
            Token::Month(width) if width <= 2 => {
                let next = tokens[index..].iter().find(|token| is_date_part(token));
                if last_is_hour
                    || has_elapsed
                    || matches!(next, Some(Token::Second(_) | Token::Elapsed('s', _)))
                {
                    token = Token::Minute(width);
                }

                last_is_hour = false;
            }
            Token::Hour(_) | Token::Elapsed('h', _) => last_is_hour = true,
            Token::Second(_) | Token::Elapsed('s', _) => {
                last_is_hour = false;
                seen_seconds = true;
            }
            Token::Year(_) | Token::Day(_) | Token::Month(_) | Token::Elapsed(..) => last_is_hour = false,
            Token::AmPm(..) => section.twelve_hours = true,
            Token::Point if seen_seconds => {
                let zeros = tokens[index..]
                    .iter()
                    .take_while(|token| **token == Token::Digit('0'))
                    .count();
                if zeros > 0 {
                    index += zeros;
                    section.subseconds = zeros.min(3);
                    token = Token::SubSecond(zeros.min(3));
                }
            }
            _ => {}
        }

        plain_literal(&mut token);
        result.push(token);
    }

    section.shows_seconds = seen_seconds;
    section.tokens = result;
}

fn is_date_part(token: &Token) -> bool {
    matches!(
        token,
        Token::Year(_)
            | Token::Month(_)
            | Token::Day(_)
            | Token::Hour(_)
            | Token::Second(_)
            | Token::Elapsed(..)
    )
}

fn finish_number(section: &mut Section) {
    let tokens = std::mem::take(&mut section.tokens);
    let mut seen_point = false;
    let mut in_exponent = false;
    let mut after_digit = false;
    for (index, token) in tokens.iter().enumerate() {
        let mut token = token.clone();
        match token {
            Token::Digit(_) => {
                after_digit = true;
                match (in_exponent, seen_point) {
                    (true, _) => {}
                    (false, true) => section.decimals += 1,
                    (false, false) => section.integers += 1,
                }
            }
            Token::Comma if after_digit => {
                // A comma between digits groups thousands; after the last digit it divides by 1000.
                let next = tokens[index..].iter().find(|token| **token != Token::Comma);
                if matches!(next, Some(Token::Digit(_))) && !seen_point {
                    section.thousands = true;
                } else {
                    section.shift -= 3;
                }

                continue;
            }
            Token::Point if !seen_point && !in_exponent => seen_point = true,
            Token::Exponent { .. } if !in_exponent => in_exponent = true,
            Token::Percent => {
                section.shift += 2;
                after_digit = false;
                plain_literal(&mut token);
            }
            Token::Text | Token::Fraction { .. } => {}
            _ => {
                after_digit = false;
                plain_literal(&mut token);
            }
        }

        section.tokens.push(token);
    }
}

/// The 15 digits that Excel keeps of a number: 0.d1d2d3... * 10^point.
struct Decimal {
    digits: Vec<u8>,
    point: i32,
}

impl Decimal {
    /// `value` is finite and not negative.
    fn new(value: f64) -> Decimal {
        let text = format!("{value:.14e}");
        let (mantissa, exponent) = text.split_once('e').unwrap_or((&text, "0"));
        let digits = mantissa
            .bytes()
            .filter(u8::is_ascii_digit)
            .map(|digit| digit - b'0')
            .collect();
        let mut decimal = Decimal {
            digits,
            point: exponent.parse().unwrap_or(0) + 1,
        };
        decimal.trim();

        decimal
    }

    fn trim(&mut self) {
        while self.digits.last() == Some(&0) {
            self.digits.pop();
        }

        if self.digits.is_empty() {
            self.point = 0;
        }
    }

    fn is_zero(&self) -> bool {
        self.digits.is_empty()
    }

    /// Rounds half up to `decimals` digits after the point.
    fn round(&mut self, decimals: usize) {
        let keep = i64::from(self.point) + decimals as i64;
        if keep >= self.digits.len() as i64 {
            return;
        }

        if keep < 0 {
            self.digits.clear();
            self.trim();
            return;
        }

        let keep = keep as usize;
        let up = self.digits[keep] >= 5;
        self.digits.truncate(keep);
        if up {
            while self.digits.last() == Some(&9) {
                self.digits.pop();
            }

            match self.digits.last_mut() {
                Some(digit) => *digit += 1,
                None => {
                    self.digits.push(1);
                    self.point += 1;
                }
            }
        }

        self.trim();
    }

    /// The digits before the point, empty for zero.
    fn integer(&self) -> String {
        let digit = |index: i32| char::from(b'0' + self.digits.get(index as usize).copied().unwrap_or(0));
        (0..self.point.max(0)).map(digit).collect()
    }

    fn decimal_count(&self) -> usize {
        (self.digits.len() as i64 - i64::from(self.point)).max(0) as usize
    }

    /// The digit at `index` after the point.
    fn decimal(&self, index: usize) -> char {
        let digit = usize::try_from(i64::from(self.point) + index as i64).ok();
        let digit = digit
            .and_then(|index| self.digits.get(index))
            .copied()
            .unwrap_or(0);

        char::from(b'0' + digit)
    }

    fn plain(&self) -> String {
        let mut text = self.integer();
        if text.is_empty() {
            text.push('0');
        }

        if self.decimal_count() > 0 {
            text.push('.');
            text.extend((0..self.decimal_count()).map(|index| self.decimal(index)));
        }

        text
    }
}

/// Excel shows at most 11 characters in a cell without a format, the sign not counted.
fn general(value: f64) -> String {
    let mut decimal = Decimal::new(value);
    if decimal.is_zero() {
        return "0".to_string();
    }

    let exponent = decimal.point - 1;
    if (0..=10).contains(&exponent) {
        decimal.round((9 - exponent).max(0) as usize);
        if decimal.point <= 11 {
            return decimal.plain();
        }
    } else if (-4..0).contains(&exponent) {
        decimal.round(9);
        return decimal.plain();
    } else if (-9..-4).contains(&exponent) && decimal.decimal_count() <= 9 {
        return decimal.plain();
    }

    let mut exponent = decimal.point - 1;
    decimal.point = 1;
    decimal.round(5);
    if decimal.point > 1 {
        decimal.point = 1;
        exponent += 1;
    }

    let sign = if exponent < 0 { '-' } else { '+' };
    format!("{}E{sign}{:02}", decimal.plain(), exponent.abs())
}

fn write_general(section: &Section, value: f64, out: &mut String) {
    for token in &section.tokens {
        match token {
            Token::General => out.push_str(&general(value)),
            Token::Literal(text) => out.push_str(text),
            _ => {}
        }
    }
}

/// Returns false when only zeros are shown, so that no minus sign belongs there.
fn write_number(section: &Section, value: f64, out: &mut String) -> bool {
    let mut decimal = Decimal::new(value);
    if section.integers + section.decimals == 0 {
        write_integer(&section.tokens, "", false, out);
        return !decimal.is_zero();
    }

    if !decimal.is_zero() {
        decimal.point += section.shift;
    }

    decimal.round(section.decimals);
    write_decimal(&section.tokens, &decimal, section.thousands, out);

    !decimal.is_zero()
}

fn write_decimal(tokens: &[Token], decimal: &Decimal, thousands: bool, out: &mut String) {
    let point = tokens.iter().position(|token| *token == Token::Point);
    let (before, after) = tokens.split_at(point.unwrap_or(tokens.len()));
    write_integer(before, &decimal.integer(), thousands, out);

    let mut index = 0;
    for token in after {
        match token {
            Token::Point => out.push('.'),
            Token::Literal(text) => out.push_str(text),
            Token::Digit(kind) => {
                if *kind == '0' || index < decimal.decimal_count() {
                    out.push(decimal.decimal(index));
                } else if *kind == '?' {
                    out.push(' ');
                }

                index += 1;
            }
            _ => {}
        }
    }
}

/// Fills the placeholders from the right. The first one takes all digits that are left.
fn write_integer(tokens: &[Token], digits: &str, thousands: bool, out: &mut String) {
    let first = tokens.iter().position(|token| matches!(token, Token::Digit(_)));
    let mut left = digits.bytes().rev();
    let mut count = 0;
    // Built from right to left.
    let mut reversed = String::new();
    let mut push = |char: char, reversed: &mut String| {
        if thousands && count > 0 && count % 3 == 0 {
            reversed.push(if char == ' ' { ' ' } else { ',' });
        }

        reversed.push(char);
        count += 1;
    };

    if first.is_none() {
        reversed.extend(left.by_ref().map(char::from));
    }

    for (index, token) in tokens.iter().enumerate().rev() {
        match token {
            Token::Literal(text) => reversed.extend(text.chars().rev()),
            Token::Digit(kind) => {
                match (left.next(), kind) {
                    (Some(digit), _) => push(char::from(digit), &mut reversed),
                    (None, '0') => push('0', &mut reversed),
                    (None, '?') => push(' ', &mut reversed),
                    _ => {}
                }

                if Some(index) == first {
                    for digit in left.by_ref() {
                        push(char::from(digit), &mut reversed);
                    }
                }
            }
            _ => {}
        }
    }

    out.extend(reversed.chars().rev());
}

fn write_scientific(section: &Section, value: f64, out: &mut String) -> bool {
    let exponent_at = section
        .tokens
        .iter()
        .position(|token| matches!(token, Token::Exponent { .. }));
    let (mantissa, rest) = section
        .tokens
        .split_at(exponent_at.unwrap_or(section.tokens.len()));
    let mut decimal = Decimal::new(value);
    let mut exponent = 0;
    if !decimal.is_zero() {
        // `##0.0E+0` keeps the exponent a multiple of three.
        let step = section.integers.clamp(1, 300) as i32;
        exponent = (decimal.point - 1).div_euclid(step) * step;
        decimal.point -= exponent;
        decimal.round(section.decimals);
        if decimal.point > step {
            decimal.point -= step;
            exponent += step;
        }
    }

    write_decimal(mantissa, &decimal, section.thousands, out);
    if let Some(Token::Exponent { plus }) = rest.first() {
        out.push('E');
        if exponent < 0 {
            out.push('-');
        } else if *plus {
            out.push('+');
        }

        write_integer(rest, &exponent.abs().to_string(), false, out);
    }

    !decimal.is_zero()
}

fn write_fraction(section: &Section, value: f64, out: &mut String) -> bool {
    let tokens = &section.tokens;
    let slash = tokens
        .iter()
        .position(|token| matches!(token, Token::Fraction { .. }));
    let Some((slash, Token::Fraction { denominator, width })) = slash.map(|at| (at, &tokens[at])) else {
        return false;
    };

    let digits = tokens[..slash]
        .iter()
        .rev()
        .take_while(|token| matches!(token, Token::Digit(_)))
        .count();
    let (before, numerator_tokens) = tokens[..slash].split_at(slash - digits);
    let has_integer = before.iter().any(|token| matches!(token, Token::Digit(_)));
    let mut whole = if has_integer { value.floor() } else { 0.0 };
    let rest = value - whole;
    let (mut numerator, denominator) = match denominator {
        Some(fixed) => ((rest * f64::from(*fixed)).round(), f64::from(*fixed)),
        None => nearest_fraction(rest, 10f64.powi((*width).min(9) as i32) - 1.0),
    };
    if has_integer && numerator >= denominator {
        whole += 1.0;
        numerator = 0.0;
    }

    let shows_whole = whole > 0.0 || numerator == 0.0;
    write_integer(
        before,
        &if shows_whole {
            format!("{whole:.0}")
        } else {
            String::new()
        },
        false,
        out,
    );
    if numerator == 0.0 && has_integer {
        out.extend(std::iter::repeat_n(' ', digits + 1 + width));
    } else {
        write_integer(numerator_tokens, &format!("{numerator:.0}"), false, out);
        let _ = write!(out, "/{denominator:<width$.0}", width = *width);
    }

    write_integer(&tokens[slash + 1..], "", false, out);
    // Unlike decimals, a fraction rounded to zero keeps its sign in Excel.
    value > 0.0
}

/// A close fraction with a denominator up to `limit`. Excel stops at the last convergent of the
/// continued fraction, although there can be a closer fraction.
fn nearest_fraction(value: f64, limit: f64) -> (f64, f64) {
    if value > 1e9 {
        return (value.round(), 1.0);
    }

    let (mut p0, mut q0, mut p1, mut q1) = (0.0, 1.0, 1.0, 0.0);
    let mut rest = value;
    loop {
        let whole = rest.floor();
        let next = q0 + whole * q1;
        if next > limit {
            return (p1, q1);
        }

        (p0, q0, p1, q1) = (p1, q1, p0 + whole * p1, next);
        rest -= whole;
        if rest < 1e-9 {
            return (p1, q1);
        }

        rest = 1.0 / rest;
    }
}

fn write_date(section: &Section, value: f64, date1904: bool, out: &mut String) {
    let offset = if date1904 { 1462 } else { 0 };
    if !(0.0..2_958_466.0 - offset as f64).contains(&value) {
        out.push_str(INVALID_DATE);
        return;
    }

    let mut time = (value * 86_400_000.0).round() as i64;
    if section.shows_seconds {
        let unit = 1000 / 10i64.pow(section.subseconds as u32);
        time = (time + unit / 2) / unit * unit;
    }

    let date = date_of(time / 86_400_000 + offset);
    let hours = time / 3_600_000 % 24;
    let minutes = time / 60_000 % 60;
    let seconds = time / 1000 % 60;
    for token in &section.tokens {
        // Writing to a String cannot fail.
        let _ = match token {
            Token::Literal(text) => write!(out, "{text}"),
            Token::Year(1 | 2) => write!(out, "{:02}", date.year % 100),
            Token::Year(_) => write!(out, "{:04}", date.year),
            Token::Month(width @ (1 | 2)) => write!(out, "{:0width$}", date.month + 1, width = *width),
            Token::Month(3) => write!(out, "{}", &MONTHS[date.month][..3]),
            Token::Month(5) => write!(out, "{}", &MONTHS[date.month][..1]),
            Token::Month(_) => write!(out, "{}", MONTHS[date.month]),
            Token::Day(width @ (1 | 2)) => write!(out, "{:0width$}", date.day, width = *width),
            Token::Day(3) => write!(out, "{}", &DAYS[date.weekday][..3]),
            Token::Day(_) => write!(out, "{}", DAYS[date.weekday]),
            Token::Hour(width) => {
                let shown = if section.twelve_hours {
                    (hours + 11) % 12 + 1
                } else {
                    hours
                };
                write!(out, "{shown:0width$}", width = *width.min(&2))
            }
            Token::Minute(width) => write!(out, "{minutes:0width$}", width = *width),
            Token::Second(width) => write!(out, "{seconds:0width$}", width = *width.min(&2)),
            Token::SubSecond(digits) => {
                let fraction = time % 1000 / 10i64.pow(3 - *digits as u32);
                write!(out, ".{fraction:0width$}", width = *digits)
            }
            Token::AmPm(morning, evening) => {
                write!(out, "{}", if hours < 12 { morning } else { evening })
            }
            Token::Elapsed(unit, width) => {
                let total = match unit {
                    'h' => time / 3_600_000,
                    'm' => time / 60_000,
                    _ => time / 1000,
                };
                write!(out, "{total:0width$}", width = *width)
            }
            _ => Ok(()),
        };
    }
}

/// The date of a serial number in the 1900 system.
fn date_of(serial: i64) -> Date {
    let weekday = ((serial + 6) % 7) as usize;
    // Excel has two days that never were: 0 January and 29 February 1900.
    match serial {
        0 => {
            return Date {
                year: 1900,
                month: 0,
                day: 0,
                weekday,
            };
        }
        60 => {
            return Date {
                year: 1900,
                month: 1,
                day: 29,
                weekday,
            };
        }
        _ => {}
    }

    // Days since 1 March of year 0, so that a leap day ends its year.
    let days = serial + if serial < 60 { 693_900 } else { 693_899 };
    let era = days / 146_097;
    let day_of_era = days % 146_097;
    let year_of_era = (day_of_era - day_of_era / 1460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let shifted_month = (5 * day_of_year + 2) / 153;
    let day = day_of_year - (153 * shifted_month + 2) / 5 + 1;
    let month = ((shifted_month + 2) % 12) as usize;
    let year = year_of_era + era * 400 + i64::from(month < 2);

    Date {
        year,
        month,
        day,
        weekday,
    }
}

/// The serial number of a date such as 2024-02-29T13:30:00, in the 1900 system.
pub fn parse_iso_date(text: &str) -> Option<f64> {
    let (date, time) = text.trim().split_once('T').unwrap_or((text.trim(), ""));
    let mut days = 0.0;
    if let Some((year, rest)) = date.split_once('-') {
        let (month, day) = rest.split_once('-')?;
        let year: i64 = year.parse().ok().filter(|year| (1900..=9999).contains(year))?;
        let month: i64 = month.parse().ok().filter(|month| (1..=12).contains(month))?;
        let day: i64 = day.parse().ok().filter(|day| (1..=31).contains(day))?;
        let shifted_year = if month <= 2 { year - 1 } else { year };
        let day_of_year = (153 * ((month + 9) % 12) + 2) / 5 + day - 1;
        let leaps = shifted_year / 4 - shifted_year / 100 + shifted_year / 400;
        let serial = 365 * shifted_year + leaps + day_of_year - 693_899;
        days = (if serial <= 60 { serial - 1 } else { serial }) as f64;
    }

    let mut unit = 1.0 / 24.0;
    for part in time
        .trim_end_matches('Z')
        .split(':')
        .filter(|part| !part.is_empty())
    {
        days += part.parse::<f64>().ok()? * unit;
        unit /= 60.0;
    }

    days.is_finite().then_some(days)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn check(cases: &[(f64, &str, &str)]) {
        for (value, code, expected) in cases {
            assert_eq!(
                NumberFormat::parse(code).number(*value, false),
                *expected,
                "{value} as {code}"
            );
        }
    }

    #[test]
    fn general_shows_eleven_characters() {
        check(&[
            (0.0, "General", "0"),
            (-5.0, "General", "-5"),
            (0.1 + 0.2, "General", "0.3"),
            (1234.56789012, "General", "1234.56789"),
            (12345678901.0, "General", "12345678901"),
            (123456789012.0, "General", "1.23457E+11"),
            (0.123456789012, "General", "0.123456789"),
            (0.000123456789, "General", "0.000123457"),
            (0.00001, "General", "0.00001"),
            (0.0000123456789, "General", "1.23457E-05"),
            (99999999999.9, "General", "1E+11"),
            (1e300, "General", "1E+300"),
            (42.0, r#"General" pcs""#, "42 pcs"),
        ]);
    }

    #[test]
    fn numbers() {
        check(&[
            (1234567.891, "#,##0.00", "1,234,567.89"),
            (1.005, "0.00", "1.01"),
            (-0.001, "0.00", "0.00"),
            (0.5, "#.##", ".5"),
            (7.0, "000", "007"),
            (12.5, ".00", "12.50"),
            (1234567.0, "#,##0,", "1,235"),
            (1234567.0, r#"0.0,,"M""#, "1.2M"),
            (0.1234, "0.0%", "12.3%"),
            (5.0, r#"0"%""#, "5%"),
            (5551234567.0, "(000) 000-0000", "(555) 123-4567"),
            (1.5, "0.0?", "1.5 "),
            (0.0, "#", ""),
            (1.5, "[$€-407] #,##0.00", "€ 1.50"),
            (3.0, "0\\x_)", "3x "),
            (12.0, "0,000", "0,012"),
        ]);
    }

    #[test]
    fn sections_and_conditions() {
        check(&[
            (-5.0, "0;(0)", "(5)"),
            (-5.0, "0", "-5"),
            (0.0, r#"0;-0;"none""#, "none"),
            (5.0, ";;;", ""),
            (50.0, r#"[<100]"low";[>=100]"high""#, "low"),
            (500.0, r#"[<100]"low";[>=100]"high""#, "high"),
            (10.0, "[<10]0.00", "10"),
            (-11.0, "[<-10]0.00", "-11.00"),
            (-5.0, "[<0](0);0", "(5)"),
            (5551234.0, "[<=9999999]###-####;(###) ###-####", "555-1234"),
            (-1234.5, r##""$"#,##0.00_);[Red]("$"#,##0.00)"##, "($1,234.50)"),
            (1234.5, r##"_("$"* #,##0.00_);_(@_)"##, " $ 1,234.50 "),
            (0.0, r#"_(* "-"??_)"#, "  -   "),
        ]);
        assert_eq!(NumberFormat::parse(r#"0;-0;0;"<"@">""#).text("a"), "<a>");
        assert_eq!(NumberFormat::parse("0.00").text("a"), "a");
        assert_eq!(NumberFormat::parse("@").number(1.5, false), "1.5");
    }

    #[test]
    fn scientific_and_fractions() {
        check(&[
            (12345.0, "0.00E+00", "1.23E+04"),
            (0.00012345, "0.00E+00", "1.23E-04"),
            (9.999, "0.00E+00", "1.00E+01"),
            (12345.0, "##0.0E+0", "12.3E+3"),
            (12345.0, "0.0E-0", "1.2E4"),
            (0.5, "# ?/?", " 1/2"),
            (3.25, "# ?/?", "3 1/4"),
            (5.0, "# ?/?", "5    "),
            (0.333, "# ??/??", "  1/3 "),
            (2.3, "# ?/8", "2 2/8"),
            (1.5, "?/?", "3/2"),
            (0.97, "# ??/??", " 32/33"),
        ]);
    }

    #[test]
    fn dates_and_times() {
        check(&[
            (1.0, "yyyy-mm-dd", "1900-01-01"),
            (59.0, "yyyy-mm-dd", "1900-02-28"),
            (60.0, "yyyy-mm-dd", "1900-02-29"),
            (61.0, "yyyy-mm-dd", "1900-03-01"),
            (45351.0, "dddd, d mmmm yyyy", "Thursday, 29 February 2024"),
            (45351.5, "m/d/yy h:mm AM/PM", "2/29/24 12:00 PM"),
            (0.0, "h:mm A/P", "12:00 A"),
            (0.6, "h:mm a/p", "2:24 p"),
            (1.5, "[h]:mm", "36:00"),
            (1.5, "m [h]", "0 36"),
            (0.999999, "hh:mm:ss", "00:00:00"),
            (0.5 + 1.234 / 86400.0, "mm:ss.00", "00:01.23"),
            (0.52, "mm:ss", "28:48"),
            (45351.0, "mmm-yy", "Feb-24"),
            (-1.0, "yyyy", "########"),
            (2958465.0, "d.m.yyyy", "31.12.9999"),
        ]);
        assert_eq!(NumberFormat::parse("yyyy-mm-dd").number(0.0, true), "1904-01-01");
        assert_eq!(NumberFormat::parse("[h]:mm").number(-1.5, true), "-36:00");
        assert_eq!(parse_iso_date("2024-02-29T12:00:00"), Some(45351.5));
        assert_eq!(parse_iso_date("1900-01-01"), Some(1.0));
    }
}
