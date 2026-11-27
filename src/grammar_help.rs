//! Helpers for the actions of the grammar, in parser.lalrpop.

use crate::cmd::{Clause, Cmd, Cmds, ExpectExtra, Extra, Try};
use crate::lexer::{LexicalError, Tok, TokLoc};
use crate::parsing_error::ParsingError;
use crate::pattern::Pattern;
use crate::value::{NameRef, Piece, PrintExpr, PrintPiece, ValueExpr};
use lalrpop_util::ParseError;

/// A config setting's value, as written.
#[derive(Clone, Debug, PartialEq)]
pub enum ConfigValue {
    /// A number
    Number(f64),
    /// `none`
    NoneValue,
    /// A text string's bytes
    Text(Vec<u8>),
}

/// Make the use of a name from its token.
///
/// # Arguments
///
/// * `tok` - The token, `$name`
/// * `loc` - Where it is
///
/// # Returns
///
/// The use of the name.
pub fn name_ref(tok: Tok, loc: TokLoc) -> NameRef {
    match tok {
        Tok::Name(name) => NameRef::new(&name[1..], loc.lineno()),
        _ => unreachable!("name_ref of a token that isn't a name"),
    }
}

/// Give the text of a text string's token, for an error message.
///
/// # Arguments
///
/// * `tok` - The token
///
/// # Returns
///
/// The text, without its quotes.
pub fn name_text<'a>(tok: Tok<'a>) -> &'a str {
    match tok {
        Tok::TextString(text) => text,
        _ => unreachable!("name_text of a token that isn't a text string"),
    }
}

/// Make a value from its pieces, joining literals next to each other, so
/// that `[02] "ok"` is one piece.
///
/// # Arguments
///
/// * `pieces` - The pieces
///
/// # Returns
///
/// The value.
pub fn value_expr(pieces: Vec<Piece>) -> ValueExpr {
    let mut joined: Vec<Piece> = Vec::with_capacity(pieces.len());
    for piece in pieces {
        match (joined.last_mut(), piece) {
            (Some(Piece::Literal(last)), Piece::Literal(more)) => {
                last.extend(more)
            }
            (_, piece) => joined.push(piece),
        }
    }
    ValueExpr::new(joined)
}

/// Make what a print statement prints from its pieces, joining text
/// strings next to each other, so that `"one" " two"` is one piece.
///
/// # Arguments
///
/// * `pieces` - The pieces
///
/// # Returns
///
/// The print expression.
pub fn print_expr(pieces: Vec<PrintPiece>) -> PrintExpr {
    let mut joined: Vec<PrintPiece> = Vec::with_capacity(pieces.len());
    for piece in pieces {
        match (joined.last_mut(), piece) {
            (Some(PrintPiece::Text(last)), PrintPiece::Text(more)) => {
                last.push_str(&more)
            }
            (_, piece) => joined.push(piece),
        }
    }
    PrintExpr::new(joined)
}

/// A clause of expect_before or expect_after.
pub enum ExtraClause {
    /// A try: its capture, if any, its pattern and its commands
    Try(Result<(Option<NameRef>, Pattern, Cmds), ParsingError>),
    /// What to do on a timeout, and the name its value is bound to
    Timeout(Option<NameRef>, Result<Cmds, ParsingError>),
    /// What to do at the end of the input, and the name its value is
    /// bound to
    Eof(Option<NameRef>, Result<Cmds, ParsingError>),
}

/// The type the grammar's commands are.
type CmdResult = Result<Box<dyn Cmd>, ParsingError>;

/// Make expect_before or expect_after from its clauses, each of timeout and
/// eof given at most once.
///
/// # Arguments
///
/// * `line`    - The line of the statement
/// * `after`   - True for expect_after
/// * `clauses` - The clauses, with where each is
///
/// # Returns
///
/// The command.
///
/// # Errors
///
/// Returns an error if timeout or eof is given twice.
pub fn extra_cmd<'input>(
    line: usize,
    after: bool,
    clauses: Vec<(TokLoc<'input>, ExtraClause)>,
) -> Result<
    CmdResult,
    ParseError<TokLoc<'input>, Tok<'input>, LexicalError<'input>>,
> {
    let mut tries = Vec::new();
    let mut timeout = None;
    let mut eof = None;
    for (loc, clause) in clauses {
        let twice = || ParseError::User {
            error: LexicalError::Invalid(
                "timeout and eof may each be given once",
                loc,
            ),
        };
        match clause {
            ExtraClause::Try(t) => match t {
                Ok((capture, pattern, cmds)) => {
                    tries.push(Try::capturing(capture, pattern, cmds))
                }
                Err(e) => return Ok(Err(e)),
            },
            ExtraClause::Timeout(name, cmds) => {
                if timeout.is_some() {
                    return Err(twice());
                }
                match cmds {
                    Ok(cmds) => timeout = Some(Clause::new(name, cmds)),
                    Err(e) => return Ok(Err(e)),
                }
            }
            ExtraClause::Eof(name, cmds) => {
                if eof.is_some() {
                    return Err(twice());
                }
                match cmds {
                    Ok(cmds) => eof = Some(Clause::new(name, cmds)),
                    Err(e) => return Ok(Err(e)),
                }
            }
        }
    }
    Ok(Ok(Box::new(ExpectExtra::new(
        after,
        Extra::new(tries, timeout, eof),
        line,
    ))))
}
