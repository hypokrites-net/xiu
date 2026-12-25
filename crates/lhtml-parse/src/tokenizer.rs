//! The tokenizer (HTML 13.2.5): characters in, tokens out.
//!
//! The interface is the standard's: [`Token`]s, and [`TokenizerState`] with all of the
//! standard's states, which the tree builder switches between ([`Tokenizer::set_state`]:
//! RCDATA after `<title>`, RAWTEXT after `<style>`, script data after `<script>`, PLAINTEXT
//! after `<plaintext>`).
//!
//! The tokenizer recognizes tags, attributes, comments, processing instructions,
//! DOCTYPEs and character references.
//! The tree builder selects the text states and allows CDATA in foreign content. In the data
//! state U+0000 reaches tree construction, which ignores it in HTML body text and replaces it
//! in foreign text. Script data supports escaped and double-escaped text.

use std::{borrow::Cow, collections::HashSet};

use lhtml_dom::Attribute;

use crate::entities::{match_named, numeric_value};
use crate::errors::{ParseError, ParseErrorCode, ParseErrors, SourcePosition};

/// A DOCTYPE token. An identifier is `None` when the DOCTYPE did not give one, which the
/// quirks-mode choice tells apart from an empty one.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DoctypeToken {
    pub name: Option<String>,
    pub public_id: Option<String>,
    pub system_id: Option<String>,
    pub force_quirks: bool,
}

/// A start or end tag: its name in lowercase ASCII, its attributes in source order (the
/// first of any duplicates kept), and whether it ended `/>`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Tag {
    pub name: String,
    pub attrs: Vec<Attribute>,
    pub self_closing: bool,
}

impl Tag {
    /// The value of the tag's attribute with this name.
    pub fn attr(&self, name: &str) -> Option<&str> {
        self.attrs
            .iter()
            .find(|a| a.name.local == name)
            .map(|a| a.value.as_str())
    }
}

/// What the tokenizer emits. Character tokens come as runs of text.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Token {
    Doctype(DoctypeToken),
    StartTag(Tag),
    EndTag(Tag),
    Comment(String),
    ProcessingInstruction { target: String, data: String },
    Characters(String),
    Eof,
}

/// Every state of the standard's tokenizer (13.2.5.1 to 13.2.5.85).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum TokenizerState {
    Data,
    RcData,
    RawText,
    ScriptData,
    PlainText,
    TagOpen,
    EndTagOpen,
    TagName,
    RcDataLessThanSign,
    RcDataEndTagOpen,
    RcDataEndTagName,
    RawTextLessThanSign,
    RawTextEndTagOpen,
    RawTextEndTagName,
    ScriptDataLessThanSign,
    ScriptDataEndTagOpen,
    ScriptDataEndTagName,
    ScriptDataEscapeStart,
    ScriptDataEscapeStartDash,
    ScriptDataEscaped,
    ScriptDataEscapedDash,
    ScriptDataEscapedDashDash,
    ScriptDataEscapedLessThanSign,
    ScriptDataEscapedEndTagOpen,
    ScriptDataEscapedEndTagName,
    ScriptDataDoubleEscapeStart,
    ScriptDataDoubleEscaped,
    ScriptDataDoubleEscapedDash,
    ScriptDataDoubleEscapedDashDash,
    ScriptDataDoubleEscapedLessThanSign,
    ScriptDataDoubleEscapeEnd,
    BeforeAttributeName,
    AttributeName,
    AfterAttributeName,
    BeforeAttributeValue,
    AttributeValueDoubleQuoted,
    AttributeValueSingleQuoted,
    AttributeValueUnquoted,
    AfterAttributeValueQuoted,
    SelfClosingStartTag,
    BogusComment,
    MarkupDeclarationOpen,
    CommentStart,
    CommentStartDash,
    Comment,
    CommentLessThanSign,
    CommentLessThanSignBang,
    CommentLessThanSignBangDash,
    CommentLessThanSignBangDashDash,
    CommentEndDash,
    CommentEnd,
    CommentEndBang,
    Doctype,
    BeforeDoctypeName,
    DoctypeName,
    AfterDoctypeName,
    AfterDoctypePublicKeyword,
    BeforeDoctypePublicIdentifier,
    DoctypePublicIdentifierDoubleQuoted,
    DoctypePublicIdentifierSingleQuoted,
    AfterDoctypePublicIdentifier,
    BetweenDoctypePublicAndSystemIdentifiers,
    AfterDoctypeSystemKeyword,
    BeforeDoctypeSystemIdentifier,
    DoctypeSystemIdentifierDoubleQuoted,
    DoctypeSystemIdentifierSingleQuoted,
    AfterDoctypeSystemIdentifier,
    BogusDoctype,
    CdataSection,
    CdataSectionBracket,
    CdataSectionEnd,
    ProcessingInstructionOpen,
    ProcessingInstructionTarget,
    AfterProcessingInstructionTarget,
    ProcessingInstructionData,
    ProcessingInstructionQuestionable,
    CharacterReference,
    NamedCharacterReference,
    AmbiguousAmpersand,
    NumericCharacterReference,
    HexadecimalCharacterReferenceStart,
    DecimalCharacterReferenceStart,
    HexadecimalCharacterReference,
    DecimalCharacterReference,
    NumericCharacterReferenceEnd,
}

/// What a `<` turned out to start.
enum Markup {
    Token(Token),
    /// Not markup after all: the characters are text.
    Text(&'static str),
    /// Nothing to emit (`</>`).
    Skip,
}

type AttributeNames = HashSet<String>;

struct TagAttributes {
    names: AttributeNames,
    longest_name: usize,
    bytes_left: usize,
}

fn is_space(c: char) -> bool {
    matches!(c, '\t' | '\n' | '\u{c}' | ' ')
}

fn is_noncharacter(c: u32) -> bool {
    (0xfdd0..=0xfdef).contains(&c) || c & 0xffff >= 0xfffe
}

fn is_non_whitespace_control(c: u32) -> bool {
    matches!(c, 0x01..=0x08 | 0x0b | 0x0e..=0x1f | 0x7f..=0x9f)
}

/// The tokenizer over preprocessed input (newlines already normalized).
#[derive(Clone, Debug)]
pub struct Tokenizer<'a> {
    input: Cow<'a, str>,
    pos: usize,
    buffer_limit: usize,
    reported_input_error_at: Option<usize>,
    unfinished_pi_target_end: Option<SourcePosition>,
    line: u32,
    column: u32,
    state: TokenizerState,
    last_start_tag: Option<String>,
    pub(crate) errors: ParseErrors,
    /// Whether `<![CDATA[` starts a CDATA section: the adjusted current node is not an
    /// HTML element (13.2.5.42).
    cdata_allowed: bool,
}

impl Tokenizer<'static> {
    pub fn new(input: &str) -> Self {
        Self::from_input(Cow::Owned(input.into()), usize::MAX)
    }
}

impl<'a> Tokenizer<'a> {
    pub(crate) fn borrowed(input: &'a str, buffer_limit: usize) -> Self {
        Self::from_input(Cow::Borrowed(input), buffer_limit)
    }

    fn from_input(input: Cow<'a, str>, buffer_limit: usize) -> Self {
        Tokenizer {
            input,
            pos: 0,
            buffer_limit,
            reported_input_error_at: None,
            unfinished_pi_target_end: None,
            line: 1,
            column: 1,
            state: TokenizerState::Data,
            last_start_tag: None,
            errors: ParseErrors::default(),
            cdata_allowed: false,
        }
    }

    /// The tree builder's hook for the markup declaration open state: whether there is an
    /// adjusted current node and it is not an element in the HTML namespace. Set before each
    /// token ([`crate::tree_builder::TreeBuilder::adjusted_current_node_is_foreign`]).
    pub fn set_cdata_allowed(&mut self, allowed: bool) {
        self.cdata_allowed = allowed;
    }

    pub fn state(&self) -> TokenizerState {
        self.state
    }

    /// Switches state, as the tree builder does after `<title>`, `<style>`, `<script>`,
    /// `<plaintext>` and the like.
    pub fn set_state(&mut self, state: TokenizerState) {
        self.state = state;
    }

    /// Initialize the appropriate-end-tag check when tokenization begins in a text state.
    /// The name is the lowercase name of a previously emitted start tag.
    pub fn set_last_start_tag(&mut self, name: Option<&str>) {
        self.last_start_tag = name.map(str::to_owned);
    }

    /// Where the next character is.
    pub fn position(&self) -> SourcePosition {
        SourcePosition {
            line: self.line,
            column: self.column,
        }
    }

    /// Position immediately after the target if EOF discarded a processing
    /// instruction. The parse error itself is raised at the EOF cursor.
    pub fn unfinished_pi_target_end(&self) -> Option<SourcePosition> {
        self.unfinished_pi_target_end
    }

    /// The parse errors found so far, handed over.
    pub fn take_errors(&mut self) -> Vec<ParseError> {
        std::mem::take(&mut self.errors.kept)
    }

    /// The next token; [`Token::Eof`] at the end, and again after it.
    pub fn next_token(&mut self) -> Token {
        self.next_token_with_attribute_budget(usize::MAX)
            .expect("unlimited attribute budget")
    }

    /// Stop within a token when its buffer limit or attribute byte budget is
    /// exceeded. A partial token is never emitted.
    pub(crate) fn next_token_with_attribute_budget(&mut self, remaining: usize) -> Option<Token> {
        let token = match self.state {
            TokenizerState::PlainText => self.plaintext(),
            TokenizerState::CdataSection => match self.cdata_section()? {
                Some(token) => Some(token),
                None => self.data(remaining),
            },
            TokenizerState::RcData => self.raw_text(true, remaining),
            TokenizerState::RawText => self.raw_text(false, remaining),
            TokenizerState::ScriptData
            | TokenizerState::ScriptDataEscaped
            | TokenizerState::ScriptDataEscapedDash
            | TokenizerState::ScriptDataEscapedDashDash
            | TokenizerState::ScriptDataDoubleEscaped
            | TokenizerState::ScriptDataDoubleEscapedDash
            | TokenizerState::ScriptDataDoubleEscapedDashDash => self.script_data(remaining),
            _ => self.data(remaining),
        }?;
        if let Token::StartTag(tag) = &token {
            self.last_start_tag = Some(tag.name.clone());
        }
        Some(token)
    }

    // ---- reading the input ----

    fn remaining_input(&self) -> &str {
        &self.input[self.pos..]
    }

    fn peek(&self, offset: usize) -> Option<char> {
        self.remaining_input().chars().nth(offset)
    }

    /// Report preprocessing errors when the state first reads a character, including a
    /// character that will be reconsumed. Lookahead alone does not consume input.
    fn read_input(&mut self) -> Option<char> {
        let c = self.peek(0)?;
        let code = if is_non_whitespace_control(c as u32) {
            ParseErrorCode::ControlCharacterInInputStream
        } else if c as u32 >= 0xfdd0 && is_noncharacter(c as u32) {
            ParseErrorCode::NoncharacterInInputStream
        } else {
            return Some(c);
        };
        if self.reported_input_error_at != Some(self.pos) {
            self.error(code);
            self.reported_input_error_at = Some(self.pos);
        }
        Some(c)
    }

    fn bump(&mut self) -> Option<char> {
        let c = self.read_input()?;
        self.pos += c.len_utf8();
        if c == '\n' {
            self.line = self.line.saturating_add(1);
            self.column = 1;
        } else {
            self.column = self.column.saturating_add(1);
        }
        Some(c)
    }

    /// Consume a character in a state that diagnoses and replaces nulls.
    fn bump_replacing_null(&mut self) -> Option<char> {
        if self.peek(0) == Some('\0') {
            self.error(ParseErrorCode::UnexpectedNullCharacter);
            self.bump();
            Some('\u{fffd}')
        } else {
            self.bump()
        }
    }

    fn bump_n(&mut self, n: usize) {
        for _ in 0..n {
            self.bump();
        }
    }

    fn lookahead(&self, s: &str) -> bool {
        self.remaining_input().starts_with(s)
    }

    fn lookahead_ignore_case(&self, s: &str) -> bool {
        self.remaining_input()
            .as_bytes()
            .get(..s.len())
            .is_some_and(|prefix| prefix.eq_ignore_ascii_case(s.as_bytes()))
    }

    fn check_buffer(&self, len: usize) -> Option<()> {
        (len <= self.buffer_limit).then_some(())
    }

    fn skip_spaces(&mut self) {
        while self.peek(0).is_some_and(is_space) {
            self.bump();
        }
    }

    fn error(&mut self, code: ParseErrorCode) {
        let position = self.position();
        self.errors.record(position, || code);
    }

    /// The state diagnoses this character before reconsuming it in another state.
    fn error_on_current_input(&mut self, code: ParseErrorCode) {
        self.read_input();
        self.error(code);
    }

    // ---- the states ----

    fn data(&mut self, remaining: usize) -> Option<Token> {
        let mut text = String::new();
        while let Some(c) = self.peek(0) {
            match c {
                // the text before markup is returned first, the markup not yet read: the
                // tree builder's answer to the text (the CDATA hook) applies to what follows
                // (a `<` that cannot start markup is text, and stays in the run)
                '<' if !text.is_empty()
                    && self
                        .peek(1)
                        .is_some_and(|c| c.is_ascii_alphabetic() || matches!(c, '!' | '/' | '?')) =>
                {
                    return Some(Token::Characters(text));
                }
                '<' => match self.markup(remaining)? {
                    Markup::Token(token) => return Some(token),
                    Markup::Text(chars) => text.push_str(chars),
                    Markup::Skip => {}
                },
                '&' => {
                    self.bump();
                    self.text_reference(&mut text)?;
                }
                '\0' => {
                    // emitted as it is: the tree builder drops it in HTML content and makes
                    // it U+FFFD in foreign content
                    self.error(ParseErrorCode::UnexpectedNullCharacter);
                    text.push('\0');
                    self.bump();
                }
                c => {
                    text.push(c);
                    self.bump();
                }
            }
            self.check_buffer(text.len())?;
        }
        Some(if text.is_empty() {
            Token::Eof
        } else {
            Token::Characters(text)
        })
    }

    fn plaintext(&mut self) -> Option<Token> {
        let mut text = String::new();
        while let Some(c) = self.bump_replacing_null() {
            text.push(c);
            self.check_buffer(text.len())?;
        }
        Some(if text.is_empty() {
            Token::Eof
        } else {
            Token::Characters(text)
        })
    }

    /// RCDATA and RAWTEXT: text up to the appropriate end tag (the last start
    /// tag's name), which is then tokenized in the data state.
    fn raw_text(&mut self, character_references: bool, remaining: usize) -> Option<Token> {
        let mut text = String::new();
        while let Some(c) = self.peek(0) {
            if c == '<' && self.at_appropriate_end_tag() {
                self.state = TokenizerState::Data;
                break;
            }
            if c == '&' && character_references {
                self.bump();
                self.text_reference(&mut text)?;
            } else {
                text.push(self.bump_replacing_null().expect("peeked text character"));
            }
            self.check_buffer(text.len())?;
        }
        if !text.is_empty() {
            Some(Token::Characters(text))
        } else if self.state == TokenizerState::Data {
            self.data(remaining)
        } else {
            Some(Token::Eof)
        }
    }

    /// Script data, including comment-like escapes (HTML 13.2.5.4, 13.2.5.15-32).
    /// A delimited `<script` in escaped text starts a double escape. Its closing
    /// `</script` is still text, even when it looks like the appropriate end tag.
    fn script_data(&mut self, remaining: usize) -> Option<Token> {
        use TokenizerState::{
            ScriptData, ScriptDataDoubleEscaped as Double, ScriptDataDoubleEscapedDash as DoubleDash,
            ScriptDataDoubleEscapedDashDash as DoubleDashDash, ScriptDataEscaped as Escaped,
            ScriptDataEscapedDash as EscapedDash, ScriptDataEscapedDashDash as EscapedDashDash,
        };
        let mut text = String::new();
        while let Some(c) = self.peek(0) {
            let double = matches!(self.state, Double | DoubleDash | DoubleDashDash);
            if c == '<' && !double && self.at_appropriate_end_tag() {
                self.state = TokenizerState::Data;
                return if text.is_empty() {
                    self.data(remaining)
                } else {
                    Some(Token::Characters(text))
                };
            }
            if self.state == ScriptData && c == '<' && self.lookahead("<!--") {
                self.bump_n(4);
                text.push_str("<!--");
                self.check_buffer(text.len())?;
                self.state = EscapedDashDash;
                continue;
            }
            if self.state != ScriptData && c == '<' {
                let marker = if double { "</script" } else { "<script" };
                if self.lookahead_ignore_case(marker)
                    && self
                        .peek(marker.len())
                        .is_some_and(|d| is_space(d) || matches!(d, '/' | '>'))
                {
                    // Emit the spelling and delimiter unchanged.
                    for _ in 0..=marker.len() {
                        text.push(self.bump().expect("peeked script marker"));
                    }
                    self.check_buffer(text.len())?;
                    self.state = if double { Escaped } else { Double };
                    continue;
                }
            }
            self.state = match (self.state, c) {
                (ScriptData, _) | (EscapedDashDash | DoubleDashDash, '>') => ScriptData,
                (Escaped, '-') => EscapedDash,
                (EscapedDash | EscapedDashDash, '-') => EscapedDashDash,
                (Double, '-') => DoubleDash,
                (DoubleDash | DoubleDashDash, '-') => DoubleDashDash,
                _ if double => Double,
                _ => Escaped,
            };
            if c == '\0' {
                self.error(ParseErrorCode::UnexpectedNullCharacter);
                text.push('\u{fffd}');
            } else {
                text.push(c);
            }
            self.bump();
            self.check_buffer(text.len())?;
        }
        if self.state != ScriptData {
            self.error(ParseErrorCode::EofInScriptHtmlCommentLikeText);
            self.state = ScriptData;
        }
        Some(if text.is_empty() {
            Token::Eof
        } else {
            Token::Characters(text)
        })
    }

    fn at_appropriate_end_tag(&self) -> bool {
        let Some(name) = &self.last_start_tag else {
            return false;
        };
        if !(self.peek(0) == Some('<') && self.peek(1) == Some('/')) {
            return false;
        }
        // The end tag name states accumulate only ASCII letters in the candidate.
        // The tree builder normally selects a letter-only name, but the public
        // tokenizer can enter one of these states after any start tag.
        let mut candidate = self.remaining_input().bytes().skip(2);
        for c in name.bytes() {
            if !c.is_ascii_alphabetic() || !candidate.next().is_some_and(|p| p.eq_ignore_ascii_case(&c)) {
                return false;
            }
        }
        candidate
            .next()
            .is_some_and(|b| is_space(char::from(b)) || matches!(b, b'/' | b'>'))
    }

    /// At a `<`: a tag, a comment, a processing instruction, a DOCTYPE, or text.
    fn markup(&mut self, remaining: usize) -> Option<Markup> {
        Some(match self.peek(1) {
            Some('!') => {
                self.bump_n(2);
                self.markup_declaration()?.map_or(Markup::Skip, Markup::Token)
            }
            Some('/') => {
                self.bump_n(2);
                match self.peek(0) {
                    Some(c) if c.is_ascii_alphabetic() => Markup::Token(self.tag(true, remaining)?),
                    Some('>') => {
                        self.error(ParseErrorCode::MissingEndTagName);
                        self.bump();
                        Markup::Skip
                    }
                    None => {
                        self.error(ParseErrorCode::EofBeforeTagName);
                        Markup::Text("</")
                    }
                    Some(_) => {
                        self.error_on_current_input(ParseErrorCode::InvalidFirstCharacterOfTagName);
                        Markup::Token(self.bogus_comment(String::new())?)
                    }
                }
            }
            Some(c) if c.is_ascii_alphabetic() => {
                self.bump();
                Markup::Token(self.tag(false, remaining)?)
            }
            Some('?') => {
                self.bump_n(2);
                Markup::Token(self.processing_instruction()?)
            }
            None => {
                self.bump();
                self.error(ParseErrorCode::EofBeforeTagName);
                Markup::Text("<")
            }
            Some(_) => {
                self.bump();
                self.error_on_current_input(ParseErrorCode::InvalidFirstCharacterOfTagName);
                Markup::Text("<")
            }
        })
    }

    /// A start or end tag, from its name's first character.
    fn tag(&mut self, end: bool, remaining: usize) -> Option<Token> {
        let mut tag = Tag::default();
        let mut attributes = TagAttributes {
            names: AttributeNames::default(),
            longest_name: 0,
            bytes_left: remaining,
        };
        while let Some(c) = self.peek(0) {
            if is_space(c) || c == '/' || c == '>' {
                break;
            }
            let c = self.bump_replacing_null().expect("peeked tag name character");
            tag.name.push(c.to_ascii_lowercase());
            self.check_buffer(tag.name.len())?;
        }
        loop {
            self.skip_spaces();
            match self.peek(0) {
                None => {
                    self.error(ParseErrorCode::EofInTag);
                    return Some(Token::Eof);
                }
                Some('>') => break,
                Some('/') => {
                    self.bump();
                    if self.peek(0) == Some('>') {
                        tag.self_closing = true;
                        break;
                    }
                    if self.peek(0).is_some() {
                        self.error_on_current_input(ParseErrorCode::UnexpectedSolidusInTag);
                    }
                }
                Some(_) => self.attribute(&mut tag.attrs, &mut attributes)?,
            }
        }
        if end {
            if !tag.attrs.is_empty() {
                self.error(ParseErrorCode::EndTagWithAttributes);
                tag.attrs.clear();
            }
            if tag.self_closing {
                self.error(ParseErrorCode::EndTagWithTrailingSolidus);
            }
        }
        self.bump(); // The '>' that triggered tag emission.
        Some(if end { Token::EndTag(tag) } else { Token::StartTag(tag) })
    }

    /// One attribute: its name, then `=` and a quoted or unquoted value if there is one.
    fn attribute(&mut self, attrs: &mut Vec<Attribute>, tag: &mut TagAttributes) -> Option<()> {
        // A duplicate costs no bytes, even if the first spelling used up the budget.
        // Beyond the longest stored name a candidate can only be a new attribute.
        let name_limit = tag.bytes_left.max(tag.longest_name);
        if name_limit == 0 {
            return None;
        }
        let mut name = String::new();
        if self.peek(0) == Some('=') {
            self.error(ParseErrorCode::UnexpectedEqualsSignBeforeAttributeName);
            self.bump();
            name.push('=');
        }
        while let Some(c) = self.peek(0) {
            if is_space(c) || c == '/' || c == '>' || c == '=' {
                break;
            }
            if matches!(c, '"' | '\'' | '<') {
                self.error(ParseErrorCode::UnexpectedCharacterInAttributeName);
            }
            let c = self.bump_replacing_null().expect("peeked attribute name character");
            if c.len_utf8() > name_limit - name.len() {
                return None;
            }
            name.push(c.to_ascii_lowercase());
        }
        // The attribute name state checks for a duplicate upon leaving the state.
        // A discarded attribute's value is still tokenized and may report later errors.
        let duplicate = !tag.names.insert(name.as_str().into());
        if duplicate {
            self.error(ParseErrorCode::DuplicateAttribute);
        } else {
            tag.bytes_left = tag.bytes_left.checked_sub(name.len())?;
            tag.longest_name = tag.longest_name.max(name.len());
        }
        self.skip_spaces();
        let mut value = String::new();
        let mut append = |c: char| {
            if !duplicate {
                tag.bytes_left = tag.bytes_left.checked_sub(c.len_utf8())?;
                value.push(c);
            }
            Some(())
        };
        if self.peek(0) == Some('=') {
            self.bump();
            self.skip_spaces();
            match self.peek(0) {
                Some(q @ ('"' | '\'')) => {
                    self.bump();
                    loop {
                        match self.bump_replacing_null() {
                            // The enclosing tag consumes EOF and reports the unfinished tag.
                            None => break,
                            Some(c) if c == q => {
                                if self.peek(0).is_some_and(|c| !is_space(c) && !matches!(c, '/' | '>')) {
                                    self.error_on_current_input(ParseErrorCode::MissingWhitespaceBetweenAttributes);
                                }
                                break;
                            }
                            Some('&') => self.character_reference(true, &mut append)?,
                            Some(c) => append(c)?,
                        }
                    }
                }
                Some('>') => self.error(ParseErrorCode::MissingAttributeValue),
                _ => {
                    while let Some(c) = self.peek(0) {
                        if is_space(c) || c == '>' {
                            break;
                        }
                        if c == '&' {
                            self.bump();
                            self.character_reference(true, &mut append)?;
                        } else {
                            if matches!(c, '"' | '\'' | '<' | '=' | '`') {
                                self.error(ParseErrorCode::UnexpectedCharacterInUnquotedAttributeValue);
                            }
                            append(self.bump_replacing_null().expect("peeked attribute value character"))?;
                        }
                    }
                }
            }
        }
        if !duplicate {
            attrs.push(Attribute::new(name, value));
        }
        Some(())
    }

    /// After `<!`: a comment, a DOCTYPE, or a bogus comment.
    fn markup_declaration(&mut self) -> Option<Option<Token>> {
        if self.lookahead("--") {
            self.bump_n(2);
            return Some(Some(self.comment()?));
        }
        if self.lookahead_ignore_case("doctype") {
            self.bump_n(7);
            return Some(Some(self.doctype()?));
        }
        if self.lookahead("[CDATA[") {
            self.bump_n("[CDATA".len());
            if self.cdata_allowed {
                self.bump();
                return self.cdata_section();
            }
            self.error(ParseErrorCode::CdataInHtmlContent);
            self.bump();
            return Some(Some(self.bogus_comment("[CDATA[".into())?));
        }
        self.error_on_current_input(ParseErrorCode::IncorrectlyOpenedComment);
        Some(Some(self.bogus_comment(String::new())?))
    }

    /// A CDATA section's contents, up to `]]>`, as text (U+0000 included, as the standard
    /// emits it).
    fn cdata_section(&mut self) -> Option<Option<Token>> {
        let mut text = String::new();
        loop {
            if self.lookahead("]]>") {
                self.bump_n(3);
                break;
            }
            match self.bump() {
                Some(c) => text.push(c),
                None => {
                    self.error(ParseErrorCode::EofInCdata);
                    break;
                }
            }
            self.check_buffer(text.len())?;
        }
        self.state = TokenizerState::Data;
        Some((!text.is_empty()).then_some(Token::Characters(text)))
    }

    fn comment(&mut self) -> Option<Token> {
        if self.lookahead("->") {
            self.bump();
        }
        if self.peek(0) == Some('>') {
            self.error(ParseErrorCode::AbruptClosingOfEmptyComment);
            self.bump();
            return Some(Token::Comment(String::new()));
        }
        use TokenizerState::{Comment, CommentEnd, CommentEndBang, CommentEndDash};
        let mut state = Comment;
        let mut text = String::new();
        while let Some(c) = self.peek(0) {
            match (state, c) {
                (Comment, '<') if self.lookahead("<!--") => {
                    self.bump_n(4);
                    text.push_str("<!");
                    self.check_buffer(text.len())?;
                    if self.peek(0).is_some_and(|c| c != '>') {
                        self.error_on_current_input(ParseErrorCode::NestedComment);
                    }
                    state = CommentEnd;
                    continue;
                }
                (Comment, '-') => state = CommentEndDash,
                (Comment, '\0') => {
                    self.error(ParseErrorCode::UnexpectedNullCharacter);
                    text.push('\u{fffd}');
                }
                (Comment, _) => text.push(c),
                (CommentEndDash, '-') => state = CommentEnd,
                (CommentEnd, '-') => text.push('-'),
                (CommentEnd, '!') => state = CommentEndBang,
                (CommentEnd | CommentEndBang, '>') => {
                    if state == CommentEndBang {
                        self.error(ParseErrorCode::IncorrectlyClosedComment);
                    }
                    self.bump();
                    return Some(Token::Comment(text));
                }
                _ => {
                    // Pending delimiters are appended only when they turn out to be text.
                    // Reconsume this character, including a new dash following "--!".
                    text.push_str(match state {
                        CommentEndDash => "-",
                        CommentEnd => "--",
                        _ => "--!",
                    });
                    self.check_buffer(text.len())?;
                    state = Comment;
                    continue;
                }
            }
            self.bump();
            self.check_buffer(text.len())?;
        }
        self.error(ParseErrorCode::EofInComment);
        Some(Token::Comment(text))
    }

    // HTML 13.2.5.72-76. Leave an invalid character for bogus comment to consume.
    fn processing_instruction(&mut self) -> Option<Token> {
        use ParseErrorCode::*;
        let mut target = String::new();
        while let Some(c) = self.read_input() {
            if c.is_ascii_alphabetic() || c == '_' || (!target.is_empty() && (c.is_ascii_digit() || c == '-')) {
                target.push(c);
                self.bump();
                self.check_buffer(target.len())?;
                continue;
            }
            let error = if target.is_empty() {
                InvalidFirstCharacterOfProcessingInstructionTarget
            } else if !is_space(c) && !matches!(c, '?' | '>') {
                InvalidProcessingInstructionTarget
            } else if target.eq_ignore_ascii_case("xml") || target.eq_ignore_ascii_case("xml-stylesheet") {
                DisallowedProcessingInstructionTarget
            } else {
                break;
            };
            self.error(error);
            target.insert(0, '?');
            return self.bogus_comment(target);
        }
        let target_end = self.position();
        self.skip_spaces();
        let mut data = String::new();
        while let Some(c) = self.bump_replacing_null() {
            if c == '>' {
                // Only the final pending '?' belongs to the terminator.
                if data.ends_with('?') {
                    data.pop();
                }
                self.check_buffer(target.len() + data.len())?;
                return Some(Token::ProcessingInstruction { target, data });
            }
            data.push(c);
            // One pending '?' may still turn out to be the delimiter.
            self.check_buffer(target.len() + data.len() - usize::from(c == '?'))?;
        }
        self.unfinished_pi_target_end = Some(target_end);
        self.error(EofInProcessingInstruction);
        Some(Token::Eof)
    }

    fn bogus_comment(&mut self, mut text: String) -> Option<Token> {
        self.check_buffer(text.len())?;
        while let Some(c) = self.bump_replacing_null() {
            match c {
                '>' => break,
                c => text.push(c),
            }
            self.check_buffer(text.len())?;
        }
        Some(Token::Comment(text))
    }

    /// After `<!DOCTYPE`: the name, followed by optional public and system identifiers.
    fn doctype(&mut self) -> Option<Token> {
        let mut d = DoctypeToken::default();
        if self.peek(0).is_some_and(|c| !is_space(c) && c != '>') {
            self.error_on_current_input(ParseErrorCode::MissingWhitespaceBeforeDoctypeName);
        }
        self.skip_spaces();
        if self.peek(0) == Some('>') {
            self.error(ParseErrorCode::MissingDoctypeName);
            self.bump();
            d.force_quirks = true;
            return Some(Token::Doctype(d));
        }
        let mut name = String::new();
        while let Some(c) = self.peek(0) {
            if is_space(c) || c == '>' {
                break;
            }
            if c == '\0' {
                self.error(ParseErrorCode::UnexpectedNullCharacter);
                name.push('\u{fffd}');
            } else {
                name.push(c.to_ascii_lowercase());
            }
            self.bump();
            self.check_buffer(name.len())?;
        }
        if !name.is_empty() {
            d.name = Some(name);
        }
        self.skip_spaces();
        if self.doctype_end(&mut d) {
            return Some(Token::Doctype(d));
        }
        let public = self.lookahead_ignore_case("public");
        if !public && !self.lookahead_ignore_case("system") {
            self.error_on_current_input(ParseErrorCode::InvalidCharacterSequenceAfterDoctypeName);
            d.force_quirks = true;
            self.bogus_doctype();
            return Some(Token::Doctype(d));
        }
        self.bump_n(6); // Both keywords have six letters.
        if matches!(self.peek(0), Some('"' | '\'')) {
            self.error(if public {
                ParseErrorCode::MissingWhitespaceAfterDoctypePublicKeyword
            } else {
                ParseErrorCode::MissingWhitespaceAfterDoctypeSystemKeyword
            });
        }
        self.skip_spaces();
        if !self.doctype_identifier(&mut d, public)? {
            return Some(Token::Doctype(d));
        }
        if public {
            let separated = self.peek(0).is_some_and(is_space);
            self.skip_spaces();
            if self.doctype_end(&mut d) {
                return Some(Token::Doctype(d));
            }
            if !separated && matches!(self.peek(0), Some('"' | '\'')) {
                self.error(ParseErrorCode::MissingWhitespaceBetweenDoctypePublicAndSystemIdentifiers);
            }
            if !self.doctype_identifier(&mut d, false)? {
                return Some(Token::Doctype(d));
            }
        }
        self.skip_spaces();
        if !self.doctype_end(&mut d) {
            // A bogus tail *after* a complete system identifier preserves the quirks flag.
            self.error_on_current_input(ParseErrorCode::UnexpectedCharacterAfterDoctypeSystemIdentifier);
            self.bogus_doctype();
        }
        Some(Token::Doctype(d))
    }

    /// A normal end to a DOCTYPE state, or the EOF error outside the bogus state.
    fn doctype_end(&mut self, d: &mut DoctypeToken) -> bool {
        match self.peek(0) {
            Some('>') => {
                self.bump();
                true
            }
            None => {
                self.error(ParseErrorCode::EofInDoctype);
                d.force_quirks = true;
                true
            }
            Some(_) => false,
        }
    }

    /// Read one quoted identifier. On failure finish the token before returning.
    fn doctype_identifier(&mut self, d: &mut DoctypeToken, public: bool) -> Option<bool> {
        let Some(quote @ ('"' | '\'')) = self.peek(0) else {
            d.force_quirks = true;
            match self.peek(0) {
                None => self.error(ParseErrorCode::EofInDoctype),
                Some('>') => {
                    self.error(if public {
                        ParseErrorCode::MissingDoctypePublicIdentifier
                    } else {
                        ParseErrorCode::MissingDoctypeSystemIdentifier
                    });
                    self.bump();
                }
                Some(_) => {
                    self.error_on_current_input(if public {
                        ParseErrorCode::MissingQuoteBeforeDoctypePublicIdentifier
                    } else {
                        ParseErrorCode::MissingQuoteBeforeDoctypeSystemIdentifier
                    });
                    self.bogus_doctype();
                }
            }
            return Some(false);
        };
        self.bump();
        let used = d.name.as_ref().map_or(0, String::len) + d.public_id.as_ref().map_or(0, String::len);
        let id = if public { &mut d.public_id } else { &mut d.system_id }.insert(String::new());
        while let Some(c) = self.peek(0) {
            if c == quote {
                self.bump();
                return Some(true);
            }
            if c == '>' {
                self.error(if public {
                    ParseErrorCode::AbruptDoctypePublicIdentifier
                } else {
                    ParseErrorCode::AbruptDoctypeSystemIdentifier
                });
                self.bump();
                d.force_quirks = true;
                return Some(false);
            }
            if c == '\0' {
                self.error(ParseErrorCode::UnexpectedNullCharacter);
                id.push('\u{fffd}');
            } else {
                id.push(c);
            }
            self.bump();
            self.check_buffer(used + id.len())?;
        }
        self.error(ParseErrorCode::EofInDoctype);
        d.force_quirks = true;
        Some(false)
    }

    fn bogus_doctype(&mut self) {
        while let Some(c) = self.peek(0) {
            if c == '\0' {
                self.error(ParseErrorCode::UnexpectedNullCharacter);
            }
            self.bump();
            if c == '>' {
                break;
            }
        }
    }

    fn text_reference(&mut self, out: &mut String) -> Option<()> {
        let limit = self.buffer_limit;
        self.character_reference(false, |c| {
            out.push(c);
            (out.len() <= limit).then_some(())
        })
    }

    /// After `&`: emit the reference, or its original spelling. The attribute sink
    /// can stop even in the middle of an unknown name in the ambiguous ampersand state.
    fn character_reference(&mut self, in_attribute: bool, mut emit: impl FnMut(char) -> Option<()>) -> Option<()> {
        match self.peek(0) {
            Some('#') => {
                self.bump();
                let hex = matches!(self.peek(0), Some('x' | 'X'));
                let prefix = if hex { self.bump() } else { None };
                let radix = if hex { 16 } else { 10 };
                let mut number: u32 = 0;
                let mut any_digit = false;
                while let Some(d) = self.peek(0).and_then(|c| c.to_digit(radix)) {
                    self.bump();
                    number = number.saturating_mul(radix).saturating_add(d).min(0x11_0000);
                    any_digit = true;
                }
                if !any_digit {
                    self.error_on_current_input(ParseErrorCode::AbsenceOfDigitsInNumericCharacterReference);
                    emit('&')?;
                    emit('#')?;
                    if let Some(x) = prefix {
                        emit(x)?;
                    }
                    return Some(());
                }
                if self.peek(0) == Some(';') {
                    self.bump();
                } else {
                    self.error_on_current_input(ParseErrorCode::MissingSemicolonAfterCharacterReference);
                }
                match number {
                    0 => self.error(ParseErrorCode::NullCharacterReference),
                    0x11_0000.. => self.error(ParseErrorCode::CharacterReferenceOutsideUnicodeRange),
                    0xd800..=0xdfff => self.error(ParseErrorCode::SurrogateCharacterReference),
                    n if is_noncharacter(n) => self.error(ParseErrorCode::NoncharacterCharacterReference),
                    n if n == 0x0d || is_non_whitespace_control(n) => {
                        self.error(ParseErrorCode::ControlCharacterReference)
                    }
                    _ => {}
                }
                emit(numeric_value(number))?;
            }
            Some(c) if c.is_ascii_alphanumeric() => {
                match match_named(self.remaining_input()) {
                    Some(m) => {
                        let next = self.remaining_input().as_bytes().get(m.len).copied();
                        if in_attribute && !m.semicolon && next.is_some_and(|n| n == b'=' || n.is_ascii_alphanumeric())
                        {
                            // historical: left as written inside an attribute value
                            return emit('&');
                        }
                        self.bump_n(m.len);
                        if !m.semicolon {
                            self.error(ParseErrorCode::MissingSemicolonAfterCharacterReference);
                        }
                        for c in m.value.chars() {
                            emit(c)?;
                        }
                    }
                    None => {
                        emit('&')?;
                        // Ambiguous ampersand state: emit the name as it is consumed.
                        // A following semicolon gets the diagnostic at its own position.
                        while let Some(c) = self.peek(0).filter(char::is_ascii_alphanumeric) {
                            self.bump();
                            emit(c)?;
                        }
                        if self.peek(0) == Some(';') {
                            self.error(ParseErrorCode::UnknownNamedCharacterReference);
                        }
                    }
                }
            }
            _ => emit('&')?,
        }
        Some(())
    }
}
