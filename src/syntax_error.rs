//! Messages for the syntax errors the parser finds, in the terms of the
//! script rather than of the grammar: where the error is, what was
//! there, and what could have been, as a script spells it.

use lalrpop_util::ParseError;

use crate::lexer::{LexicalError, Tok, TokLoc, PUNCTUATION};
use crate::parse::Place;

include!(concat!(env!("OUT_DIR"), "/keywords.rs"));

/// The tokens with no fixed spelling, by the grammar's names for them,
/// and how a message describes each.
const CLASSES: &[(&str, &str)] = &[
    ("TextString", "a text string, such as \"hello\\n\""),
    ("BytesStart", "a byte string, such as 0x[0d 0a]"),
    ("Digits", "a byte"),
    ("Float", "a number"),
    ("Integer", "a number"),
    ("Repeat", "a repetition, such as {2}"),
    ("RepeatLazy", "a repetition, such as {2}?"),
    ("Id", "a word"),
    ("Name", "a name, such as $reply"),
    ("XtceName", "an XTCE name, such as ${/SC/Tlm/HK}"),
    ("XtceTypePath", "an XTCE type, such as /SC/u16"),
];

/// The most tokens a message lists before it says how many more there
/// are.
const MOST_LISTED: usize = 6;

/// The tokens most often missing, listed first when there are more than
/// a message lists.
const FIRST: &[&str] = &[
    "Semicolon",
    "RParen",
    "RBrace",
    "RBracket",
    "LParen",
    "LBrace",
];

/// Describe a token the grammar names, as a script would write it.
///
/// # Arguments
///
/// * `name` - The grammar's name for the token, as the parser gives it
///
/// # Returns
///
/// The token's spelling in backquotes, or a description of what it
/// may be, or the name itself if neither is known.
fn describe(name: &str) -> String {
    let name = name.trim_matches('"');
    let spelled = PUNCTUATION
        .iter()
        .chain(KEYWORDS.iter())
        .find(|(tok, _)| *tok == name);
    if let Some((_, spelling)) = spelled {
        return format!("`{}`", spelling);
    }
    match CLASSES.iter().find(|(tok, _)| *tok == name) {
        Some((_, what)) => (*what).to_string(),
        None => name.to_string(),
    }
}

/// Say what could have come where the error is.
///
/// # Arguments
///
/// * `expected` - The grammar's names for the tokens that could have
///   come
///
/// # Returns
///
/// The list, as "`;`", "`(` or `{`" or "one of `;`, ..., or one of 40
/// others", or nothing if there are none.
fn expected_list(expected: &[String]) -> String {
    let mut names: Vec<&str> =
        expected.iter().map(|e| e.trim_matches('"')).collect();
    if names.len() > MOST_LISTED {
        names.sort_by_key(|n| {
            FIRST.iter().position(|f| f == n).unwrap_or(FIRST.len())
        });
    }
    let shown: Vec<String> = names
        .iter()
        .take(MOST_LISTED)
        .map(|n| describe(n))
        .collect();
    let more = names.len().saturating_sub(MOST_LISTED);
    match (shown.len(), more) {
        (0, _) => String::new(),
        (1, _) => format!("; expected {}", shown[0]),
        (_, 0) => {
            let (last, rest) = shown.split_last().unwrap();
            format!("; expected {} or {}", rest.join(", "), last)
        }
        _ => format!(
            "; expected {}, or one of {} other tokens",
            shown.join(", "),
            more
        ),
    }
}

/// Give a token as the script wrote it.
///
/// # Arguments
///
/// * `token` - The token
///
/// # Returns
///
/// The token's text, with the double quotes a text string's text is
/// read without.
fn shown_token(token: &Tok<'_>) -> String {
    match token {
        Tok::TextString(text) => format!("\"{}\"", text),
        _ => token.to_string(),
    }
}

/// Make the message for a syntax error.
///
/// # Arguments
///
/// * `error` - The parser's error
///
/// # Returns
///
/// The message, starting with the line and column, as other errors in a
/// script do.
pub(crate) fn message(
    error: &ParseError<TokLoc<'_>, Tok<'_>, LexicalError<'_>>,
) -> String {
    match error {
        ParseError::UnrecognizedToken {
            token: (start, token, _),
            expected,
        } => format!(
            "{}`{}` can't come here{}",
            start,
            shown_token(token),
            expected_list(expected)
        ),
        ParseError::UnrecognizedEOF { location, expected } => {
            let hint = if expected
                .iter()
                .any(|e| e.trim_matches('"') == "Semicolon")
            {
                ", perhaps without its `;`"
            } else {
                ""
            };
            format!(
                "{}the script ends in the middle of a command{}{}",
                location,
                hint,
                expected_list(expected)
            )
        }
        ParseError::ExtraToken {
            token: (start, token, _),
        } => format!(
            "{}`{}` can't come here: the script should end before it",
            start,
            shown_token(token)
        ),
        ParseError::InvalidToken { location } => {
            format!("{}this isn't anything a script can hold", location)
        }
        ParseError::User { error } => error.to_string(),
    }
}

/// Give where a syntax error is, for a program to point at.
///
/// # Arguments
///
/// * `error` - The error
///
/// # Returns
///
/// Its place: the line and column of the token it is at, or of the end
/// of the script; both are 0 for the end of the script before any token.
pub(crate) fn place(
    error: &ParseError<TokLoc<'_>, Tok<'_>, LexicalError<'_>>,
) -> Place {
    let at = |loc: &TokLoc<'_>| Place {
        line: loc.lineno(),
        column: loc.col(),
    };
    match error {
        ParseError::UnrecognizedToken {
            token: (start, _, _),
            ..
        }
        | ParseError::ExtraToken {
            token: (start, _, _),
        } => at(start),
        ParseError::UnrecognizedEOF { location, .. }
        | ParseError::InvalidToken { location } => at(location),
        ParseError::User { error } => error.place(),
    }
}

#[cfg(test)]
mod tests {
    use super::{describe, expected_list};

    #[test]
    fn tokens_are_named_as_a_script_spells_them() {
        assert_eq!(describe("LParen"), "`(`");
        assert_eq!(describe("\"Semicolon\""), "`;`");
        assert_eq!(describe("Try"), "`try`");
        assert_eq!(describe("ExitFailure"), "`failure`");
        assert_eq!(describe("Name"), "a name, such as $reply");
    }

    #[test]
    fn a_long_list_puts_what_is_most_often_missing_first() {
        let expected: Vec<String> = [
            "Amp",
            "AndAnd",
            "As",
            "Bang",
            "Bar",
            "Caret",
            "Comma",
            "Dash",
            "Semicolon",
        ]
        .iter()
        .map(|s| s.to_string())
        .collect();
        let list = expected_list(&expected);
        assert!(list.starts_with("; expected `;`, "), "{list}");
        assert!(list.ends_with("or one of 3 other tokens"), "{list}");
    }

    #[test]
    fn a_short_list_is_given_whole() {
        let expected = vec!["LParen".to_string()];
        assert_eq!(expected_list(&expected), "; expected `(`");
        let expected = vec!["LParen".to_string(), "LBrace".to_string()];
        assert_eq!(expected_list(&expected), "; expected `(` or `{`");
    }
}
