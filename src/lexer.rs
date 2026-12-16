// LALRPOP doesn't really support a full lexer so it has to be
// written manually. That's what this is.

use std::fmt;
use std::str::CharIndices;
use thiserror::Error;

//
struct LexerItem<'input> {
    res: Result<(Tok<'input>, TokLoc<'input>), LexicalError<'input>>,
}

pub type ParserItem<'input> =
    Result<(TokLoc<'input>, Tok<'input>, TokLoc<'input>), LexicalError<'input>>;

impl<'input> From<LexerItem<'input>> for ParserItem<'input> {
    fn from(lexer_item: LexerItem<'input>) -> ParserItem<'input> {
        match lexer_item.res {
            Err(e) => Err(e),
            Ok((tok, tok_loc)) => Ok((tok_loc, tok, tok_loc)),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Tok<'input> {
    Bar(&'input str),
    Break(&'input str),
    /// fn, which declares a procedure
    Fn(&'input str),
    /// interact, which hands the I/O object to the person
    Interact(&'input str),
    /// return, which ends a procedure
    Return(&'input str),
    /// ->, before the type a procedure returns
    Arrow(&'input str),
    ExpectTty(&'input str),
    ExpectTtySecret(&'input str),
    Call(&'input str),
    Colon(&'input str),
    Comma(&'input str),
    Comment(&'input str),
    Config(&'input str),
    Crc(&'input str),
    Dash(&'input str),
    Dollar(&'input str),
    Dot(&'input str),
    /// `^`, which anchors a pattern at the first unconsumed byte
    Caret(&'input str),
    Else(&'input str),
    Env(&'input str),
    Eof(&'input str),
    /// The overrun keyword
    Overrun(&'input str),
    EqEq(&'input str),
    Eprint(&'input str),
    Eprintln(&'input str),
    Equals(&'input str),
    Exit(&'input str),
    ExitFailure(&'input str),
    ExitSuccess(&'input str),
    Continue(&'input str),
    Expect(&'input str),
    ExpectAfter(&'input str),
    ExpectBefore(&'input str),
    False(&'input str),
    /// The digits of one byte in a byte string, and the base they are in
    Digits(&'input str, u32),
    /// 0x[, 0d[ or 0b[, which start a byte string in hex, decimal or
    /// binary
    BytesStart(&'input str),
    Id(&'input str),
    If(&'input str),
    Integer(&'input str),
    LBrace(&'input str),
    Loop(&'input str),
    LParen(&'input str),
    Match(&'input str),
    Name(&'input str),
    NoMatch(&'input str),
    NotEq(&'input str),
    Float(&'input str),
    NoneValue(&'input str),
    Otherwise(&'input str),
    PatternKw(&'input str),
    Plus(&'input str),
    PlusLazy(&'input str),
    Print(&'input str),
    Println(&'input str),
    Question(&'input str),
    QuestionLazy(&'input str),
    RBracket(&'input str),
    RBrace(&'input str),
    Repeat(&'input str),
    RepeatLazy(&'input str),
    RParen(&'input str),
    Semicolon(&'input str),
    Send(&'input str),
    Sleep(&'input str),
    Star(&'input str),
    StarLazy(&'input str),
    SendTty(&'input str),
    /// The send_log keyword
    SendLog(&'input str),
    /// The on_exit keyword
    OnExit(&'input str),
    Text(&'input str),
    TextString(&'input str),
    Timeout(&'input str),
    True(&'input str),
    Try(&'input str),
    Unbounded(&'input str),
    Within(&'input str),
    Max(&'input str),
    Control(&'input str),
    Memory(&'input str),
    Io(&'input str),
    Peek(&'input str),
    /// `/`
    Slash(&'input str),
    /// `%`
    Percent(&'input str),
    /// `&`
    Amp(&'input str),
    /// `&&`
    AndAnd(&'input str),
    /// `||`
    OrOr(&'input str),
    /// `!`
    Bang(&'input str),
    /// `<`
    Lt(&'input str),
    /// `<=`
    Le(&'input str),
    /// `>`
    Gt(&'input str),
    /// `>=`
    Ge(&'input str),
    /// `<<`
    Shl(&'input str),
    /// `>>`
    Shr(&'input str),
    /// `..`, a range
    DotDot(&'input str),
    /// `..=`, an inclusive range
    DotDotEq(&'input str),
    /// `[`, an array or an index
    LBracket(&'input str),
    /// `as`, a conversion
    As(&'input str),
    /// `${path}`, an XTCE name, with its `${` and `}`
    XtceName(&'input str),
    /// An absolute XTCE type's path after `as`, as `/SC/Tlm/TempType`
    XtceTypePath(&'input str),
    /// `pack`
    Pack(&'input str),
    /// `space_system`
    SpaceSystemKw(&'input str),
    /// `{(`, which starts a repetition count worked out from constants, as
    /// `{($n), ($n * 2)}`
    RepeatOpen(&'input str),
    /// `unpack`
    Unpack(&'input str),
    /// `+=`
    PlusEq(&'input str),
    /// `-=`
    MinusEq(&'input str),
    /// `*=`
    StarEq(&'input str),
    /// `/=`
    SlashEq(&'input str),
    /// `%=`
    PercentEq(&'input str),
    /// `&=`
    AmpEq(&'input str),
    /// `|=`
    BarEq(&'input str),
    /// `^=`
    CaretEq(&'input str),
    /// `<<=`
    ShlEq(&'input str),
    /// `>>=`
    ShrEq(&'input str),
    Invalid(LexicalError<'input>),
}

impl<'input> Tok<'input> {
    /// Give the value of a Digits token, which must fit in a byte.
    ///
    /// # Arguments
    ///
    /// * `loc` - Where it is, for errors
    ///
    /// # Returns
    ///
    /// The byte.
    ///
    /// # Errors
    ///
    /// Returns `InvalidByte` if it doesn't fit in a byte.
    ///
    /// # Panics
    ///
    /// Panics if the token isn't Digits.
    pub fn byte_value(
        &self,
        loc: TokLoc<'input>,
    ) -> Result<u8, LexicalError<'input>> {
        match self {
            Tok::Digits(token, radix) => u8::from_str_radix(token, *radix)
                .map_err(|_| LexicalError::InvalidByte(token, loc)),
            _ => {
                panic!("internal error: byte_value() called on {:?}", self)
            }
        }
    }

    /// Give the bounds of a Repeat or RepeatLazy token: `{n}`, `{n,}` or
    /// `{n,m}`, perhaps followed by `?`.
    ///
    /// # Arguments
    ///
    /// * `loc` - The location of the token, for reporting errors
    ///
    /// # Returns
    ///
    /// The fewest and the most repetitions, None for no limit.
    ///
    /// # Errors
    ///
    /// Returns `InvalidRepeat` if a number is too big for 32 bits or the
    /// first is more than the second.
    pub fn repeat_bounds(
        &self,
        loc: TokLoc<'input>,
    ) -> Result<(u32, Option<u32>), LexicalError<'input>> {
        let token = match self {
            Tok::Repeat(token) | Tok::RepeatLazy(token) => *token,
            _ => panic!("internal error: repeat_bounds() called on {:?}", self),
        };
        let invalid = || LexicalError::InvalidRepeat(token, loc);
        let inner = token
            .trim_end_matches('?')
            .trim_start_matches('{')
            .trim_end_matches('}');
        let number = |text: &str| text.parse::<u32>().map_err(|_| invalid());

        let (min, max) = match inner.split_once(',') {
            None => {
                let n = number(inner)?;
                (n, Some(n))
            }
            Some((min, "")) => (number(min)?, None),
            Some((min, max)) => (number(min)?, Some(number(max)?)),
        };
        match max {
            Some(max) if max < min => Err(invalid()),
            _ => Ok((min, max)),
        }
    }

    /// Give the bytes of a TextString token given to a print command. As
    /// well as the escapes of text_string_bytes(), `{{` stands for `{`,
    /// `}}` for `}` and `\%` for `%`. A lone `{`, `}` or `%` is an error:
    /// they are reserved for a formatting syntax to come.
    ///
    /// # Arguments
    ///
    /// * `loc` - The location of the token, for reporting errors
    ///
    /// # Returns
    ///
    /// The bytes.
    ///
    /// # Errors
    ///
    /// Returns `InvalidEscape` for an unknown escape, or `ReservedInPrint`
    /// for a lone `{`, `}` or `%`.
    pub fn print_string_bytes(
        &self,
        loc: TokLoc<'input>,
    ) -> Result<Vec<u8>, LexicalError<'input>> {
        let token = match self {
            Tok::TextString(token) => *token,
            _ => panic!(
                "internal error: print_string_bytes() called on {:?}",
                self
            ),
        };
        let mut bytes = Vec::<u8>::new();
        let mut chars = token.chars().peekable();

        while let Some(c) = chars.next() {
            let c = match c {
                '\\' => match chars.next() {
                    Some('r') => '\r',
                    Some('n') => '\n',
                    Some('\\') => '\\',
                    Some('%') => '%',
                    _ => return Err(LexicalError::InvalidEscape(token, loc)),
                },
                '{' | '}' if chars.peek() == Some(&c) => {
                    chars.next();
                    c
                }
                '{' | '}' | '%' => {
                    return Err(LexicalError::ReservedInPrint(c, loc))
                }
                c => c,
            };
            let mut buf = [0u8; 4];
            bytes.extend_from_slice(c.encode_utf8(&mut buf).as_bytes());
        }

        Ok(bytes)
    }

    // Return the bytes of a TextString token, with the escape sequences \r
    // (carriage return), \n (linefeed) and \\ (backslash) replaced. The
    // location is used for reporting errors.
    pub fn text_string_bytes(
        &self,
        loc: TokLoc<'input>,
    ) -> Result<Vec<u8>, LexicalError<'input>> {
        let token = match self {
            Tok::TextString(token) => token,
            _ => panic!(
                "internal error: text_string_bytes() called on {:?}",
                self
            ),
        };
        let mut bytes = Vec::<u8>::new();
        let mut chars = token.chars();

        while let Some(c) = chars.next() {
            let c = match c {
                '\\' => match chars.next() {
                    Some('r') => '\r',
                    Some('n') => '\n',
                    Some('\\') => '\\',
                    _ => return Err(LexicalError::InvalidEscape(token, loc)),
                },
                c => c,
            };
            let mut buf = [0u8; 4];
            bytes.extend_from_slice(c.encode_utf8(&mut buf).as_bytes());
        }

        Ok(bytes)
    }
}

impl<'input> fmt::Display for Tok<'input> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Tok::Bar(token)
            | Tok::Break(token)
            | Tok::Fn(token)
            | Tok::Interact(token)
            | Tok::Return(token)
            | Tok::Arrow(token)
            | Tok::Colon(token)
            | Tok::Comment(token)
            | Tok::ExpectTty(token)
            | Tok::ExpectTtySecret(token)
            | Tok::Call(token)
            | Tok::Comma(token)
            | Tok::Crc(token)
            | Tok::Else(token)
            | Tok::Env(token)
            | Tok::Eof(token)
            | Tok::Overrun(token)
            | Tok::EqEq(token)
            | Tok::False(token)
            | Tok::If(token)
            | Tok::Name(token)
            | Tok::NoMatch(token)
            | Tok::NotEq(token)
            | Tok::PatternKw(token)
            | Tok::SendTty(token)
            | Tok::SendLog(token)
            | Tok::OnExit(token)
            | Tok::Text(token)
            | Tok::Timeout(token)
            | Tok::True(token)
            | Tok::Unbounded(token)
            | Tok::Within(token)
            | Tok::Max(token)
            | Tok::Control(token)
            | Tok::Memory(token)
            | Tok::Io(token)
            | Tok::Peek(token)
            | Tok::Config(token)
            | Tok::Dash(token)
            | Tok::Dollar(token)
            | Tok::Dot(token)
            | Tok::Caret(token)
            | Tok::Eprint(token)
            | Tok::Eprintln(token)
            | Tok::Equals(token)
            | Tok::Exit(token)
            | Tok::ExitFailure(token)
            | Tok::ExitSuccess(token)
            | Tok::Continue(token)
            | Tok::Expect(token)
            | Tok::ExpectAfter(token)
            | Tok::ExpectBefore(token)
            | Tok::Digits(token, _)
            | Tok::BytesStart(token)
            | Tok::Id(token)
            | Tok::LBrace(token)
            | Tok::Loop(token)
            | Tok::LParen(token)
            | Tok::Match(token)
            | Tok::Float(token)
            | Tok::NoneValue(token)
            | Tok::Otherwise(token)
            | Tok::Plus(token)
            | Tok::PlusLazy(token)
            | Tok::Print(token)
            | Tok::Println(token)
            | Tok::Question(token)
            | Tok::QuestionLazy(token)
            | Tok::RBracket(token)
            | Tok::RBrace(token)
            | Tok::Repeat(token)
            | Tok::RepeatLazy(token)
            | Tok::RParen(token)
            | Tok::Semicolon(token)
            | Tok::Send(token)
            | Tok::Sleep(token)
            | Tok::Star(token)
            | Tok::StarLazy(token)
            | Tok::TextString(token)
            | Tok::Try(token)
            | Tok::Slash(token)
            | Tok::Percent(token)
            | Tok::Amp(token)
            | Tok::AndAnd(token)
            | Tok::OrOr(token)
            | Tok::Bang(token)
            | Tok::Lt(token)
            | Tok::Le(token)
            | Tok::Gt(token)
            | Tok::Ge(token)
            | Tok::Shl(token)
            | Tok::Shr(token)
            | Tok::DotDot(token)
            | Tok::DotDotEq(token)
            | Tok::LBracket(token)
            | Tok::As(token)
            | Tok::XtceName(token)
            | Tok::XtceTypePath(token)
            | Tok::Pack(token)
            | Tok::SpaceSystemKw(token)
            | Tok::RepeatOpen(token)
            | Tok::Unpack(token)
            | Tok::PlusEq(token)
            | Tok::MinusEq(token)
            | Tok::StarEq(token)
            | Tok::SlashEq(token)
            | Tok::PercentEq(token)
            | Tok::AmpEq(token)
            | Tok::BarEq(token)
            | Tok::CaretEq(token)
            | Tok::ShlEq(token)
            | Tok::ShrEq(token)
            | Tok::Integer(token) => write!(f, "{}", token),
            Tok::Invalid(lexical_error) => write!(f, "{}", lexical_error),
        }
    }
}

// Lexical parsing errors
#[derive(Clone, Copy, Debug, Error, PartialEq)]
pub enum LexicalError<'input> {
    #[error("Unexpected end of file")]
    UnexpectedEOF,
    #[error("{1}Invalid input: {0}")]
    InvalidInput(&'input str, TokLoc<'input>),
    #[error("{1}Invalid keyword: {0}")]
    InvalidKeyword(&'input str, TokLoc<'input>),
    #[error(
        "{1}Invalid byte \"{0}\", which must fit in a byte: up to ff in 0x[...], \
         255 in 0d[...] or 11111111 in 0b[...]"
    )]
    InvalidByte(&'input str, TokLoc<'input>),
    #[error("{1}Invalid escape sequence in \"{0}\", must be \\r, \\n or \\\\")]
    InvalidEscape(&'input str, TokLoc<'input>),
    #[error("{1}Invalid sleep time \"{0}\", must be a number of seconds that is not negative")]
    InvalidSleepTime(&'input str, TokLoc<'input>),
    #[error(
        "{1}Invalid repetition \"{0}\", must be {{n}}, {{n,}} or {{n,m}} \
         with n no more than m, each less than 2^32"
    )]
    InvalidRepeat(&'input str, TokLoc<'input>),
    #[error(
        "{2}Invalid byte range {0:02x}-{1:02x}, the first byte must be no \
         more than the second"
    )]
    InvalidRange(u8, u8, TokLoc<'input>),
    #[error("{0}Empty alternative; write ( a )? rather than ( a | )")]
    EmptyAlternative(TokLoc<'input>),
    #[error("{0}Empty parentheses")]
    EmptyGroup(TokLoc<'input>),
    #[error(
        "{1}A lone '{0}' is reserved in print strings, for formatting that \
         may come later; write {{{{ for {{, }}}} for }} or \\% for %"
    )]
    ReservedInPrint(char, TokLoc<'input>),
    #[error(
        "{0}An XTCE name, written ${{...}}, ends with }} on the same line"
    )]
    XtceName(TokLoc<'input>),
    #[error("{1}The environment variable {0} isn't set")]
    UnsetEnv(&'input str, TokLoc<'input>),
    #[error("{1}{0}")]
    Invalid(&'static str, TokLoc<'input>),
    #[error("{1}{0}")]
    InvalidOwned(&'input str, TokLoc<'input>),
    #[error("{2}Invalid value \"{1}\" for config {0}, which must be {3}")]
    InvalidConfigValue(&'input str, &'input str, TokLoc<'input>, &'static str),
}

impl LexicalError<'_> {
    /// Give where the error is.
    ///
    /// # Returns
    ///
    /// The line and column of the text it is at, or 0 for both at an end
    /// of the script that has no place.
    pub fn place(&self) -> crate::parse::Place {
        use LexicalError::*;
        let loc = match self {
            UnexpectedEOF => return crate::parse::Place::default(),
            InvalidInput(_, loc)
            | InvalidKeyword(_, loc)
            | InvalidByte(_, loc)
            | InvalidEscape(_, loc)
            | InvalidSleepTime(_, loc)
            | InvalidRepeat(_, loc)
            | InvalidRange(_, _, loc)
            | EmptyAlternative(loc)
            | EmptyGroup(loc)
            | ReservedInPrint(_, loc)
            | XtceName(loc)
            | UnsetEnv(_, loc)
            | Invalid(_, loc)
            | InvalidOwned(_, loc)
            | InvalidConfigValue(_, _, loc, _) => loc,
        };
        crate::parse::Place {
            line: loc.lineno(),
            column: loc.col(),
        }
    }
}

/// The punctuation tokens' names and spellings. The lexer recognizes
/// them a character at a time and so spells them nowhere else; syntax
/// errors name tokens by these, and docs/lalrpop2bnf.py reads this table
/// for the syntax in expectb(1).
pub(crate) const PUNCTUATION: &[(&str, &str)] = &[
    ("Bar", "|"),
    ("Colon", ":"),
    ("Comma", ","),
    ("Dash", "-"),
    ("Dollar", "$"),
    ("Dot", "."),
    ("Caret", "^"),
    ("EqEq", "=="),
    ("Equals", "="),
    ("NotEq", "!="),
    ("LBrace", "{"),
    ("LParen", "("),
    ("Plus", "+"),
    ("PlusLazy", "+?"),
    ("Question", "?"),
    ("QuestionLazy", "??"),
    ("RBrace", "}"),
    ("RepeatOpen", "{("),
    ("RBracket", "]"),
    ("RParen", ")"),
    ("Semicolon", ";"),
    ("Star", "*"),
    ("StarLazy", "*?"),
    ("Amp", "&"),
    ("AmpEq", "&="),
    ("AndAnd", "&&"),
    ("Bang", "!"),
    ("BarEq", "|="),
    ("CaretEq", "^="),
    ("DotDot", ".."),
    ("DotDotEq", "..="),
    ("Ge", ">="),
    ("Gt", ">"),
    ("LBracket", "["),
    ("Le", "<="),
    ("Lt", "<"),
    ("MinusEq", "-="),
    ("Arrow", "->"),
    ("OrOr", "||"),
    ("Percent", "%"),
    ("PercentEq", "%="),
    ("PlusEq", "+="),
    ("Shl", "<<"),
    ("ShlEq", "<<="),
    ("Shr", ">>"),
    ("ShrEq", ">>="),
    ("Slash", "/"),
    ("SlashEq", "/="),
    ("StarEq", "*="),
];

// Location of a token
// * offset:    Offset within the char_indices associated with a character
//
// * lineno:    Line number of a character, starting at 1
//
// * col:       Column number of a character, starting at 1
//
// * input:     Input string
#[derive(Clone, Copy, Debug, PartialEq, Default)]
pub struct TokLoc<'input> {
    offset: usize,
    lineno: usize,
    col: usize,
    input: &'input str,
}

impl<'input> TokLoc<'input> {
    pub fn new(input: &'input str) -> TokLoc<'input> {
        TokLoc {
            offset: 0,
            lineno: 1,
            col: 1,
            input,
        }
    }
}

impl<'input> TokLoc<'input> {
    /// Give the line the location is on.
    ///
    /// # Returns
    ///
    /// The line number, starting at 1.
    pub fn lineno(&self) -> usize {
        self.lineno
    }

    /// Give the column the location is at.
    ///
    /// # Returns
    ///
    /// The column number, starting at 1.
    pub fn col(&self) -> usize {
        self.col
    }
}

impl<'input> fmt::Display for TokLoc<'input> {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        write!(f, "Line {}: column {}: ", self.lineno, self.col)
    }
}

/// Makes a token of one kind from the text it was lexed from, such as
/// `Tok::Arrow`: what the lexer's operator helpers are given, to say which
/// token each spelling makes.
type MakeTok<'input> = fn(&'input str) -> Tok<'input>;

// Parse information
// * chars      Holds indices into the UTF-8 charactgers in input
//
// * input      String of UTF-8 characters to parse
//
// * cur_char   Cache holding the current character:
//
//      *       None if at end of file
//
//      *       Some(None) if there is no cached character
//
//      *       Some(Some(offset within input, current character)) if a cached
//              character
//
// * prev_char  The character read before the current one, used to track
//              line and column numbers
//
// * in_bytes   The base of the byte string being read, between the [ and ]
//              of 0x[...], 0d[...] or 0b[...], where the input is
//              bytes, colons and dashes rather than keywords and numbers;
//              None outside one
//
// * state:     The state of the lexical analyzer
//
// * loc:       Location information about the current character
#[derive(Clone, Debug)]
pub struct Lexer<'input> {
    chars: CharIndices<'input>,
    cur_char: Option<Option<char>>,
    prev_char: Option<char>,
    in_bytes: Option<u32>,
    cur_loc: TokLoc<'input>,
    start_loc: TokLoc<'input>,
    /// True if the last token was `as`, after which a `/` starts an XTCE
    /// type's path rather than being division
    after_as: bool,
}

impl<'input> Lexer<'input> {
    pub fn new(input: &'input str) -> Lexer<'input> {
        let cur_loc = TokLoc::new(input);
        Lexer {
            chars: input.char_indices(),
            cur_char: Some(None),
            prev_char: None,
            in_bytes: None,
            cur_loc,
            start_loc: cur_loc,
            after_as: false,
        }
    }

    // Move cur_loc to the character at the given offset, which is just
    // after the previously read character, or to the end of the input.
    fn advance_loc(&mut self, offset: usize) {
        match self.prev_char {
            None => {} // First character, already at 1:1
            Some('\n') => {
                self.cur_loc.lineno += 1;
                self.cur_loc.col = 1;
            }
            Some(_) => self.cur_loc.col += 1,
        }
        self.cur_loc.offset = offset;
    }

    // Record the starting location of a token
    pub fn start(&mut self) {
        self.start_loc = self.cur_loc
    }

    // Retrieve the current character.
    //
    // Returns: None if at end of file, Some(c) for the next character. Reading
    // a new character moves cur_loc to it; at end of file, cur_loc moves just
    // past the end of the input.
    pub fn cur_char(&mut self) -> Option<char> {
        match self.cur_char {
            None => None,
            Some(cache) => match cache {
                None => match self.chars.next() {
                    None => {
                        let len = self.cur_loc.input.len();
                        self.advance_loc(len);
                        self.cur_char = None;
                        None
                    }
                    Some((offset, c)) => {
                        self.advance_loc(offset);
                        self.prev_char = Some(c);
                        self.cur_char = Some(Some(c));
                        Some(c)
                    }
                },
                Some(c) => Some(c),
            },
        }
    }

    // If we have a queued character, discard it. This way, we will read the
    // next character when cur_char() is called
    pub fn discard_char(&mut self) {
        if self.cur_char.is_some() && self.cur_char.unwrap().is_some() {
            self.cur_char = Some(None);
        }
    }

    // Get the current character and discard it.
    //
    // Returns None if at the end of the file, otherwise Some(c) with the
    // character
    pub fn next_char(&mut self) -> Option<char> {
        match self.cur_char {
            None => None, // EOF
            Some(_cache) => {
                let c = self.cur_char();
                self.discard_char();
                c
            }
        }
    }

    // Return the current token as a string
    pub fn token(&mut self) -> &'input str {
        &self.cur_loc.input[self.start_loc.offset..self.cur_loc.offset]
    }

    // Return the location of the start of the token
    pub fn tok_loc(&mut self) -> TokLoc<'input> {
        self.start_loc
    }

    // Return the token string and location for a single character token
    // whose character was just read by next_char().
    fn single_char_token(&mut self) -> (&'input str, TokLoc<'input>) {
        self.start();
        self.cur_char(); // Move cur_loc past the token
        (self.token(), self.tok_loc())
    }

    /// Give the token string and location of a token whose first
    /// character was just read by next_char(), and which may have a second
    /// character, such as `*` and `*?`.
    ///
    /// # Arguments
    ///
    /// * `second` - The character that may follow
    ///
    /// # Returns
    ///
    /// The token string, its location and true if it has the second
    /// character.
    fn maybe_two_char_token(
        &mut self,
        second: char,
    ) -> (&'input str, TokLoc<'input>, bool) {
        self.start();
        self.maybe_two_char_token_started(second)
    }

    /// Like maybe_two_char_token(), when start() has already been called
    /// on the first character.
    ///
    /// # Arguments
    ///
    /// * `second` - The character that may follow
    ///
    /// # Returns
    ///
    /// The token string, its location and true if it has the second
    /// character.
    fn maybe_two_char_token_started(
        &mut self,
        second: char,
    ) -> (&'input str, TokLoc<'input>, bool) {
        let both = self.cur_char() == Some(second);
        if both {
            self.discard_char();
            self.cur_char(); // Move cur_loc past the token
        }
        (self.token(), self.tok_loc(), both)
    }

    /// Make a token from the result of maybe_two_char_token().
    ///
    /// # Arguments
    ///
    /// * `parts` - The token string, location and whether it has the
    ///             second character
    /// * `one`   - Makes the token without the second character
    /// * `two`   - Makes the token with it
    ///
    /// # Returns
    ///
    /// The token, ready for the parser.
    fn one_or_two(
        parts: (&'input str, TokLoc<'input>, bool),
        one: MakeTok<'input>,
        two: MakeTok<'input>,
    ) -> ParserItem<'input> {
        let (token, tok_loc, both) = parts;
        let tok = match both {
            false => one(token),
            true => two(token),
        };
        ParserItem::from(LexerItem {
            res: Ok((tok, tok_loc)),
        })
    }

    /// Discard a run of decimal digits, if any.
    fn skip_digits(&mut self) {
        while let Some('0'..='9') = self.cur_char() {
            self.discard_char();
        }
    }

    /// Parse a repetition count: `{n}`, `{n,}` or `{n,m}`, perhaps followed
    /// by `?` to make it lazy. The `{` has been read and start() called on
    /// it, and the current character is a digit. The parser checks the
    /// numbers.
    ///
    /// # Returns
    ///
    /// A Repeat or RepeatLazy token, or an error.
    fn repeat(&mut self) -> LexerItem<'input> {
        self.skip_digits();
        if self.cur_char() == Some(',') {
            self.discard_char();
            self.skip_digits();
        }
        if self.cur_char() != Some('}') {
            return self.invalid();
        }
        self.discard_char();
        let lazy = self.cur_char() == Some('?');
        if lazy {
            self.discard_char();
            self.cur_char(); // Move cur_loc past the token
        }
        let tok = match lazy {
            false => Tok::Repeat(self.token()),
            true => Tok::RepeatLazy(self.token()),
        };
        LexerItem {
            res: Ok((tok, self.tok_loc())),
        }
    }

    fn comment(&mut self) {
        loop {
            match self.cur_char() {
                None => break,
                Some('\n') => break,
                Some(_) => self.discard_char(),
            }
        }
    }

    // Parse a number. We are passed the first character, which was just read
    // by next_char() and is one that can start a number, i.e. a digit, a
    // period, or a plus or minus sign.
    fn number(&mut self, c: char) -> LexerItem<'input> {
        self.start();

        match c {
            // 0x[, 0d[ and 0b[ start a byte string in hex, decimal or
            // binary; starting with a digit, it can't be read as a name
            '0' if matches!(self.cur_char(), Some('x' | 'd' | 'b'))
                && self.peek_after() == Some('[') =>
            {
                let radix = match self.cur_char() {
                    Some('x') => 16,
                    Some('d') => 10,
                    _ => 2,
                };
                self.discard_char();
                self.cur_char(); // Move cur_loc past the prefix
                self.bytes_start(radix)
            }
            // 0x starts a hex number and 0b a binary one, as in Rust, with
            // _ allowed between digits
            '0' if matches!(self.cur_char(), Some('x') | Some('b')) => {
                let radix = match self.cur_char() {
                    Some('x') => 16,
                    _ => 2,
                };
                self.discard_char();
                while let Some(c) = self.cur_char() {
                    if !c.is_digit(radix) && c != '_' {
                        break;
                    }
                    self.discard_char();
                }
                LexerItem {
                    res: Ok((Tok::Integer(self.token()), self.tok_loc())),
                }
            }
            '0'..='9' => self.number_digit(),
            '.' => self.number_dot(),
            c => panic!("internal error: unexpected character {:?}", c),
        }
    }

    /// Give the character after the current one, without reading it.
    ///
    /// # Returns
    ///
    /// The character, or None at the end of the input.
    fn peek_after(&mut self) -> Option<char> {
        self.cur_char();
        self.chars.clone().next().map(|(_, c)| c)
    }

    /// Take the current character if it is the one given, once start()
    /// has been called on an operator's first character.
    ///
    /// # Arguments
    ///
    /// * `c` - The character
    ///
    /// # Returns
    ///
    /// True if it was taken.
    fn take(&mut self, c: char) -> bool {
        if self.cur_char() != Some(c) {
            return false;
        }
        self.discard_char();
        self.cur_char(); // Move cur_loc past the token
        true
    }

    /// Make a token of the characters read since start().
    ///
    /// # Arguments
    ///
    /// * `make` - Makes the token from its text
    ///
    /// # Returns
    ///
    /// The token, ready for the parser.
    fn made(&mut self, make: MakeTok<'input>) -> Option<ParserItem<'input>> {
        Some(ParserItem::from(LexerItem {
            res: Ok((make(self.token()), self.tok_loc())),
        }))
    }

    /// Lex an operator whose first character has been read: it may be
    /// followed by a character that makes a longer operator, or by `=`,
    /// for an assignment operator.
    ///
    /// # Arguments
    ///
    /// * `one`    - Makes the operator alone
    /// * `assign` - Makes it followed by `=`, if that is a token
    /// * `longer` - A second character and what it makes
    ///
    /// # Returns
    ///
    /// The token, ready for the parser.
    fn operator(
        &mut self,
        one: MakeTok<'input>,
        assign: Option<MakeTok<'input>>,
        longer: Option<(char, MakeTok<'input>)>,
    ) -> Option<ParserItem<'input>> {
        self.start();
        if let Some((c, make)) = longer {
            if self.take(c) {
                return self.made(make);
            }
        }
        if let Some(make) = assign {
            if self.take('=') {
                return self.made(make);
            }
        }
        self.cur_char(); // Move cur_loc past the token
        self.made(one)
    }

    /// Lex an absolute XTCE type's path after `as`, whose first `/` has
    /// been read, as `/SC/Tlm/TempType`: names joined by `/`, with no
    /// spaces, so that `$x as /SC/T / 2` divides what the path converts.
    ///
    /// # Returns
    ///
    /// The path's token, or an error if a `/` isn't followed by a name.
    fn xtce_type_path(&mut self) -> Option<ParserItem<'input>> {
        self.start();
        loop {
            match self.cur_char() {
                Some('a'..='z' | 'A'..='Z' | '_') => self.discard_char(),
                _ => return Some(ParserItem::from(self.invalid())),
            }
            while let Some('a'..='z' | 'A'..='Z' | '0'..='9' | '_') =
                self.cur_char()
            {
                self.discard_char();
            }
            if self.cur_char() != Some('/') {
                break;
            }
            self.discard_char();
        }
        self.made(Tok::XtceTypePath)
    }

    // We have at least one digit to the left of any possible period so far,
    // collect up any more
    fn number_digit(&mut self) -> LexerItem<'input> {
        loop {
            let c = self.cur_char();

            match c {
                None => {
                    let number = Tok::Float(self.token());
                    return LexerItem::<'input> {
                        res: Ok((number, self.tok_loc())),
                    };
                }
                Some('0'..='9') | Some('_') => {
                    self.discard_char();
                }
                // 1..2 is a range, not the number 1. followed by .2
                Some('.') if self.peek_after() == Some('.') => {
                    let number = Tok::Float(self.token());
                    return LexerItem {
                        res: Ok((number, self.tok_loc())),
                    };
                }
                Some('.') => {
                    self.discard_char();
                    return self.number_dot();
                }
                Some('e') | Some('E') => {
                    self.discard_char();
                    return self.number_exponent();
                }
                Some(_) => {
                    let number = Tok::Float(self.token());
                    return LexerItem {
                        res: Ok((number, self.tok_loc())),
                    };
                }
            }
        }
    }

    // We parsed one or more digits, then a period. What's next? Possible
    // digits after the period
    fn number_dot(&mut self) -> LexerItem<'input> {
        loop {
            let c = self.cur_char();

            match c {
                None => {
                    let number = Tok::Float(self.token());
                    return LexerItem {
                        res: Ok((number, self.tok_loc())),
                    };
                }
                Some('0'..='9') | Some('_') => {
                    self.discard_char();
                }
                Some('e') | Some('E') => {
                    self.discard_char();
                    return self.number_exponent();
                }
                Some(_) => {
                    let number = Tok::Float(self.token());
                    return LexerItem {
                        res: Ok((number, self.tok_loc())),
                    };
                }
            }
        }
    }

    // We saw the 'e' or 'E' that marks the start of an exponent
    fn number_exponent(&mut self) -> LexerItem<'input> {
        // There may be a sign, either positive or negative, next.
        match self.cur_char() {
            None => return self.invalid(),
            Some('+') | Some('-') => self.discard_char(),
            _ => {}
        };

        // Now we need at least one digit
        match self.cur_char() {
            None => return self.invalid(),
            Some('0'..='9') => {
                self.discard_char();
            }
            Some(_) => return self.invalid(),
        }

        // Gather up any more digits
        loop {
            match self.cur_char() {
                None => {
                    let number = Tok::Float(self.token());
                    return LexerItem {
                        res: Ok((number, self.tok_loc())),
                    };
                }
                Some('0'..='9') => {
                    self.discard_char();
                }
                _ => {
                    let number = Tok::Float(self.token());
                    return LexerItem {
                        res: Ok((number, self.tok_loc())),
                    };
                }
            }
        }
    }

    // Parse a keyword. The current character is known to be a valid keyword
    // characters. Chop it off and let keyword_cont() take it from there.
    fn keyword(&mut self) -> LexerItem<'input> {
        self.start();
        self.discard_char();
        self.keyword_cont()
    }

    /// Start a byte string, once its prefix, 0x, 0d or 0b, has been read,
    /// with the [ that follows it next.
    ///
    /// # Arguments
    ///
    /// * `radix` - The base: 16, 10 or 2
    ///
    /// # Returns
    ///
    /// The BytesStart token, its text the prefix.
    fn bytes_start(&mut self, radix: u32) -> LexerItem<'input> {
        let (token, loc) = (self.token(), self.tok_loc());
        self.discard_char();
        self.in_bytes = Some(radix);
        LexerItem {
            res: Ok((Tok::BytesStart(token), loc)),
        }
    }

    // Parse a keyword. We are passed the first character of the keyword,
    // which is known to be a valid keyword character. The current character
    // may or may not be a valid keyword characters and could be EOF.
    // The function start() must have been called to mark the beginning of
    // the keyword.
    fn keyword_cont(&mut self) -> LexerItem<'input> {
        loop {
            let c = self.cur_char();

            match c {
                None => {
                    let token = self.token();
                    return self.lookup_keyword(token);
                }
                Some('a'..='z') | Some('A'..='Z') | Some('0'..='9')
                | Some('_') => {
                    self.discard_char();
                }
                Some(_) => {
                    let token = self.token();
                    return self.lookup_keyword(token);
                }
            }
        }
    }

    fn lookup_keyword(&mut self, cmd: &str) -> LexerItem<'input> {
        let tok = match cmd {
            "expect_tty" => Tok::ExpectTty(self.token()),
            "expect_tty_secret" => Tok::ExpectTtySecret(self.token()),
            "break" => Tok::Break(self.token()),
            "fn" => Tok::Fn(self.token()),
            "interact" => Tok::Interact(self.token()),
            "return" => Tok::Return(self.token()),
            "as" => Tok::As(self.token()),
            "pack" => Tok::Pack(self.token()),
            "space_system" => Tok::SpaceSystemKw(self.token()),
            "unpack" => Tok::Unpack(self.token()),
            "call" => Tok::Call(self.token()),
            "crc" => Tok::Crc(self.token()),
            "else" => Tok::Else(self.token()),
            "env" => Tok::Env(self.token()),
            "eof" => Tok::Eof(self.token()),
            "overrun" => Tok::Overrun(self.token()),
            "false" => Tok::False(self.token()),
            "if" => Tok::If(self.token()),
            "nomatch" => Tok::NoMatch(self.token()),
            "pattern" => Tok::PatternKw(self.token()),
            "send_tty" => Tok::SendTty(self.token()),
            "send_log" => Tok::SendLog(self.token()),
            "on_exit" => Tok::OnExit(self.token()),
            "text" => Tok::Text(self.token()),
            "timeout" => Tok::Timeout(self.token()),
            "true" => Tok::True(self.token()),
            "unbounded" => Tok::Unbounded(self.token()),
            "within" => Tok::Within(self.token()),
            "max" => Tok::Max(self.token()),
            "control" => Tok::Control(self.token()),
            "memory" => Tok::Memory(self.token()),
            "io" => Tok::Io(self.token()),
            "peek" => Tok::Peek(self.token()),
            "config" => Tok::Config(self.token()),
            "eprint" => Tok::Eprint(self.token()),
            "eprintln" => Tok::Eprintln(self.token()),
            "exit" => Tok::Exit(self.token()),
            "continue" => Tok::Continue(self.token()),
            "expect" => Tok::Expect(self.token()),
            "expect_after" => Tok::ExpectAfter(self.token()),
            "expect_before" => Tok::ExpectBefore(self.token()),
            "failure" => Tok::ExitFailure(self.token()),
            "loop" => Tok::Loop(self.token()),
            "match" => Tok::Match(self.token()),
            "none" => Tok::NoneValue(self.token()),
            "otherwise" => Tok::Otherwise(self.token()),
            "print" => Tok::Print(self.token()),
            "println" => Tok::Println(self.token()),
            "send" => Tok::Send(self.token()),
            "sleep" => Tok::Sleep(self.token()),
            "success" => Tok::ExitSuccess(self.token()),
            "try" => Tok::Try(self.token()),
            // Any other word: a function, a setting or a CRC parameter,
            // which the parser checks
            _ => Tok::Id(self.token()),
        };
        LexerItem {
            res: Ok((tok, self.tok_loc())),
        }
    }

    // Parse a text string. We've discarded the quote character by the time we
    // get here
    //
    // Returns: Ok(Tok, TokLoc) on success, Err(LexicalError) on failure
    fn text_string(&mut self) -> LexerItem<'input> {
        // The token is the text between the quotes
        self.cur_char();
        self.start();

        loop {
            match self.next_char() {
                None => {
                    return LexerItem {
                        res: Err(LexicalError::UnexpectedEOF),
                    }
                }
                Some('"') => {
                    return LexerItem {
                        res: Ok((
                            Tok::TextString(self.token()),
                            self.tok_loc(),
                        )),
                    }
                }
                Some(_) => {}
            }
        }
    }

    /// Read the digits of one byte inside a byte string. The first digit
    /// was just read by next_char(). The parser decides whether the value
    /// fits in a byte.
    ///
    /// # Arguments
    ///
    /// * `radix` - The base: 16, 10 or 2
    ///
    /// # Returns
    ///
    /// The Digits token.
    fn byte_digits(&mut self, radix: u32) -> LexerItem<'input> {
        self.start();

        loop {
            match self.cur_char() {
                Some(c) if c.is_digit(radix) => self.discard_char(),
                _ => {
                    return LexerItem {
                        res: Ok((
                            Tok::Digits(self.token(), radix),
                            self.tok_loc(),
                        )),
                    }
                }
            }
        }
    }

    /// Get the next token inside a byte string, between its [ and ].
    ///
    /// # Arguments
    ///
    /// * `radix` - The base of its bytes: 16, 10 or 2
    ///
    /// # Returns
    ///
    /// The token, or None at the end of the input.
    fn next_bytes(&mut self, radix: u32) -> Option<ParserItem<'input>> {
        loop {
            match self.next_char() {
                None => return None, // EOF, the parser reports the missing ]
                Some(' ') | Some('\t') | Some('\n') => {}
                Some(':') => {
                    let (token, tok_loc) = self.single_char_token();
                    return Some(ParserItem::from(LexerItem {
                        res: Ok((Tok::Colon(token), tok_loc)),
                    }));
                }
                Some('-') => {
                    let (token, tok_loc) = self.single_char_token();
                    return Some(ParserItem::from(LexerItem {
                        res: Ok((Tok::Dash(token), tok_loc)),
                    }));
                }
                Some(']') => {
                    self.in_bytes = None;
                    let (token, tok_loc) = self.single_char_token();
                    return Some(ParserItem::from(LexerItem {
                        res: Ok((Tok::RBracket(token), tok_loc)),
                    }));
                }
                Some(c) if c.is_digit(radix) => {
                    return Some(ParserItem::from(self.byte_digits(radix)))
                }
                Some(_) => {
                    self.start();
                    return Some(ParserItem::from(self.invalid()));
                }
            }
        }
    }

    // Skip a whitespace sequence, if any. We've discarded the initial
    // whitespace character.
    fn skip_whitespace(&mut self) {
        loop {
            match self.cur_char() {
                None => break,
                Some(' ') | Some('\t') | Some('\n') => self.discard_char(),
                Some(_) => break,
            }
        }
    }

    // Handle invalid input by gobbling up everything up to a character that
    // may mark the end of a syntactical unit.
    fn invalid(&mut self) -> LexerItem<'input> {
        let result: LexerItem<'input>;

        loop {
            match self.cur_char() {
                None => {
                    result = LexerItem {
                        res: Err(LexicalError::InvalidInput(
                            self.token(),
                            self.tok_loc(),
                        )),
                    };
                    break;
                }
                Some(';') | Some(':') | Some('}') | Some(']') | Some('\n')
                | Some(' ') => {
                    result = LexerItem {
                        res: Err(LexicalError::InvalidInput(
                            self.token(),
                            self.tok_loc(),
                        )),
                    };
                    break;
                }
                Some(_) => self.discard_char(),
            }
        }

        result
    }
}

impl<'input> Iterator for Lexer<'input> {
    type Item = ParserItem<'input>;

    fn next(&mut self) -> Option<Self::Item> {
        let item = self.next_token();
        self.after_as = matches!(item, Some(Ok((_, Tok::As(_), _))));
        item
    }
}

impl<'input> Lexer<'input> {
    /// Give the next token.
    ///
    /// # Returns
    ///
    /// The token, an error, or None at the end of the input.
    fn next_token(&mut self) -> Option<ParserItem<'input>> {
        if let Some(radix) = self.in_bytes {
            return self.next_bytes(radix);
        }

        loop {
            let c = self.next_char();

            match c {
                None => return None, // EOF

                Some('\n') => {}
                Some(':') => {
                    let (token, tok_loc) = self.single_char_token();
                    return Some(ParserItem::from(LexerItem {
                        res: Ok((Tok::Colon(token), tok_loc)),
                    }));
                }
                Some(';') => {
                    let (token, tok_loc) = self.single_char_token();
                    return Some(ParserItem::from(LexerItem {
                        res: Ok((Tok::Semicolon(token), tok_loc)),
                    }));
                }
                // A { followed by a digit is a repetition count, and
                // otherwise starts a block
                Some('{') => {
                    self.start();
                    if let Some('0'..='9') = self.cur_char() {
                        return Some(ParserItem::from(self.repeat()));
                    }
                    // {( starts a count worked out from constants; no
                    // block starts with (
                    if self.take('(') {
                        return self.made(Tok::RepeatOpen);
                    }
                    return Some(ParserItem::from(LexerItem {
                        res: Ok((Tok::LBrace(self.token()), self.tok_loc())),
                    }));
                }
                Some('(') => {
                    let (token, tok_loc) = self.single_char_token();
                    return Some(ParserItem::from(LexerItem {
                        res: Ok((Tok::LParen(token), tok_loc)),
                    }));
                }
                Some(')') => {
                    let (token, tok_loc) = self.single_char_token();
                    return Some(ParserItem::from(LexerItem {
                        res: Ok((Tok::RParen(token), tok_loc)),
                    }));
                }
                Some('|') => {
                    return self.operator(
                        Tok::Bar,
                        Some(Tok::BarEq),
                        Some(('|', Tok::OrOr)),
                    )
                }
                Some('&') => {
                    return self.operator(
                        Tok::Amp,
                        Some(Tok::AmpEq),
                        Some(('&', Tok::AndAnd)),
                    )
                }
                Some('/') if self.after_as => return self.xtce_type_path(),
                Some('/') => {
                    return self.operator(Tok::Slash, Some(Tok::SlashEq), None)
                }
                Some('%') => {
                    return self.operator(
                        Tok::Percent,
                        Some(Tok::PercentEq),
                        None,
                    )
                }
                // -, -=, and ->, before the type a procedure returns
                Some('-') => {
                    return self.operator(
                        Tok::Dash,
                        Some(Tok::MinusEq),
                        Some(('>', Tok::Arrow)),
                    )
                }
                // <, <=, << and <<=, and the same for >
                Some(c @ ('<' | '>')) => {
                    self.start();
                    let (one, eq, two, two_eq): (
                        MakeTok<'input>,
                        MakeTok<'input>,
                        MakeTok<'input>,
                        MakeTok<'input>,
                    ) = match c {
                        '<' => (Tok::Lt, Tok::Le, Tok::Shl, Tok::ShlEq),
                        _ => (Tok::Gt, Tok::Ge, Tok::Shr, Tok::ShrEq),
                    };
                    if self.take(c) {
                        return match self.take('=') {
                            true => self.made(two_eq),
                            false => self.made(two),
                        };
                    }
                    if self.take('=') {
                        return self.made(eq);
                    }
                    self.cur_char(); // Move cur_loc past the token
                    return self.made(one);
                }
                // = is assignment, and == equality
                Some('=') => {
                    self.start();
                    let tok = match self.cur_char() {
                        Some('=') => {
                            self.discard_char();
                            self.cur_char();
                            Tok::EqEq(self.token())
                        }
                        _ => Tok::Equals(self.token()),
                    };
                    return Some(ParserItem::from(LexerItem {
                        res: Ok((tok, self.tok_loc())),
                    }));
                }
                // != is inequality, and a lone ! is not
                Some('!') => {
                    return self.operator(Tok::Bang, Some(Tok::NotEq), None)
                }
                Some(',') => {
                    let (token, tok_loc) = self.single_char_token();
                    return Some(ParserItem::from(LexerItem {
                        res: Ok((Tok::Comma(token), tok_loc)),
                    }));
                }
                Some('^') => {
                    return self.operator(Tok::Caret, Some(Tok::CaretEq), None)
                }
                // A $ followed by a letter or _ starts a name, and by { an
                // XTCE name; any other $ is the end anchor
                Some('$') => {
                    self.start();
                    match self.cur_char() {
                        Some('a'..='z' | 'A'..='Z' | '_') => {
                            while let Some(
                                'a'..='z' | 'A'..='Z' | '0'..='9' | '_',
                            ) = self.cur_char()
                            {
                                self.discard_char();
                            }
                            return Some(ParserItem::from(LexerItem {
                                res: Ok((
                                    Tok::Name(self.token()),
                                    self.tok_loc(),
                                )),
                            }));
                        }
                        // ${path} is an XTCE name, which runs to the }
                        Some('{') => {
                            self.discard_char();
                            loop {
                                match self.cur_char() {
                                    Some('}') => break,
                                    None | Some('\n') => {
                                        return Some(ParserItem::from(
                                            LexerItem {
                                                res: Err(
                                                    LexicalError::XtceName(
                                                        self.tok_loc(),
                                                    ),
                                                ),
                                            },
                                        ))
                                    }
                                    Some(_) => self.discard_char(),
                                }
                            }
                            self.discard_char();
                            self.cur_char(); // Move cur_loc past the token
                            return Some(ParserItem::from(LexerItem {
                                res: Ok((
                                    Tok::XtceName(self.token()),
                                    self.tok_loc(),
                                )),
                            }));
                        }
                        Some('0'..='9') => {
                            return Some(ParserItem::from(self.invalid()))
                        }
                        _ => {}
                    }
                    return Some(ParserItem::from(LexerItem {
                        res: Ok((Tok::Dollar(self.token()), self.tok_loc())),
                    }));
                }
                Some('*') => {
                    return self.operator(
                        Tok::Star,
                        Some(Tok::StarEq),
                        Some(('?', Tok::StarLazy)),
                    )
                }
                Some('?') => {
                    let parts = self.maybe_two_char_token('?');
                    return Some(Self::one_or_two(
                        parts,
                        Tok::Question,
                        Tok::QuestionLazy,
                    ));
                }
                Some('+') => {
                    return self.operator(
                        Tok::Plus,
                        Some(Tok::PlusEq),
                        Some(('?', Tok::PlusLazy)),
                    )
                }
                // A . followed by a digit starts a number; .. is a range,
                // and ..= an inclusive one
                Some('.') => {
                    self.start();
                    if let Some('0'..='9') = self.cur_char() {
                        return Some(ParserItem::from(self.number_dot()));
                    }
                    if self.take('.') {
                        return match self.take('=') {
                            true => self.made(Tok::DotDotEq),
                            false => self.made(Tok::DotDot),
                        };
                    }
                    self.cur_char(); // Move cur_loc past the token
                    return self.made(Tok::Dot);
                }
                Some('}') => {
                    let (token, tok_loc) = self.single_char_token();
                    return Some(ParserItem::from(LexerItem {
                        res: Ok((Tok::RBrace(token), tok_loc)),
                    }));
                }
                Some(']') => {
                    let (token, tok_loc) = self.single_char_token();
                    return Some(ParserItem::from(LexerItem {
                        res: Ok((Tok::RBracket(token), tok_loc)),
                    }));
                }
                Some('"') => return Some(ParserItem::from(self.text_string())),
                Some(' ') | Some('\t') => self.skip_whitespace(),
                Some('#') => self.comment(),
                Some('[') => {
                    let (token, tok_loc) = self.single_char_token();
                    return Some(ParserItem::from(LexerItem {
                        res: Ok((Tok::LBracket(token), tok_loc)),
                    }));
                }
                Some('a'..='z') | Some('A'..='Z') | Some('_') => {
                    return Some(ParserItem::from(self.keyword()))
                }
                Some(c @ '0'..='9') => {
                    return Some(ParserItem::from(self.number(c)))
                }
                Some(_) => {
                    self.start();
                    return Some(ParserItem::from(self.invalid()));
                }
            };
        }
    }
}

#[cfg(test)]
mod test {
    use super::{Lexer, LexerItem, Tok, TokLoc};

    #[test]
    fn test_iterator_empty_input() {
        let mut lexer = Lexer::new("");
        let c = lexer.next_char();
        assert!(c.is_none());
    }

    #[test]
    fn test_iterator_cur_discard_char() {
        let mut lexer = Lexer::new("abc");

        let c = lexer.cur_char();
        println!("c0 {:?}", c);
        assert!(c.is_some());
        assert_eq!(c.unwrap(), 'a');
        assert_eq!(lexer.cur_loc.offset, 0);

        let c = lexer.cur_char();
        println!("c1 {:?}", c);
        assert!(c.is_some());
        assert_eq!(c.unwrap(), 'a');
        assert_eq!(lexer.cur_loc.offset, 0);

        lexer.discard_char();
        let c = lexer.cur_char();
        println!("c2 {:?}", c);
        assert!(c.is_some());
        assert_eq!(c.unwrap(), 'b');
        assert_eq!(lexer.cur_loc.offset, 1);

        let c = lexer.cur_char();
        println!("c3 {:?}", c);
        assert!(c.is_some());
        assert_eq!(c.unwrap(), 'b');
        assert_eq!(lexer.cur_loc.offset, 1);

        lexer.discard_char();
        let c = lexer.cur_char();
        println!("c4 {:?}", c);
        assert!(c.is_some());
        assert_eq!(c.unwrap(), 'c');
        assert_eq!(lexer.cur_loc.offset, 2);

        lexer.discard_char();
        let c = lexer.cur_char();
        println!("c5 {:?}", c);
        assert!(c.is_none());
    }

    #[test]
    fn test_iterator_next() {
        let mut lexer = Lexer::new("abc");

        let c = lexer.next_char();
        println!("c0 {:?}", c);
        assert!(c.is_some());
        assert_eq!(c.unwrap(), 'a');
        assert_eq!(lexer.cur_loc.offset, 0);

        let c = lexer.next_char();
        println!("c1 {:?}", c);
        assert!(c.is_some());
        assert_eq!(c.unwrap(), 'b');
        assert_eq!(lexer.cur_loc.offset, 1);

        let c = lexer.next_char();
        println!("c2 {:?}", c);
        assert!(c.is_some());
        assert_eq!(c.unwrap(), 'c');
        assert_eq!(lexer.cur_loc.offset, 2);

        let c = lexer.next_char();
        println!("c3 {:?}", c);
        assert!(c.is_none());
    }

    #[test]
    fn test_lexer_empty_input() {
        let lexer = Lexer::new("");
        for token in lexer {
            println!("token {:?}", token);
        }
    }

    #[test]
    fn test_lexer_comment() {
        let mut lexer = Lexer::new("# This is a comment\n");
        assert!(lexer.next().is_none(), "a comment gives no tokens");
    }

    #[test]
    fn test_lexer_tokens() {
        let input = "break;";
        let lexer = Lexer::new(input);
        for (i, tok) in lexer.enumerate() {
            println!("actual token {:?}", tok);
            assert!(tok.is_ok());
            let actual = tok.unwrap();

            match i {
                0 => test_assert_match(
                    actual,
                    (
                        Tok::Break("break"),
                        TokLoc {
                            offset: 0,
                            lineno: 1,
                            col: 1,
                            input,
                        },
                    ),
                ),
                1 => test_assert_match(
                    actual,
                    (
                        Tok::Semicolon(";"),
                        TokLoc {
                            offset: 5,
                            lineno: 1,
                            col: 6,
                            input,
                        },
                    ),
                ),
                _ => panic!("break; makes two tokens, not {}", i + 1),
            }
        }
    }

    #[test]
    fn test_lexer_number() {
        struct TestData<'input> {
            input: &'static str,
            expected: LexerItem<'input>,
        }
        const TEST_DATA: [TestData; 1] = [
            TestData {
                input: "0",
                expected: LexerItem {
                    res: Ok((
                        Tok::Float("0"),
                        TokLoc {
                            offset: 0,
                            lineno: 1,
                            col: 1,
                            input: "0",
                        },
                    )),
                },
            },
            /*
                                `
                                Some(Ok((0, Tok::Float(SimpleToken {
                                    info: LexerTokenInfo {
                                        lineno: 1,
                                        col: 1,
                                        string: "0",
                                    },
                                }), 1)))},
                        TestData {input: "12",
                            expected: Some(Ok((0, Tok::Float(SimpleToken {
                                    info: LexerTokenInfo {
                                        lineno: 1,
                                        col: 1,
                                        string: "12",
                                    },
                                }), 2)))},
                        TestData {input: "+0",
                            expected: Some(Ok((0, Tok::Float(SimpleToken {
                                    info: LexerTokenInfo {
                                        lineno: 1,
                                        col: 1,
                                        string: "+0",
                                    },
                                }), 2)))},
                        TestData {input: "-0",
                            expected: Some(Ok((0, Tok::Float(SimpleToken {
                                    info: LexerTokenInfo {
                                        lineno: 1,
                                        col: 1,
                                        string: "-0",
                                    },
                                }), 2)))},
                        TestData {input: "-.",
                            expected: Some(Ok((0, Tok::Invalid(
                                LexicalError::InvalidInput(LexerTokenInfo {
                                            lineno: 1,
                                            col: 1,
                                            string: "-.",
                                        },
                                    )), 2)))},
                        TestData {input: "0.1",
                            expected: Some(Ok((0, Tok::Float(SimpleToken {
                                    info: LexerTokenInfo {
                                        lineno: 1,
                                        col: 1,
                                        string: "0.1",
                                    },
                                }), 3)))},
                        TestData {input: "123.456",
                            expected: Some(Ok((0, Tok::Float(SimpleToken {
                                    info: LexerTokenInfo {
                                        lineno: 1,
                                        col: 1,
                                        string: "123.456",
                                    },
                                }), 7)))},
                        TestData {input: "-.9",
                            expected: Some(Ok((0, Tok::Float(SimpleToken {
                                    info: LexerTokenInfo {
                                        lineno: 1,
                                        col: 1,
                                        string: "-.9",
                                    },
                                }), 3)))},
                        TestData {input: "-.98",
                            expected: Some(Ok((0, Tok::Float(SimpleToken {
                                    info: LexerTokenInfo {
                                        lineno: 1,
                                        col: 1,
                                        string: "-.98",
                                    },
                                }), 4)))},
                        TestData {input: "1e7",
                            expected: Some(Ok((0, Tok::Float(SimpleToken {
                                    info: LexerTokenInfo {
                                        lineno: 1,
                                        col: 1,
                                        string: "1e7",
                                    },
                                }), 3)))},
                        TestData {input: "1e+7",
                            expected: Some(Ok((0, Tok::Float(SimpleToken {
                                    info: LexerTokenInfo {
                                        lineno: 1,
                                        col: 1,
                                        string: "1e+7",
                                    },
                                }), 4)))},
                        TestData {input: "1e-7",
                            expected: Some(Ok((0, Tok::Float(SimpleToken {
                                    info: LexerTokenInfo {
                                        lineno: 1,
                                        col: 1,
                                        string: "1e-7",
                                    },
                                }), 4)))},
                        TestData {input: "1e-76",
                            expected: Some(Ok((0, Tok::Float(SimpleToken {
                                    info: LexerTokenInfo {
                                        lineno: 1,
                                        col: 1,
                                        string: "1e-76",
                                    },
                                }), 5)))},
            */
        ];

        for test_data in TEST_DATA {
            let mut lexer = Lexer::new(test_data.input);
            let expected = test_data.expected;
            let expected_value = expected.res.unwrap();

            let actual = lexer.next();
            let actual_value = actual.unwrap().unwrap();

            println!("input {} expected {:?}", test_data.input, expected_value);
            println!("   actual {:?}", actual_value);
            assert_eq!(expected_value.0, actual_value.1);
            assert_eq!(expected_value.1, actual_value.2);
        }
    }

    #[test]
    fn test_lexer_all_tokens() {
        let input = "# This is a test of the lexer\n".to_owned()
            + "\t# This was indented with a tab\n"
            + "send 0x[0123 ff 1 0] 0x[aa];\n"
            + "expect 0x[f0:f0 0f : 0f ];\n"
            + "sleep 0.1;\n"
            + "loop {\n"
            + "    match {\n"
            + "    try($_) 0x[a:f] { break; }\n"
            + "    try($_) 0x[12:7f ab] {\n"
            + "        println \"string\";\n"
            + "        print \"one\" \" two\" \"\\n\";\n"
            + "        exit success;\n"
            + "    }\n"
            + "    otherwise {\n"
            + "        println \"text string\"\n"
            + "            \"over two lines\";\n"
            + "    }\n"
            + "}\n"
            + "exit failure;\n"
            + "# end of input\n";
        println!();
        print!("{}", input);
        let lexer = Lexer::new(&input);

        for lex in lexer {
            println!("token {:?}", lex);
        }
        println!("Reached EOF");
    }

    #[test]
    fn test_lexer_hex_string_brackets() {
        let input = "send 0x[];";
        let lexer = Lexer::new(input);
        let expected = [
            (Tok::Send("send"), 0, 1),
            (Tok::BytesStart("0x"), 5, 6),
            (Tok::RBracket("]"), 8, 9),
            (Tok::Semicolon(";"), 9, 10),
        ];
        let mut i = 0;
        for actual in lexer {
            println!("actual token {:?}", actual);
            assert!(actual.is_ok());
            assert!(i < expected.len());
            let (tok, offset, col) = expected[i];
            test_assert_match(
                actual.unwrap(),
                (
                    tok,
                    TokLoc {
                        offset,
                        lineno: 1,
                        col,
                        input,
                    },
                ),
            );
            i += 1;
        }
        assert_eq!(i, expected.len());
    }

    #[test]
    fn test_lexer_hex_bytes() {
        let input = "expect 0x[f0:F0 a\n 0123];";
        let lexer = Lexer::new(input);
        let expected = [
            (Tok::Expect("expect"), 0, 1, 1),
            (Tok::BytesStart("0x"), 7, 1, 8),
            (Tok::Digits("f0", 16), 10, 1, 11),
            (Tok::Colon(":"), 12, 1, 13),
            (Tok::Digits("F0", 16), 13, 1, 14),
            (Tok::Digits("a", 16), 16, 1, 17),
            (Tok::Digits("0123", 16), 19, 2, 2),
            (Tok::RBracket("]"), 23, 2, 6),
            (Tok::Semicolon(";"), 24, 2, 7),
        ];
        let mut i = 0;
        for actual in lexer {
            println!("actual token {:?}", actual);
            assert!(actual.is_ok());
            assert!(i < expected.len());
            let (tok, offset, lineno, col) = expected[i];
            test_assert_match(
                actual.unwrap(),
                (
                    tok,
                    TokLoc {
                        offset,
                        lineno,
                        col,
                        input,
                    },
                ),
            );
            i += 1;
        }
        assert_eq!(i, expected.len());
    }

    #[test]
    fn test_lexer_hex_invalid() {
        let input = "0x[zz:ff]";
        let tokens: Vec<_> = Lexer::new(input).collect();
        println!("tokens {:?}", tokens);
        assert_eq!(tokens.len(), 5);
        assert!(matches!(tokens[0], Ok((_, Tok::BytesStart("0x"), _))));
        assert!(matches!(
            tokens[1],
            Err(super::LexicalError::InvalidInput("zz", _))
        ));
        assert!(matches!(tokens[2], Ok((_, Tok::Colon(":"), _))));
        assert!(matches!(tokens[3], Ok((_, Tok::Digits("ff", 16), _))));
        assert!(matches!(tokens[4], Ok((_, Tok::RBracket("]"), _))));
    }

    #[test]
    fn test_lexer_byte_bases() {
        // Each base takes only its own digits, and a bare [ is an error
        let tokens: Vec<_> = Lexer::new("0d[10 255] 0b[0101 1]")
            .map(|t| t.unwrap().1)
            .collect();
        assert_eq!(
            tokens,
            vec![
                Tok::BytesStart("0d"),
                Tok::Digits("10", 10),
                Tok::Digits("255", 10),
                Tok::RBracket("]"),
                Tok::BytesStart("0b"),
                Tok::Digits("0101", 2),
                Tok::Digits("1", 2),
                Tok::RBracket("]"),
            ]
        );
        let tokens: Vec<_> = Lexer::new("0d[1a]").collect();
        assert!(tokens.iter().any(|t| t.is_err()));
        let tokens: Vec<_> = Lexer::new("0b[2]").collect();
        assert!(tokens.iter().any(|t| t.is_err()));
        // A bare [ starts an array or an index, not a byte string
        let tokens: Vec<Tok> =
            Lexer::new("[01]").map(|t| t.unwrap().1).collect();
        assert_eq!(
            tokens,
            vec![Tok::LBracket("["), Tok::Float("01"), Tok::RBracket("]")]
        );
        // hex is no longer special: it is a name, and 0x alone a number
        let tokens: Vec<Tok> =
            Lexer::new("hex 0x1f").map(|t| t.unwrap().1).collect();
        assert_eq!(tokens, vec![Tok::Id("hex"), Tok::Integer("0x1f")]);
        assert_eq!(
            Tok::Digits("255", 10).byte_value(Default::default()),
            Ok(255)
        );
        assert!(Tok::Digits("256", 10)
            .byte_value(Default::default())
            .is_err());
        assert_eq!(
            Tok::Digits("11111111", 2).byte_value(Default::default()),
            Ok(255)
        );
    }

    #[test]
    fn test_lexer_pattern_tokens() {
        let input = "( | ) . * *? + +? ? ?? {2} {2,}? { 0x[30-39] .5 +1";
        let tokens: Vec<Tok> =
            Lexer::new(input).map(|t| t.unwrap().1).collect();
        assert_eq!(
            tokens,
            vec![
                Tok::LParen("("),
                Tok::Bar("|"),
                Tok::RParen(")"),
                Tok::Dot("."),
                Tok::Star("*"),
                Tok::StarLazy("*?"),
                Tok::Plus("+"),
                Tok::PlusLazy("+?"),
                Tok::Question("?"),
                Tok::QuestionLazy("??"),
                Tok::Repeat("{2}"),
                Tok::RepeatLazy("{2,}?"),
                Tok::LBrace("{"),
                Tok::BytesStart("0x"),
                Tok::Digits("30", 16),
                Tok::Dash("-"),
                Tok::Digits("39", 16),
                Tok::RBracket("]"),
                Tok::Float(".5"),
                Tok::Plus("+"),
                Tok::Float("1"),
            ]
        );
    }

    #[test]
    fn test_lexer_operators() {
        let input = "- -= + += * *= / /= % %= & && &= | || |= ^ ^= ! != \
                     < <= << <<= > >= >> >>= .. ..= [ as 1..2 0x_ff 0b10 1_000";
        let tokens: Vec<Tok> =
            Lexer::new(input).map(|t| t.unwrap().1).collect();
        assert_eq!(
            tokens,
            vec![
                Tok::Dash("-"),
                Tok::MinusEq("-="),
                Tok::Plus("+"),
                Tok::PlusEq("+="),
                Tok::Star("*"),
                Tok::StarEq("*="),
                Tok::Slash("/"),
                Tok::SlashEq("/="),
                Tok::Percent("%"),
                Tok::PercentEq("%="),
                Tok::Amp("&"),
                Tok::AndAnd("&&"),
                Tok::AmpEq("&="),
                Tok::Bar("|"),
                Tok::OrOr("||"),
                Tok::BarEq("|="),
                Tok::Caret("^"),
                Tok::CaretEq("^="),
                Tok::Bang("!"),
                Tok::NotEq("!="),
                Tok::Lt("<"),
                Tok::Le("<="),
                Tok::Shl("<<"),
                Tok::ShlEq("<<="),
                Tok::Gt(">"),
                Tok::Ge(">="),
                Tok::Shr(">>"),
                Tok::ShrEq(">>="),
                Tok::DotDot(".."),
                Tok::DotDotEq("..="),
                Tok::LBracket("["),
                Tok::As("as"),
                Tok::Float("1"),
                Tok::DotDot(".."),
                Tok::Float("2"),
                Tok::Integer("0x_ff"),
                Tok::Integer("0b10"),
                Tok::Float("1_000"),
            ]
        );
    }

    #[test]
    fn test_repeat_bounds() {
        let loc = TokLoc::new("");
        assert_eq!(Tok::Repeat("{3}").repeat_bounds(loc), Ok((3, Some(3))));
        assert_eq!(Tok::Repeat("{3,}").repeat_bounds(loc), Ok((3, None)));
        assert_eq!(
            Tok::RepeatLazy("{0,7}?").repeat_bounds(loc),
            Ok((0, Some(7)))
        );
        assert!(Tok::Repeat("{7,3}").repeat_bounds(loc).is_err());
        assert!(Tok::Repeat("{4294967296}").repeat_bounds(loc).is_err());
    }

    fn test_assert_match(
        actual: (TokLoc, Tok, TokLoc),
        expected: (Tok, TokLoc),
    ) {
        assert_eq!(actual.1, expected.0);
        assert_eq!(actual.2, expected.1);
    }
}
