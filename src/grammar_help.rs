//! Helpers for the actions of the grammar, in parser.lalrpop.

use crate::cmd::{Clause, Cmd, Cmds, ExpectExtra, Extra, Try};
use crate::expr::{BinOp, Num, Type, UnOp, AS_PRECEDENCE};
use crate::lexer::{LexicalError, Tok, TokLoc};
use crate::parsing_error::ParsingError;
use crate::pattern::Pattern;
use crate::value::{NameRef, Piece, PrintExpr, PrintPiece, ValueExpr};
use crate::xtce::XtceRef;
use lalrpop_util::ParseError;

/// A config setting's value, as written.
#[derive(Clone, Debug, PartialEq)]
pub enum ConfigValue {
    /// true or false, for a setting that is on or off
    Bool(bool),
    /// A number
    Number(f64),
    /// `none`
    NoneValue,
    /// A text string's bytes
    Text(Vec<u8>),
}

/// A CRC parameter's value.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum CrcArg {
    /// A number, for width, polynomial, init and final_xor
    Number(u128),
    /// true or false, for reflect_data and reflect_remainder
    Bool(bool),
}

/// A block of one command: an else that is another if.
///
/// # Arguments
///
/// * `cmd` - The command.
/// * `loc` - Where it is, for its line.
///
/// # Returns
///
/// The block.
pub fn one(cmd: Box<dyn Cmd>, loc: TokLoc) -> Cmds {
    let mut cmds = Cmds::new();
    cmds.push_at(cmd, loc.lineno());
    cmds
}

/// A chain of branches, as an if's else ifs or an if expect's else if
/// expects make one, and what its last else does.
pub struct ElseChain<B, E> {
    /// The branches, in the order written: an if's conditions with their
    /// commands, or an if expect's tries
    pub branches: Vec<B>,
    /// What the last else does: an if's commands, if it has an else, or
    /// an if expect's, which are none without one
    pub last: E,
}

/// The tries of an if expect's chain, each a name it binds, which is
/// always none, its pattern and its commands, and its else's commands.
pub type IfExpectChain = ElseChain<(Option<NameRef>, Pattern, Cmds), Cmds>;

/// Put a chain's first branch before those of what follows it.
///
/// # Arguments
///
/// * `first` - The first branch
/// * `rest`  - What follows it, if anything: more branches and what the
///             last else does
///
/// # Returns
///
/// Every branch, in the order written, and what the last else does,
/// which is the default, as no commands, without an else.
///
/// # Errors
///
/// Returns the error of what follows, if it has one.
pub fn else_chain<B, E: Default>(
    first: B,
    rest: Option<Result<ElseChain<B, E>, ParsingError>>,
) -> Result<ElseChain<B, E>, ParsingError> {
    let mut chain = ElseChain {
        branches: vec![first],
        last: E::default(),
    };
    if let Some(rest) = rest {
        let rest = rest?;
        chain.branches.extend(rest.branches);
        chain.last = rest.last;
    }
    Ok(chain)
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

/// The type after `as`.
#[derive(Clone, Debug)]
pub enum AsType {
    /// A built-in type, or an array of one
    Builtin(Type),
    /// An XTCE parameter type, by its path
    Xtce(XtceRef),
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
    /// What to do if more comes than the command keeps, and the name its
    /// value is bound to
    Overrun(Option<NameRef>, Result<Cmds, ParsingError>),
}

/// The type the grammar's commands are.
type CmdResult = Result<Box<dyn Cmd>, ParsingError>;

/// Make expect_before or expect_after from its clauses, each of timeout,
/// eof and overrun given at most once.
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
/// Returns an error if timeout, eof or overrun is given twice.
pub fn extra_cmd<'input>(
    line: usize,
    after: bool,
    clauses: Vec<(TokLoc<'input>, ExtraClause)>,
) -> GrammarResult<'input, CmdResult> {
    let mut tries = Vec::new();
    let mut timeout = None;
    let mut eof = None;
    let mut overrun = None;
    for (loc, clause) in clauses {
        let twice = || ParseError::User {
            error: LexicalError::Invalid(
                "timeout, eof and overrun may each be given once",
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
                    return Err(Box::new(twice()));
                }
                match cmds {
                    Ok(cmds) => timeout = Some(Clause::new(name, cmds)),
                    Err(e) => return Ok(Err(e)),
                }
            }
            ExtraClause::Eof(name, cmds) => {
                if eof.is_some() {
                    return Err(Box::new(twice()));
                }
                match cmds {
                    Ok(cmds) => eof = Some(Clause::new(name, cmds)),
                    Err(e) => return Ok(Err(e)),
                }
            }
            ExtraClause::Overrun(name, cmds) => {
                if overrun.is_some() {
                    return Err(Box::new(twice()));
                }
                match cmds {
                    Ok(cmds) => overrun = Some(Clause::new(name, cmds)),
                    Err(e) => return Ok(Err(e)),
                }
            }
        }
    }
    Ok(Ok(Box::new(ExpectExtra::new(
        after,
        Extra::new(tries, timeout, eof, overrun),
        line,
    ))))
}

/// The type of a parse error from an action of the grammar
pub type GrammarError<'input> =
    ParseError<TokLoc<'input>, Tok<'input>, LexicalError<'input>>;

/// What the grammar's helpers return: a value, or a parse error, boxed as
/// the error is several times the size of most values, and is made only
/// while a script is parsed. The grammar's actions unbox it with
/// [`unbox`], as lalrpop takes the error itself.
pub type GrammarResult<'input, T> = Result<T, Box<GrammarError<'input>>>;

/// Take a helper's boxed parse error out of its box, for an action of the
/// grammar, which lalrpop has return the error itself.
///
/// # Arguments
///
/// * `result` - What the helper returned
///
/// # Returns
///
/// The same value, or the same error unboxed.
// lalrpop has an action return its error unboxed, so this must return
// what clippy calls too large; every other helper returns it boxed.
#[allow(clippy::result_large_err)]
pub fn unbox<T>(result: GrammarResult<'_, T>) -> Result<T, GrammarError<'_>> {
    result.map_err(|e| *e)
}

/// Make a parse error for an action of the grammar.
///
/// # Arguments
///
/// * `message` - What is wrong
/// * `loc`     - Where
///
/// # Returns
///
/// The error.
pub fn invalid<'input>(
    message: &'static str,
    loc: TokLoc<'input>,
) -> GrammarError<'input> {
    ParseError::User {
        error: LexicalError::Invalid(message, loc),
    }
}

/// Make a parse error with a message made as the script is parsed.
///
/// # Arguments
///
/// * `message` - What is wrong
/// * `loc`     - Where
///
/// # Returns
///
/// The error.
pub fn invalid_owned<'input>(
    message: String,
    loc: TokLoc<'input>,
) -> GrammarError<'input> {
    invalid(Box::leak(message.into_boxed_str()), loc)
}

/// One thing written in a value, before the operators are sorted out:
/// the grammar reads a value as a run of these, and pieces() makes them
/// into pieces, as Rust's precedence says.
#[derive(Clone, Debug)]
pub enum Item<'input> {
    /// Something that is a value by itself
    Operand(Piece, TokLoc<'input>),
    /// A text string: bytes, or in print, text
    Text(Tok<'input>, TokLoc<'input>),
    /// An operator: `-`, `!` or a binary operator
    Op(Tok<'input>, TokLoc<'input>),
    /// `as` and a type
    As(AsType, TokLoc<'input>),
    /// Something in parentheses
    Paren(Vec<Item<'input>>, TokLoc<'input>),
    /// Something in brackets: an array, or an index or a slice
    Bracket(Bracket<'input>, TokLoc<'input>),
    /// `text(...)`, for print
    AsText(Vec<Item<'input>>, TokLoc<'input>),
    /// `.Field`, a field of a value of an XTCE container's type
    Member(&'input str, TokLoc<'input>),
}

/// The type an assignment gives a name, after `:`.
#[derive(Clone, Debug)]
pub enum Decl {
    /// A built-in type, or an array of one
    Type(Type),
    /// An XTCE container, by its path
    Container(crate::xtce::XtceRef),
}

/// What is in brackets.
#[derive(Clone, Debug)]
pub enum Bracket<'input> {
    /// Values separated by commas: an array, or one value, an index
    List(Vec<Vec<Item<'input>>>),
    /// A range, `a..b` or `a..=b`, for a slice: each bound optional, and
    /// whether the end is inclusive
    Range(Option<Vec<Item<'input>>>, Option<Vec<Item<'input>>>, bool),
}

impl<'input> Item<'input> {
    /// Give where the item is.
    ///
    /// # Returns
    ///
    /// Its location.
    fn loc(&self) -> TokLoc<'input> {
        match self {
            Item::Operand(_, loc)
            | Item::Text(_, loc)
            | Item::Op(_, loc)
            | Item::As(_, loc)
            | Item::Paren(_, loc)
            | Item::Bracket(_, loc)
            | Item::AsText(_, loc)
            | Item::Member(_, loc) => *loc,
        }
    }
}

/// A piece of what print writes, or of a value.
pub enum Made {
    /// A value's piece
    Piece(Piece),
    /// Text, in print
    Text(String),
    /// `text(...)`, in print
    AsText(ValueExpr),
}

/// Give the binary operator a token is.
///
/// # Arguments
///
/// * `tok` - The token
///
/// # Returns
///
/// The operator, or None if it is none.
fn binop(tok: &Tok) -> Option<BinOp> {
    Some(match tok {
        Tok::Star(_) => BinOp::Mul,
        Tok::Slash(_) => BinOp::Div,
        Tok::Percent(_) => BinOp::Rem,
        Tok::Plus(_) => BinOp::Add,
        Tok::Dash(_) => BinOp::Sub,
        Tok::Shl(_) => BinOp::Shl,
        Tok::Shr(_) => BinOp::Shr,
        Tok::Amp(_) => BinOp::BitAnd,
        Tok::Caret(_) => BinOp::BitXor,
        Tok::Bar(_) => BinOp::BitOr,
        Tok::EqEq(_) => BinOp::Eq,
        Tok::NotEq(_) => BinOp::Ne,
        Tok::Lt(_) => BinOp::Lt,
        Tok::Le(_) => BinOp::Le,
        Tok::Gt(_) => BinOp::Gt,
        Tok::Ge(_) => BinOp::Ge,
        Tok::AndAnd(_) => BinOp::And,
        Tok::OrOr(_) => BinOp::Or,
        _ => return None,
    })
}

/// Sorts a run of items into pieces, by precedence.
struct Pratt<'input> {
    /// The items not yet taken
    items: std::iter::Peekable<std::vec::IntoIter<Item<'input>>>,
    /// Where the run ends, for errors at its end
    end: TokLoc<'input>,
}

impl<'input> Pratt<'input> {
    /// Parse an expression whose operators all bind at least as tightly
    /// as a precedence: an operator after a value always continues it.
    ///
    /// # Arguments
    ///
    /// * `min` - The precedence
    ///
    /// # Returns
    ///
    /// The expression.
    ///
    /// # Errors
    ///
    /// Returns an error for an operator with nothing after it, or
    /// comparisons written one after another.
    fn expr(&mut self, min: u8) -> GrammarResult<'input, Piece> {
        let mut lhs = self.unary()?;
        loop {
            match self.items.peek() {
                Some(Item::Op(tok, loc)) if binop(tok).is_some() => {
                    let op = binop(tok).expect("internal error: no operator");
                    let p = op.precedence();
                    if p < min {
                        break;
                    }
                    let loc = *loc;
                    self.items.next();
                    let rhs = self.expr(p + 1)?;
                    if let (true, Some(Item::Op(next, _))) =
                        (op.is_comparison(), self.items.peek())
                    {
                        if binop(next).is_some_and(|o| o.is_comparison()) {
                            return Err(Box::new(invalid(
                                "comparisons can't follow one another: use \
                                 && or parentheses",
                                loc,
                            )));
                        }
                    }
                    lhs = Piece::Binary(
                        op,
                        Box::new(lhs),
                        Box::new(rhs),
                        loc.lineno(),
                    );
                }
                Some(Item::As(ty, loc)) if AS_PRECEDENCE >= min => {
                    let line = loc.lineno();
                    let piece = match ty {
                        AsType::Builtin(ty) => {
                            Piece::As(Box::new(lhs), *ty, line)
                        }
                        // Its type is known once the XTCE is looked up
                        AsType::Xtce(x) => Piece::AsXtce(
                            Box::new(lhs),
                            Box::new(x.clone()),
                            Type::Bytes,
                            line,
                        ),
                    };
                    self.items.next();
                    lhs = piece;
                }
                _ => break,
            }
        }
        Ok(lhs)
    }

    /// Parse a unary operator and what it applies to, or a value with any
    /// indexes after it.
    ///
    /// # Returns
    ///
    /// The expression.
    ///
    /// # Errors
    ///
    /// Returns an error for a binary operator with no value before it, or
    /// nothing at all.
    fn unary(&mut self) -> GrammarResult<'input, Piece> {
        let item = match self.items.next() {
            Some(item) => item,
            None => {
                return Err(Box::new(invalid(
                    "a value is wanted after the operator",
                    self.end,
                )))
            }
        };
        let op = match &item {
            Item::Op(Tok::Dash(_), _) => Some(UnOp::Neg),
            Item::Op(Tok::Bang(_), _) => Some(UnOp::Not),
            _ => None,
        };
        if let Some(op) = op {
            let x = self.unary()?;
            return Ok(Piece::Unary(op, Box::new(x), item.loc().lineno()));
        }
        let mut piece = self.primary(item)?;
        loop {
            match self.items.peek() {
                Some(Item::Bracket(..)) => {
                    let Some(Item::Bracket(bracket, loc)) = self.items.next()
                    else {
                        unreachable!("internal error: no bracket")
                    };
                    // A whole number indexing a field is part of the field's
                    // path, as Arr[1], an element of an XTCE array
                    if let (Piece::Member(_, field, ..), Some(n)) =
                        (&mut piece, element_index(&bracket))
                    {
                        field.path.push_str(&format!("[{}]", n));
                        continue;
                    }
                    piece = index(piece, bracket, loc)?;
                }
                Some(Item::Member(..)) => {
                    let Some(Item::Member(name, loc)) = self.items.next()
                    else {
                        unreachable!("internal error: no field")
                    };
                    // A field of a field is one path, as Att.x, a member of
                    // an XTCE aggregate
                    if let Piece::Member(_, field, ..) = &mut piece {
                        field.path.push('.');
                        field.path.push_str(name);
                        continue;
                    }
                    piece = Piece::Member(
                        Box::new(piece),
                        crate::xtce::XtceRef::new(name, loc.lineno()),
                        crate::xtce::XtceId(usize::MAX),
                        usize::MAX,
                    );
                }
                _ => return Ok(piece),
            }
        }
    }

    /// Make the piece an item is, by itself.
    ///
    /// # Arguments
    ///
    /// * `item` - The item
    ///
    /// # Returns
    ///
    /// The piece.
    ///
    /// # Errors
    ///
    /// Returns an error for an item that is no value by itself.
    fn primary(&mut self, item: Item<'input>) -> GrammarResult<'input, Piece> {
        match item {
            Item::Operand(piece, _) => Ok(piece),
            Item::Text(tok, loc) => tok
                .text_string_bytes(loc)
                .map(Piece::Literal)
                .map_err(|error| Box::new(ParseError::User { error })),
            Item::Paren(items, loc) => {
                let line = loc.lineno();
                let v = value(items, loc)?;
                match v.pieces.len() {
                    1 => Ok(v.pieces.into_iter().next().expect("one piece")),
                    _ => Ok(Piece::Group(ValueExpr::at_line(v.pieces, line))),
                }
            }
            Item::Bracket(Bracket::List(lists), loc) => {
                let line = loc.lineno();
                let mut elems = Vec::new();
                for items in lists {
                    elems.push(single(items, loc)?);
                }
                Ok(Piece::Array(elems, line))
            }
            Item::Bracket(Bracket::Range(..), loc) => Err(Box::new(invalid(
                "a range can only index, as in $a[1..3]",
                loc,
            ))),
            Item::As(_, loc) => {
                Err(Box::new(invalid("as needs a value before it", loc)))
            }
            Item::AsText(_, loc) => {
                Err(Box::new(invalid("text(...) can only be printed", loc)))
            }
            Item::Op(_, loc) => Err(Box::new(invalid(
                "an operator needs a value before it",
                loc,
            ))),
            Item::Member(_, loc) => {
                Err(Box::new(invalid("a field needs a value before it", loc)))
            }
        }
    }
}

/// Give the whole number in brackets, if they hold just one written in
/// the script, as an XTCE array's element is indexed.
///
/// # Arguments
///
/// * `bracket` - What is in the brackets
///
/// # Returns
///
/// The number, or None.
fn element_index(bracket: &Bracket) -> Option<i128> {
    match bracket {
        Bracket::List(lists) => match lists.as_slice() {
            [items] => match items.as_slice() {
                [Item::Operand(Piece::Number(n), _)] => match n.raw {
                    crate::expr::Raw::Int(i)
                        if n.kind == crate::expr::NumKind::Int && i >= 0 =>
                    {
                        Some(i)
                    }
                    _ => None,
                },
                _ => None,
            },
            _ => None,
        },
        Bracket::Range(..) => None,
    }
}

/// Apply what is in brackets after a value: an index or a slice.
///
/// # Arguments
///
/// * `base`    - The value
/// * `bracket` - What is in the brackets
/// * `loc`     - Where the brackets are
///
/// # Returns
///
/// The indexed or sliced value.
///
/// # Errors
///
/// Returns an error if the brackets hold more than one value.
fn index<'input>(
    base: Piece,
    bracket: Bracket<'input>,
    loc: TokLoc<'input>,
) -> GrammarResult<'input, Piece> {
    let line = loc.lineno();
    match bracket {
        Bracket::List(mut lists) if lists.len() == 1 => {
            let i = single(lists.remove(0), loc)?;
            Ok(Piece::Index(Box::new(base), Box::new(i), line))
        }
        Bracket::List(_) => Err(Box::new(invalid(
            "an index is one value; to join an array after a value, write \
             it in parentheses, as $a ([1, 2])",
            loc,
        ))),
        Bracket::Range(from, to, inclusive) => {
            let bound = |items: Option<Vec<Item<'input>>>| match items {
                Some(items) => single(items, loc).map(|p| Some(Box::new(p))),
                None => Ok(None),
            };
            Ok(Piece::Slice(
                Box::new(base),
                bound(from)?,
                bound(to)?,
                inclusive,
                line,
            ))
        }
    }
}

/// Sort a run of items into pieces.
///
/// # Arguments
///
/// * `items` - The items
/// * `print` - True in print, where a text string at the start of a
///             piece is text, and text(...) may be written
/// * `end`   - Where the run ends, for errors
///
/// # Returns
///
/// The pieces.
///
/// # Errors
///
/// Returns an error if the items aren't values joined.
pub fn made<'input>(
    items: Vec<Item<'input>>,
    print: bool,
    end: TokLoc<'input>,
) -> GrammarResult<'input, Vec<Made>> {
    let mut pratt = Pratt {
        items: items.into_iter().peekable(),
        end,
    };
    let mut out = Vec::new();
    while let Some(item) = pratt.items.peek() {
        match (print, item) {
            (true, Item::Text(..)) => {
                let Some(Item::Text(tok, loc)) = pratt.items.next() else {
                    unreachable!("internal error: no text")
                };
                let bytes = tok
                    .print_string_bytes(loc)
                    .map_err(|error| ParseError::User { error })?;
                out.push(Made::Text(
                    String::from_utf8(bytes)
                        .expect("internal error: text strings are not UTF-8"),
                ));
            }
            (true, Item::AsText(..)) => {
                let Some(Item::AsText(items, loc)) = pratt.items.next() else {
                    unreachable!("internal error: no text()")
                };
                out.push(Made::AsText(value(items, loc)?));
            }
            _ => out.push(Made::Piece(pratt.expr(0)?)),
        }
    }
    Ok(out)
}

/// Sort a run of items into a value: pieces joined.
///
/// # Arguments
///
/// * `items` - The items
/// * `loc`   - Where they start
///
/// # Returns
///
/// The value.
///
/// # Errors
///
/// Returns an error if the items aren't values joined.
pub fn value<'input>(
    items: Vec<Item<'input>>,
    loc: TokLoc<'input>,
) -> GrammarResult<'input, ValueExpr> {
    let line = items.first().map_or(loc.lineno(), |i| i.loc().lineno());
    let pieces = made(items, false, loc)?
        .into_iter()
        .map(|m| match m {
            Made::Piece(p) => p,
            _ => unreachable!("internal error: text outside print"),
        })
        .collect();
    let mut v = value_expr(pieces);
    v.line = line;
    Ok(v)
}

/// Sort a run of items into one expression, with nothing joined, as an
/// index, an array's element or `if` takes.
///
/// # Arguments
///
/// * `items` - The items
/// * `loc`   - Where they are
///
/// # Returns
///
/// The expression.
///
/// # Errors
///
/// Returns an error if the items are several pieces joined.
pub fn single<'input>(
    items: Vec<Item<'input>>,
    loc: TokLoc<'input>,
) -> GrammarResult<'input, Piece> {
    let mut v = value(items, loc)?;
    match v.pieces.len() {
        1 => Ok(v.pieces.remove(0)),
        _ => Err(Box::new(invalid(
            "one value is wanted here, not pieces joined: put them in \
             parentheses to join them",
            loc,
        ))),
    }
}

/// Sort a run of items into what print writes.
///
/// # Arguments
///
/// * `items` - The items
/// * `loc`   - Where they start
///
/// # Returns
///
/// What it writes.
///
/// # Errors
///
/// Returns an error if the items aren't values and text.
pub fn print_items<'input>(
    items: Vec<Item<'input>>,
    loc: TokLoc<'input>,
) -> GrammarResult<'input, PrintExpr> {
    let line = loc.lineno();
    let pieces = made(items, true, loc)?
        .into_iter()
        .map(|m| match m {
            Made::Text(t) => PrintPiece::Text(t),
            Made::AsText(v) => PrintPiece::AsText(v),
            Made::Piece(p) => {
                PrintPiece::Value(ValueExpr::at_line(vec![p], line))
            }
        })
        .collect();
    Ok(print_expr(pieces))
}

/// Make the number a number token is: an integer in decimal, hex or
/// binary, or a float, with any _ between digits left out.
///
/// # Arguments
///
/// * `tok` - The Float or Integer token
/// * `loc` - Where it is
///
/// # Returns
///
/// The number, with no type yet.
///
/// # Errors
///
/// Returns an error if it is too big.
pub fn number<'input>(
    tok: Tok<'input>,
    loc: TokLoc<'input>,
) -> GrammarResult<'input, Num> {
    let (text, radix) = match tok {
        Tok::Integer(t) if t.starts_with("0b") => (&t[2..], 2),
        Tok::Integer(t) => (&t[2..], 16),
        Tok::Float(t) => (t, 10),
        _ => unreachable!("internal error: not a number"),
    };
    let digits: String = text.chars().filter(|&c| c != '_').collect();
    if radix == 10 && digits.contains(['.', 'e', 'E']) {
        return digits
            .parse::<f64>()
            .map(Num::float)
            .map_err(|_| Box::new(invalid("this isn't a number", loc)));
    }
    i128::from_str_radix(&digits, radix)
        .ok()
        .filter(|n| *n <= u64::MAX as i128)
        .map(Num::int)
        .ok_or_else(|| invalid("an integer can be at most 2^64 - 1", loc))
        .map_err(Box::new)
}

/// Work out a constant number, as `within`, `max` and `sleep` take, as
/// the script is parsed.
///
/// # Arguments
///
/// * `items` - The items it is written as
/// * `loc`   - Where they are
///
/// # Returns
///
/// The number.
///
/// # Errors
///
/// Returns an error if it isn't a constant number.
pub fn constant<'input>(
    items: Vec<Item<'input>>,
    loc: TokLoc<'input>,
    budget: &std::cell::RefCell<crate::budget::Budget>,
) -> GrammarResult<'input, f64> {
    constant_num(items, loc, budget)?
        .as_f64()
        .map_err(|m| Box::new(invalid_owned(m, loc)))
}

/// Work out a constant number as the script is parsed, as constant()
/// does, giving it as a number.
///
/// # Arguments
///
/// * `items`  - The items it is written as
/// * `loc`    - Where they are
/// * `budget` - The budget, which holds the variables given to the script
///
/// # Returns
///
/// The number.
///
/// # Errors
///
/// Returns an error if it isn't a constant number.
pub fn constant_num<'input>(
    items: Vec<Item<'input>>,
    loc: TokLoc<'input>,
    budget: &std::cell::RefCell<crate::budget::Budget>,
) -> GrammarResult<'input, Num> {
    let budget = budget.borrow();
    single(items, loc)?
        .constant_with(&|name| budget.constant(name))
        .map_err(|m| Box::new(invalid_owned(m, loc)))
}

/// Work out a repetition count written as a constant, `{(n),(m)}`: a
/// whole number less than 2^32.
///
/// # Arguments
///
/// * `items`  - The items it is written as
/// * `loc`    - Where they are
/// * `budget` - The budget, which holds the variables given to the script
///
/// # Returns
///
/// The count.
///
/// # Errors
///
/// Returns an error if it isn't such a number.
pub fn repeat_count<'input>(
    items: Vec<Item<'input>>,
    loc: TokLoc<'input>,
    budget: &std::cell::RefCell<crate::budget::Budget>,
) -> GrammarResult<'input, u32> {
    match constant_num(items, loc, budget)?.raw {
        crate::expr::Raw::Int(n) if (0..=u32::MAX as i128).contains(&n) => {
            Ok(n as u32)
        }
        _ => Err(Box::new(invalid(
            "a repetition count is a whole number, less than 2^32",
            loc,
        ))),
    }
}
