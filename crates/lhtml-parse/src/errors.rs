//! Parse errors: collected with the document, never thrown.

use std::fmt;

/// Where in the decoded, preprocessed input something was found (1-based line and column,
/// counted in characters).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct SourcePosition {
    pub line: u32,
    pub column: u32,
}

/// One parse error. The page is still parsed: the standard says what follows each one.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ParseError {
    pub code: ParseErrorCode,
    pub position: SourcePosition,
}

/// Each producer emits errors in source order. Keeping its first N is sufficient
/// to recover the first N of their stable, position-sorted merge.
#[derive(Clone, Debug)]
pub(crate) struct ParseErrors {
    pub(crate) kept: Vec<ParseError>,
    /// Errors omitted or truncated, saturating at `usize::MAX`.
    pub(crate) dropped: usize,
    limit: usize,
}

impl Default for ParseErrors {
    fn default() -> Self {
        Self {
            kept: Vec::new(),
            dropped: 0,
            limit: usize::MAX,
        }
    }
}

impl ParseErrors {
    pub(crate) fn set_limit(&mut self, limit: usize) {
        self.limit = limit;
        // Fragment scaffold construction can already have reported a tree limit.
        self.dropped = self.dropped.saturating_add(self.kept.len().saturating_sub(limit));
        self.kept.truncate(limit);
    }

    pub(crate) fn record(&mut self, position: SourcePosition, code: impl FnOnce() -> ParseErrorCode) {
        if self.kept.len() < self.limit {
            self.kept.push(ParseError { code: code(), position });
        } else {
            self.dropped = self.dropped.saturating_add(1);
        }
    }
}

impl fmt::Display for ParseError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "{}:{}: {}",
            self.position.line,
            self.position.column,
            self.code.name()
        )
    }
}

/// The HTML standard's named parse errors (section 13.2.2), and tree construction's, which
/// the standard leaves unnamed.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum ParseErrorCode {
    AbruptClosingOfEmptyComment,
    AbruptDoctypePublicIdentifier,
    AbruptDoctypeSystemIdentifier,
    AbsenceOfDigitsInNumericCharacterReference,
    CdataInHtmlContent,
    CharacterReferenceOutsideUnicodeRange,
    ControlCharacterInInputStream,
    ControlCharacterReference,
    DuplicateAttribute,
    EndTagWithAttributes,
    EndTagWithTrailingSolidus,
    EofBeforeTagName,
    EofInCdata,
    EofInComment,
    EofInDoctype,
    EofInScriptHtmlCommentLikeText,
    EofInTag,
    IncorrectlyClosedComment,
    IncorrectlyOpenedComment,
    InvalidCharacterSequenceAfterDoctypeName,
    InvalidFirstCharacterOfTagName,
    MissingAttributeValue,
    MissingDoctypeName,
    MissingDoctypePublicIdentifier,
    MissingDoctypeSystemIdentifier,
    MissingEndTagName,
    MissingQuoteBeforeDoctypePublicIdentifier,
    MissingQuoteBeforeDoctypeSystemIdentifier,
    MissingSemicolonAfterCharacterReference,
    MissingWhitespaceAfterDoctypePublicKeyword,
    MissingWhitespaceAfterDoctypeSystemKeyword,
    MissingWhitespaceBeforeDoctypeName,
    MissingWhitespaceBetweenAttributes,
    MissingWhitespaceBetweenDoctypePublicAndSystemIdentifiers,
    NestedComment,
    NoncharacterCharacterReference,
    NoncharacterInInputStream,
    NonVoidHtmlElementStartTagWithTrailingSolidus,
    NullCharacterReference,
    SurrogateCharacterReference,
    SurrogateInInputStream,
    UnexpectedCharacterAfterDoctypeSystemIdentifier,
    UnexpectedCharacterInAttributeName,
    UnexpectedCharacterInUnquotedAttributeValue,
    UnexpectedEqualsSignBeforeAttributeName,
    UnexpectedNullCharacter,
    InvalidFirstCharacterOfProcessingInstructionTarget,
    InvalidProcessingInstructionTarget,
    DisallowedProcessingInstructionTarget,
    EofInProcessingInstruction,
    UnexpectedSolidusInTag,
    UnknownNamedCharacterReference,
    /// A tree construction error: the standard names none, so this says what was met.
    TreeConstruction(String),
}

impl ParseErrorCode {
    /// The error's name as the standard writes it (`eof-in-tag`); a tree construction
    /// error's description.
    pub fn name(&self) -> &str {
        use ParseErrorCode::*;
        match self {
            AbruptClosingOfEmptyComment => "abrupt-closing-of-empty-comment",
            AbruptDoctypePublicIdentifier => "abrupt-doctype-public-identifier",
            AbruptDoctypeSystemIdentifier => "abrupt-doctype-system-identifier",
            AbsenceOfDigitsInNumericCharacterReference => "absence-of-digits-in-numeric-character-reference",
            CdataInHtmlContent => "cdata-in-html-content",
            CharacterReferenceOutsideUnicodeRange => "character-reference-outside-unicode-range",
            ControlCharacterInInputStream => "control-character-in-input-stream",
            ControlCharacterReference => "control-character-reference",
            DuplicateAttribute => "duplicate-attribute",
            EndTagWithAttributes => "end-tag-with-attributes",
            EndTagWithTrailingSolidus => "end-tag-with-trailing-solidus",
            EofBeforeTagName => "eof-before-tag-name",
            EofInCdata => "eof-in-cdata",
            EofInComment => "eof-in-comment",
            EofInDoctype => "eof-in-doctype",
            EofInScriptHtmlCommentLikeText => "eof-in-script-html-comment-like-text",
            EofInTag => "eof-in-tag",
            IncorrectlyClosedComment => "incorrectly-closed-comment",
            IncorrectlyOpenedComment => "incorrectly-opened-comment",
            InvalidCharacterSequenceAfterDoctypeName => "invalid-character-sequence-after-doctype-name",
            InvalidFirstCharacterOfTagName => "invalid-first-character-of-tag-name",
            MissingAttributeValue => "missing-attribute-value",
            MissingDoctypeName => "missing-doctype-name",
            MissingDoctypePublicIdentifier => "missing-doctype-public-identifier",
            MissingDoctypeSystemIdentifier => "missing-doctype-system-identifier",
            MissingEndTagName => "missing-end-tag-name",
            MissingQuoteBeforeDoctypePublicIdentifier => "missing-quote-before-doctype-public-identifier",
            MissingQuoteBeforeDoctypeSystemIdentifier => "missing-quote-before-doctype-system-identifier",
            MissingSemicolonAfterCharacterReference => "missing-semicolon-after-character-reference",
            MissingWhitespaceAfterDoctypePublicKeyword => "missing-whitespace-after-doctype-public-keyword",
            MissingWhitespaceAfterDoctypeSystemKeyword => "missing-whitespace-after-doctype-system-keyword",
            MissingWhitespaceBeforeDoctypeName => "missing-whitespace-before-doctype-name",
            MissingWhitespaceBetweenAttributes => "missing-whitespace-between-attributes",
            MissingWhitespaceBetweenDoctypePublicAndSystemIdentifiers => {
                "missing-whitespace-between-doctype-public-and-system-identifiers"
            }
            NestedComment => "nested-comment",
            NoncharacterCharacterReference => "noncharacter-character-reference",
            NoncharacterInInputStream => "noncharacter-in-input-stream",
            NonVoidHtmlElementStartTagWithTrailingSolidus => "non-void-html-element-start-tag-with-trailing-solidus",
            NullCharacterReference => "null-character-reference",
            SurrogateCharacterReference => "surrogate-character-reference",
            SurrogateInInputStream => "surrogate-in-input-stream",
            UnexpectedCharacterAfterDoctypeSystemIdentifier => "unexpected-character-after-doctype-system-identifier",
            UnexpectedCharacterInAttributeName => "unexpected-character-in-attribute-name",
            UnexpectedCharacterInUnquotedAttributeValue => "unexpected-character-in-unquoted-attribute-value",
            UnexpectedEqualsSignBeforeAttributeName => "unexpected-equals-sign-before-attribute-name",
            UnexpectedNullCharacter => "unexpected-null-character",
            InvalidFirstCharacterOfProcessingInstructionTarget => {
                "invalid-first-character-of-processing-instruction-target"
            }
            InvalidProcessingInstructionTarget => "invalid-processing-instruction-target",
            DisallowedProcessingInstructionTarget => "disallowed-processing-instruction-target",
            EofInProcessingInstruction => "eof-in-processing-instruction",
            UnexpectedSolidusInTag => "unexpected-solidus-in-tag",
            UnknownNamedCharacterReference => "unknown-named-character-reference",
            TreeConstruction(what) => what,
        }
    }
}
