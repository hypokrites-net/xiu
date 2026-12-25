//! CSS syntax (CSS Syntax Module Level 3): text to tokens, tokens to component values,
//! rules and declarations. Nothing here knows any property or selector.

mod parser;
mod tokenizer;

pub use parser::{
    AtRule, BlockItem, BlockKind, ComponentValue, Declaration, MAX_NESTING, QualifiedRule, Rule, block_contents,
    declarations, parse_component_values, parse_declaration_list, parse_stylesheet, rules,
};
pub use tokenizer::{Token, tokenize};
