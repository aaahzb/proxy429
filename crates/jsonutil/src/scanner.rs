// Port of Go encoding/json/scanner.go (!goexperiment.jsonv2 state machine).

pub(crate) const SCAN_CONTINUE: u8 = 0;
pub(crate) const SCAN_BEGIN_LITERAL: u8 = 1;
pub(crate) const SCAN_BEGIN_OBJECT: u8 = 2;
pub(crate) const SCAN_OBJECT_KEY: u8 = 3;
pub(crate) const SCAN_OBJECT_VALUE: u8 = 4;
pub(crate) const SCAN_END_OBJECT: u8 = 5;
pub(crate) const SCAN_BEGIN_ARRAY: u8 = 6;
pub(crate) const SCAN_ARRAY_VALUE: u8 = 7;
pub(crate) const SCAN_END_ARRAY: u8 = 8;
pub(crate) const SCAN_SKIP_SPACE: u8 = 9;
pub(crate) const SCAN_END: u8 = 10;
pub(crate) const SCAN_ERROR: u8 = 11;

const PARSE_OBJECT_KEY: u8 = 0;
const PARSE_OBJECT_VALUE: u8 = 1;
const PARSE_ARRAY_VALUE: u8 = 2;

pub(crate) const MAX_NESTING_DEPTH: usize = 10000;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Step {
    BeginValue,
    BeginValueOrEmpty,
    BeginStringOrEmpty,
    BeginString,
    EndValue,
    EndTop,
    InString,
    InStringEsc,
    InStringEscU,
    InStringEscU1,
    InStringEscU12,
    InStringEscU123,
    Neg,
    Num0,
    Num1,
    Dot,
    Dot0,
    E,
    ESign,
    E0,
    T,
    Tr,
    Tru,
    F,
    Fa,
    Fal,
    Fals,
    N,
    Nu,
    Nul,
    Error,
}

pub(crate) struct Scanner {
    step: Step,
    pub(crate) end_top: bool,
    parse_state: Vec<u8>,
    pub(crate) err: Option<String>,
    pub(crate) bytes: i64,
}

pub(crate) fn is_space(c: u8) -> bool {
    c == b' ' || c == b'\t' || c == b'\r' || c == b'\n'
}

fn is_hex(c: u8) -> bool {
    c.is_ascii_hexdigit()
}

fn hex_digit(c: u8) -> u32 {
    match c {
        b'0'..=b'9' => (c - b'0') as u32,
        b'a'..=b'f' => (c - b'a') as u32 + 10,
        b'A'..=b'F' => (c - b'A') as u32 + 10,
        _ => 0,
    }
}

pub(crate) fn get_u4(s: &[u8]) -> i32 {
    if s.len() < 6 || s[0] != b'\\' || s[1] != b'u' {
        return -1;
    }
    let mut r = 0u32;
    for &c in &s[2..6] {
        if !is_hex(c) {
            return -1;
        }
        r = r * 16 + hex_digit(c);
    }
    r as i32
}

fn quote_char(c: u8) -> String {
    if c == b'\'' {
        return r"'\''".to_string();
    }
    if c == b'"' {
        return r#"'"'"#.to_string();
    }
    let inner = match c {
        0x07 => r"\a".to_string(),
        b'\t' => r"\t".to_string(),
        b'\n' => r"\n".to_string(),
        b'\x0b' => r"\v".to_string(),
        b'\x0c' => r"\f".to_string(),
        b'\r' => r"\r".to_string(),
        b'\\' => r"\\".to_string(),
        0x20..=0x7e => (c as char).to_string(),
        0x00..=0x1f | 0x7f => format!("\\x{:02x}", c),
        _ => format!("\\u{:04x}", c as u32),
    };
    format!("'{}'", inner)
}

impl Scanner {
    pub(crate) fn new() -> Self {
        Self {
            step: Step::BeginValue,
            end_top: false,
            parse_state: Vec::new(),
            err: None,
            bytes: 0,
        }
    }

    pub(crate) fn reset(&mut self) {
        self.step = Step::BeginValue;
        self.parse_state.clear();
        self.err = None;
        self.end_top = false;
    }

    pub(crate) fn eof(&mut self) -> u8 {
        if self.err.is_some() {
            return SCAN_ERROR;
        }
        if self.end_top {
            return SCAN_END;
        }
        self.step(b' ');
        if self.end_top {
            return SCAN_END;
        }
        if self.err.is_none() {
            self.err = Some("unexpected end of JSON input".to_string());
        }
        SCAN_ERROR
    }

    fn push_parse_state(&mut self, c: u8, new_parse_state: u8, success_state: u8) -> u8 {
        self.parse_state.push(new_parse_state);
        if self.parse_state.len() <= MAX_NESTING_DEPTH {
            return success_state;
        }
        self.error(c, "exceeded max depth")
    }

    fn pop_parse_state(&mut self) {
        self.parse_state.pop();
        if self.parse_state.is_empty() {
            self.step = Step::EndTop;
            self.end_top = true;
        } else {
            self.step = Step::EndValue;
        }
    }

    pub(crate) fn error(&mut self, c: u8, context: &str) -> u8 {
        self.step = Step::Error;
        self.err = Some(format!(
            "invalid character {} {}",
            quote_char(c),
            context
        ));
        SCAN_ERROR
    }

    pub(crate) fn step(&mut self, c: u8) -> u8 {
        match self.step {
            Step::BeginValueOrEmpty => self.state_begin_value_or_empty(c),
            Step::BeginValue => self.state_begin_value(c),
            Step::BeginStringOrEmpty => self.state_begin_string_or_empty(c),
            Step::BeginString => self.state_begin_string(c),
            Step::EndValue => self.state_end_value(c),
            Step::EndTop => self.state_end_top(c),
            Step::InString => self.state_in_string(c),
            Step::InStringEsc => self.state_in_string_esc(c),
            Step::InStringEscU => self.state_in_string_esc_u(c, 1),
            Step::InStringEscU1 => self.state_in_string_esc_u(c, 2),
            Step::InStringEscU12 => self.state_in_string_esc_u(c, 3),
            Step::InStringEscU123 => self.state_in_string_esc_u(c, 4),
            Step::Neg => self.state_neg(c),
            Step::Num1 => self.state1(c),
            Step::Num0 => self.state0(c),
            Step::Dot => self.state_dot(c),
            Step::Dot0 => self.state_dot0(c),
            Step::E => self.state_e(c),
            Step::ESign => self.state_e_sign(c),
            Step::E0 => self.state_e0(c),
            Step::T => {
                if c == b'r' {
                    self.step = Step::Tr;
                    SCAN_CONTINUE
                } else {
                    self.error(c, "in literal true (expecting 'r')")
                }
            }
            Step::Tr => {
                if c == b'u' {
                    self.step = Step::Tru;
                    SCAN_CONTINUE
                } else {
                    self.error(c, "in literal true (expecting 'u')")
                }
            }
            Step::Tru => {
                if c == b'e' {
                    self.step = Step::EndValue;
                    SCAN_CONTINUE
                } else {
                    self.error(c, "in literal true (expecting 'e')")
                }
            }
            Step::F => {
                if c == b'a' {
                    self.step = Step::Fa;
                    SCAN_CONTINUE
                } else {
                    self.error(c, "in literal false (expecting 'a')")
                }
            }
            Step::Fa => {
                if c == b'l' {
                    self.step = Step::Fal;
                    SCAN_CONTINUE
                } else {
                    self.error(c, "in literal false (expecting 'l')")
                }
            }
            Step::Fal => {
                if c == b's' {
                    self.step = Step::Fals;
                    SCAN_CONTINUE
                } else {
                    self.error(c, "in literal false (expecting 's')")
                }
            }
            Step::Fals => {
                if c == b'e' {
                    self.step = Step::EndValue;
                    SCAN_CONTINUE
                } else {
                    self.error(c, "in literal false (expecting 'e')")
                }
            }
            Step::N => {
                if c == b'u' {
                    self.step = Step::Nu;
                    SCAN_CONTINUE
                } else {
                    self.error(c, "in literal null (expecting 'u')")
                }
            }
            Step::Nu => {
                if c == b'l' {
                    self.step = Step::Nul;
                    SCAN_CONTINUE
                } else {
                    self.error(c, "in literal null (expecting 'l')")
                }
            }
            Step::Nul => {
                if c == b'l' {
                    self.step = Step::EndValue;
                    SCAN_CONTINUE
                } else {
                    self.error(c, "in literal null (expecting 'l')")
                }
            }
            Step::Error => SCAN_ERROR,
        }
    }

    fn state_begin_value_or_empty(&mut self, c: u8) -> u8 {
        if is_space(c) {
            return SCAN_SKIP_SPACE;
        }
        if c == b']' {
            return self.state_end_value(c);
        }
        self.state_begin_value(c)
    }

    fn state_begin_value(&mut self, c: u8) -> u8 {
        if is_space(c) {
            return SCAN_SKIP_SPACE;
        }
        match c {
            b'{' => {
                self.step = Step::BeginStringOrEmpty;
                self.push_parse_state(c, PARSE_OBJECT_KEY, SCAN_BEGIN_OBJECT)
            }
            b'[' => {
                self.step = Step::BeginValueOrEmpty;
                self.push_parse_state(c, PARSE_ARRAY_VALUE, SCAN_BEGIN_ARRAY)
            }
            b'"' => {
                self.step = Step::InString;
                SCAN_BEGIN_LITERAL
            }
            b'-' => {
                self.step = Step::Neg;
                SCAN_BEGIN_LITERAL
            }
            b'0' => {
                self.step = Step::Num0;
                SCAN_BEGIN_LITERAL
            }
            b't' => {
                self.step = Step::T;
                SCAN_BEGIN_LITERAL
            }
            b'f' => {
                self.step = Step::F;
                SCAN_BEGIN_LITERAL
            }
            b'n' => {
                self.step = Step::N;
                SCAN_BEGIN_LITERAL
            }
            b'1'..=b'9' => {
                self.step = Step::Num1;
                SCAN_BEGIN_LITERAL
            }
            _ => self.error(c, "looking for beginning of value"),
        }
    }

    fn state_begin_string_or_empty(&mut self, c: u8) -> u8 {
        if is_space(c) {
            return SCAN_SKIP_SPACE;
        }
        if c == b'}' {
            if let Some(last) = self.parse_state.last_mut() {
                *last = PARSE_OBJECT_VALUE;
            }
            return self.state_end_value(c);
        }
        self.state_begin_string(c)
    }

    fn state_begin_string(&mut self, c: u8) -> u8 {
        if is_space(c) {
            return SCAN_SKIP_SPACE;
        }
        if c == b'"' {
            self.step = Step::InString;
            return SCAN_BEGIN_LITERAL;
        }
        self.error(c, "looking for beginning of object key string")
    }

    pub(crate) fn state_end_value(&mut self, c: u8) -> u8 {
        let n = self.parse_state.len();
        if n == 0 {
            self.step = Step::EndTop;
            self.end_top = true;
            return self.state_end_top(c);
        }
        if is_space(c) {
            self.step = Step::EndValue;
            return SCAN_SKIP_SPACE;
        }
        match self.parse_state[n - 1] {
            PARSE_OBJECT_KEY => {
                if c == b':' {
                    self.parse_state[n - 1] = PARSE_OBJECT_VALUE;
                    self.step = Step::BeginValue;
                    return SCAN_OBJECT_KEY;
                }
                self.error(c, "after object key")
            }
            PARSE_OBJECT_VALUE => {
                if c == b',' {
                    self.parse_state[n - 1] = PARSE_OBJECT_KEY;
                    self.step = Step::BeginString;
                    return SCAN_OBJECT_VALUE;
                }
                if c == b'}' {
                    self.pop_parse_state();
                    return SCAN_END_OBJECT;
                }
                self.error(c, "after object key:value pair")
            }
            PARSE_ARRAY_VALUE => {
                if c == b',' {
                    self.step = Step::BeginValue;
                    return SCAN_ARRAY_VALUE;
                }
                if c == b']' {
                    self.pop_parse_state();
                    return SCAN_END_ARRAY;
                }
                self.error(c, "after array element")
            }
            _ => self.error(c, ""),
        }
    }

    fn state_end_top(&mut self, c: u8) -> u8 {
        if !is_space(c) {
            self.error(c, "after top-level value");
        }
        SCAN_END
    }

    fn state_in_string(&mut self, c: u8) -> u8 {
        if c == b'"' {
            self.step = Step::EndValue;
            return SCAN_CONTINUE;
        }
        if c == b'\\' {
            self.step = Step::InStringEsc;
            return SCAN_CONTINUE;
        }
        if c < 0x20 {
            return self.error(c, "in string literal");
        }
        SCAN_CONTINUE
    }

    fn state_in_string_esc(&mut self, c: u8) -> u8 {
        match c {
            b'b' | b'f' | b'n' | b'r' | b't' | b'\\' | b'/' | b'"' => {
                self.step = Step::InString;
                SCAN_CONTINUE
            }
            b'u' => {
                self.step = Step::InStringEscU;
                SCAN_CONTINUE
            }
            _ => self.error(c, "in string escape code"),
        }
    }

    fn state_in_string_esc_u(&mut self, c: u8, which: u8) -> u8 {
        if is_hex(c) {
            self.step = match which {
                1 => Step::InStringEscU1,
                2 => Step::InStringEscU12,
                3 => Step::InStringEscU123,
                _ => Step::InString,
            };
            return SCAN_CONTINUE;
        }
        self.error(c, "in \\u hexadecimal character escape")
    }

    fn state_neg(&mut self, c: u8) -> u8 {
        if c == b'0' {
            self.step = Step::Num0;
            return SCAN_CONTINUE;
        }
        if (b'1'..=b'9').contains(&c) {
            self.step = Step::Num1;
            return SCAN_CONTINUE;
        }
        self.error(c, "in numeric literal")
    }

    fn state1(&mut self, c: u8) -> u8 {
        if c.is_ascii_digit() {
            self.step = Step::Num1;
            return SCAN_CONTINUE;
        }
        self.state0(c)
    }

    fn state0(&mut self, c: u8) -> u8 {
        if c == b'.' {
            self.step = Step::Dot;
            return SCAN_CONTINUE;
        }
        if c == b'e' || c == b'E' {
            self.step = Step::E;
            return SCAN_CONTINUE;
        }
        self.state_end_value(c)
    }

    fn state_dot(&mut self, c: u8) -> u8 {
        if c.is_ascii_digit() {
            self.step = Step::Dot0;
            return SCAN_CONTINUE;
        }
        self.error(c, "after decimal point in numeric literal")
    }

    fn state_dot0(&mut self, c: u8) -> u8 {
        if c.is_ascii_digit() {
            return SCAN_CONTINUE;
        }
        if c == b'e' || c == b'E' {
            self.step = Step::E;
            return SCAN_CONTINUE;
        }
        self.state_end_value(c)
    }

    fn state_e(&mut self, c: u8) -> u8 {
        if c == b'+' || c == b'-' {
            self.step = Step::ESign;
            return SCAN_CONTINUE;
        }
        self.state_e_sign(c)
    }

    fn state_e_sign(&mut self, c: u8) -> u8 {
        if c.is_ascii_digit() {
            self.step = Step::E0;
            return SCAN_CONTINUE;
        }
        self.error(c, "in exponent of numeric literal")
    }

    fn state_e0(&mut self, c: u8) -> u8 {
        if c.is_ascii_digit() {
            return SCAN_CONTINUE;
        }
        self.state_end_value(c)
    }
}
