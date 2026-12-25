//! CSS Syntax Level 3, section 4: the tokenizer.

/// A CSS token (CSS Syntax 3, 4.1). Numbers are kept as `f64` so integers stay exact.
#[derive(Clone, Debug, PartialEq)]
pub enum Token {
    Ident(String),
    /// A name followed by `(`; its arguments follow as tokens.
    Function(String),
    AtKeyword(String),
    /// `#name`; `id` when the name would start an ident (so it can be an ID selector).
    Hash {
        value: String,
        id: bool,
    },
    String(String),
    BadString,
    Url(String),
    BadUrl,
    Delim(char),
    Number {
        signed: bool,
        value: f64,
        integer: bool,
    },
    Percentage(f64),
    Dimension {
        value: f64,
        integer: bool,
        unit: String,
    },
    Whitespace,
    Cdo,
    Cdc,
    Colon,
    Semicolon,
    Comma,
    LeftBracket,
    RightBracket,
    LeftParen,
    RightParen,
    LeftBrace,
    RightBrace,
}

fn is_ident_start(c: char) -> bool {
    c.is_ascii_alphabetic() || c == '_' || !c.is_ascii()
}

fn is_ident_char(c: char) -> bool {
    is_ident_start(c) || c.is_ascii_digit() || c == '-'
}

fn is_space(c: char) -> bool {
    matches!(c, ' ' | '\t' | '\n')
}

/// Tokenizes a style sheet, a declaration list or a value: CSS Syntax 3's preprocessing
/// (CR LF, CR and FF become LF; U+0000 becomes U+FFFD), then "consume a token" to the end.
/// Comments are dropped.
pub fn tokenize(css: &str) -> Vec<Token> {
    let mut chars: Vec<char> = Vec::with_capacity(css.len());
    let mut iter = css.chars().peekable();
    while let Some(c) = iter.next() {
        match c {
            '\r' => {
                if iter.peek() == Some(&'\n') {
                    iter.next();
                }
                chars.push('\n');
            }
            '\u{c}' => chars.push('\n'),
            '\0' => chars.push('\u{fffd}'),
            c => chars.push(c),
        }
    }
    let mut t = Tokenizer { chars, pos: 0 };
    let mut tokens = Vec::new();
    while let Some(token) = t.next_token() {
        if token == Token::BadUrl {
            t.bad_url_remnants();
        }
        tokens.push(token);
    }
    tokens
}

struct Tokenizer {
    chars: Vec<char>,
    pos: usize,
}

impl Tokenizer {
    fn peek(&self, offset: usize) -> Option<char> {
        self.chars.get(self.pos + offset).copied()
    }

    fn bump(&mut self) -> Option<char> {
        let c = self.peek(0)?;
        self.pos += 1;
        Some(c)
    }

    /// Whether the two characters at `offset` are a valid escape.
    fn valid_escape(&self, offset: usize) -> bool {
        self.peek(offset) == Some('\\') && self.peek(offset + 1).is_some_and(|c| c != '\n')
    }

    /// Whether the three characters at `offset` would start an ident sequence.
    fn starts_ident(&self, offset: usize) -> bool {
        match self.peek(offset) {
            Some('-') => {
                self.peek(offset + 1).is_some_and(|c| is_ident_start(c) || c == '-') || self.valid_escape(offset + 1)
            }
            Some('\\') => self.valid_escape(offset),
            Some(c) => is_ident_start(c),
            None => false,
        }
    }

    /// Whether the three characters at `offset` would start a number.
    fn starts_number(&self, offset: usize) -> bool {
        match self.peek(offset) {
            Some('+' | '-') => match self.peek(offset + 1) {
                Some(c) if c.is_ascii_digit() => true,
                Some('.') => self.peek(offset + 2).is_some_and(|c| c.is_ascii_digit()),
                _ => false,
            },
            Some('.') => self.peek(offset + 1).is_some_and(|c| c.is_ascii_digit()),
            Some(c) => c.is_ascii_digit(),
            None => false,
        }
    }

    fn next_token(&mut self) -> Option<Token> {
        // comments
        while self.peek(0) == Some('/') && self.peek(1) == Some('*') {
            self.pos += 2;
            while self.pos < self.chars.len() && !(self.peek(0) == Some('*') && self.peek(1) == Some('/')) {
                self.pos += 1;
            }
            self.pos = (self.pos + 2).min(self.chars.len());
        }
        let c = self.bump()?;
        let token = match c {
            c if is_space(c) => {
                while self.peek(0).is_some_and(is_space) {
                    self.pos += 1;
                }
                Token::Whitespace
            }
            '"' | '\'' => self.string(c),
            '#' => {
                if self.peek(0).is_some_and(is_ident_char) || self.valid_escape(0) {
                    let id = self.starts_ident(0);
                    Token::Hash {
                        value: self.ident_sequence(),
                        id,
                    }
                } else {
                    Token::Delim('#')
                }
            }
            '(' => Token::LeftParen,
            ')' => Token::RightParen,
            '[' => Token::LeftBracket,
            ']' => Token::RightBracket,
            '{' => Token::LeftBrace,
            '}' => Token::RightBrace,
            ',' => Token::Comma,
            ':' => Token::Colon,
            ';' => Token::Semicolon,
            '+' | '.' => {
                self.pos -= 1;
                if self.starts_number(0) {
                    self.numeric()
                } else {
                    self.pos += 1;
                    Token::Delim(c)
                }
            }
            '-' => {
                self.pos -= 1;
                if self.starts_number(0) {
                    self.numeric()
                } else if self.peek(1) == Some('-') && self.peek(2) == Some('>') {
                    self.pos += 3;
                    Token::Cdc
                } else if self.starts_ident(0) {
                    self.ident_like()
                } else {
                    self.pos += 1;
                    Token::Delim('-')
                }
            }
            '<' => {
                if self.peek(0) == Some('!') && self.peek(1) == Some('-') && self.peek(2) == Some('-') {
                    self.pos += 3;
                    Token::Cdo
                } else {
                    Token::Delim('<')
                }
            }
            '@' => {
                if self.starts_ident(0) {
                    Token::AtKeyword(self.ident_sequence())
                } else {
                    Token::Delim('@')
                }
            }
            '\\' => {
                self.pos -= 1;
                if self.valid_escape(0) {
                    self.ident_like()
                } else {
                    self.pos += 1;
                    Token::Delim('\\')
                }
            }
            c if c.is_ascii_digit() => {
                self.pos -= 1;
                self.numeric()
            }
            c if is_ident_start(c) => {
                self.pos -= 1;
                self.ident_like()
            }
            c => Token::Delim(c),
        };
        Some(token)
    }

    /// After a backslash that starts a valid escape: the escaped code point.
    fn escape(&mut self) -> char {
        let Some(c) = self.bump() else {
            return '\u{fffd}';
        };
        if !c.is_ascii_hexdigit() {
            return c;
        }
        let mut value = c.to_digit(16).unwrap_or(0);
        for _ in 0..5 {
            match self.peek(0).and_then(|d| d.to_digit(16)) {
                Some(d) => {
                    value = value * 16 + d;
                    self.pos += 1;
                }
                None => break,
            }
        }
        if self.peek(0).is_some_and(is_space) {
            self.pos += 1;
        }
        match value {
            0 | 0xd800..=0xdfff | 0x11_0000.. => '\u{fffd}',
            v => char::from_u32(v).unwrap_or('\u{fffd}'),
        }
    }

    fn ident_sequence(&mut self) -> String {
        let mut out = String::new();
        loop {
            match self.peek(0) {
                Some(c) if is_ident_char(c) => {
                    out.push(c);
                    self.pos += 1;
                }
                Some('\\') if self.valid_escape(0) => {
                    self.pos += 1;
                    out.push(self.escape());
                }
                _ => return out,
            }
        }
    }

    fn ident_like(&mut self) -> Token {
        let name = self.ident_sequence();
        if name.eq_ignore_ascii_case("url") && self.peek(0) == Some('(') {
            self.pos += 1;
            while self.peek(0).is_some_and(is_space) && self.peek(1).is_some_and(is_space) {
                self.pos += 1;
            }
            let quoted = |c: Option<char>| matches!(c, Some('"' | '\''));
            if quoted(self.peek(0)) || (self.peek(0).is_some_and(is_space) && quoted(self.peek(1))) {
                return Token::Function(name);
            }
            return self.url();
        }
        if self.peek(0) == Some('(') {
            self.pos += 1;
            return Token::Function(name);
        }
        Token::Ident(name)
    }

    fn url(&mut self) -> Token {
        let mut value = String::new();
        while self.peek(0).is_some_and(is_space) {
            self.pos += 1;
        }
        loop {
            match self.bump() {
                None | Some(')') => return Token::Url(value),
                Some(c) if is_space(c) => {
                    while self.peek(0).is_some_and(is_space) {
                        self.pos += 1;
                    }
                    if matches!(self.peek(0), None | Some(')')) {
                        self.pos = (self.pos + 1).min(self.chars.len());
                        return Token::Url(value);
                    }
                    return Token::BadUrl;
                }
                Some('"' | '\'' | '(') => {
                    // Reconsume the opening quote or parenthesis during recovery.
                    self.pos -= 1;
                    return Token::BadUrl;
                }
                Some(c) if c.is_control() && c != '\t' => return Token::BadUrl,
                Some('\\') => {
                    if self.peek(0).is_some_and(|c| c != '\n') {
                        value.push(self.escape());
                    } else {
                        return Token::BadUrl;
                    }
                }
                Some(c) => value.push(c),
            }
        }
    }

    /// CSS2 error recovery balances the invalid part of a URL like a function.
    /// The URL prefix has already absorbed any brackets and braces in it. Read
    /// tokens so strings, comments and escapes hide delimiters as usual. Nested
    /// bad URLs add a closer here rather than recursing into another recovery.
    fn bad_url_remnants(&mut self) {
        let mut expected = vec![b')'];
        while let Some(token) = self.next_token() {
            match (token, expected.last()) {
                (Token::LeftParen | Token::Function(_) | Token::BadUrl, _) => expected.push(b')'),
                (Token::LeftBracket, _) => expected.push(b']'),
                (Token::LeftBrace, _) => expected.push(b'}'),
                (Token::RightParen, Some(b')'))
                | (Token::RightBracket, Some(b']'))
                | (Token::RightBrace, Some(b'}')) => {
                    expected.pop();
                    if expected.is_empty() {
                        return;
                    }
                }
                _ => {}
            }
        }
    }

    fn string(&mut self, quote: char) -> Token {
        let mut value = String::new();
        loop {
            match self.bump() {
                None => return Token::String(value),
                Some(c) if c == quote => return Token::String(value),
                Some('\n') => {
                    self.pos -= 1;
                    return Token::BadString;
                }
                Some('\\') => match self.peek(0) {
                    None => {}
                    Some('\n') => self.pos += 1,
                    Some(_) => value.push(self.escape()),
                },
                Some(c) => value.push(c),
            }
        }
    }

    fn numeric(&mut self) -> Token {
        let start = self.pos;
        let mut integer = true;
        if matches!(self.peek(0), Some('+' | '-')) {
            self.pos += 1;
        }
        while self.peek(0).is_some_and(|c| c.is_ascii_digit()) {
            self.pos += 1;
        }
        if self.peek(0) == Some('.') && self.peek(1).is_some_and(|c| c.is_ascii_digit()) {
            integer = false;
            self.pos += 2;
            while self.peek(0).is_some_and(|c| c.is_ascii_digit()) {
                self.pos += 1;
            }
        }
        if matches!(self.peek(0), Some('e' | 'E')) {
            let signed = matches!(self.peek(1), Some('+' | '-'));
            let digit_at = if signed { 2 } else { 1 };
            if self.peek(digit_at).is_some_and(|c| c.is_ascii_digit()) {
                integer = false;
                self.pos += digit_at + 1;
                while self.peek(0).is_some_and(|c| c.is_ascii_digit()) {
                    self.pos += 1;
                }
            }
        }
        let text: String = self.chars[start..self.pos].iter().collect();
        let value = text.parse::<f64>().unwrap_or(0.0);
        if self.starts_ident(0) {
            let unit = self.ident_sequence();
            Token::Dimension { value, integer, unit }
        } else if self.peek(0) == Some('%') {
            self.pos += 1;
            Token::Percentage(value)
        } else {
            Token::Number {
                value,
                integer,
                signed: text.starts_with(['+', '-']),
            }
        }
    }
}
