//! Builds the parser from `src/parser.lalrpop`, and the table of the
//! keywords' spellings that syntax errors name tokens by, from the lexer.

extern crate lalrpop;

use std::env;
use std::fs;
use std::path::Path;

/// Generates the parser and the keyword table.
///
/// # Panics
///
/// If the parser can't be generated, or the lexer read or the table
/// written.
fn main() {
    // Naming any file here stops cargo rerunning this on every change,
    // so every input is named
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=src/parser.lalrpop");
    println!("cargo:rerun-if-changed=src/lexer.rs");
    lalrpop::process_root().unwrap();
    keyword_spellings();
}

/// Writes `keywords.rs` into `OUT_DIR`: a table of each keyword token's
/// name and its spelling, read from the lexer's arms of the form
/// `"word" => Tok::Name(`, so that the lexer stays the one place the
/// keywords are spelled. docs/lalrpop2bnf.py reads them the same way.
///
/// # Panics
///
/// If the lexer can't be read or the table written.
fn keyword_spellings() {
    let lexer = fs::read_to_string("src/lexer.rs").expect("read src/lexer.rs");
    let mut table = String::from(
        "/// Each keyword token's name and how it is spelled\n\
         pub(crate) const KEYWORDS: &[(&str, &str)] = &[\n",
    );
    for line in lexer.lines() {
        let line = line.trim();
        let Some(rest) = line.strip_prefix('"') else {
            continue;
        };
        let Some((word, rest)) = rest.split_once('"') else {
            continue;
        };
        let Some(tok) = rest.trim_start().strip_prefix("=> Tok::") else {
            continue;
        };
        let name: String = tok
            .chars()
            .take_while(|c| c.is_ascii_alphanumeric() || *c == '_')
            .collect();
        let is_word =
            word.chars().all(|c| c.is_ascii_alphanumeric() || c == '_');
        if is_word && !word.is_empty() && !name.is_empty() {
            table.push_str(&format!("    ({:?}, {:?}),\n", name, word));
        }
    }
    table.push_str("];\n");
    let out = Path::new(&env::var("OUT_DIR").unwrap()).join("keywords.rs");
    fs::write(out, table).expect("write keywords.rs");
}
