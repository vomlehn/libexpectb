//! The matcher's memory budget, kept by the parser.
//!
//! The memory each `expect` and `match` needs is worked out from its
//! patterns by arithmetic, before anything is compiled. A command is only
//! compiled while the script as a whole still fits the limit, so a script
//! that needs too much is rejected without allocating what it asks for,
//! and the error can still give the full amount the script needs.

use crate::cmd::{Clause, Cmds, Match, Try};
use crate::lexer::TokLoc;
use crate::matcher::MatchSizing;
use crate::nfa::Program;
use crate::pattern::Pattern;
use crate::value::NameRef;
use std::cell::RefCell;

/// Make a match command from its tries, compiling their patterns only
/// while the script still fits the budget. A script over its limit fails
/// once it has been parsed, so its commands are never executed.
///
/// # Arguments
///
/// * `budget`    - The budget
/// * `loc`       - Where the match starts
/// * `tries`     - Each try's capture, if any, its pattern and the
///                 commands it executes
/// * `otherwise` - The commands to execute if no try matches, if any
///
/// # Returns
///
/// The command.
pub fn match_cmd(
    budget: &RefCell<Budget>,
    loc: TokLoc,
    tries: Vec<(Option<NameRef>, Pattern, Cmds)>,
    otherwise: Option<Clause>,
) -> Match {
    let horns: Vec<&Pattern> =
        tries.iter().map(|(_, pattern, _)| pattern).collect();
    let fits = budget.borrow_mut().admit("match", loc.lineno(), &horns);
    let tries = tries
        .into_iter()
        .map(|(capture, pattern, cmds)| {
            let pattern = if fits { pattern } else { Pattern::empty() };
            Try::capturing(capture, pattern, cmds)
        })
        .collect();
    Match::new(tries, otherwise)
}

/// The command with the largest program.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Largest {
    /// The command's name, "expect", "match" or "interact"
    pub kind: &'static str,
    /// The line it starts on
    pub line: usize,
    /// The number of instructions in its program
    pub insts: u64,
}

/// What the script's matching commands need, against the limit.
#[derive(Debug)]
pub struct Budget {
    /// The most bytes the matcher may use, or None for no limit
    limit: Option<u64>,
    /// What the commands seen so far need
    sizing: MatchSizing,
    /// The command with the largest program so far
    largest: Option<Largest>,
    /// If the script has an interact, what the matchers of its room need,
    /// for what the person types and what the I/O object sends: the most
    /// any interact needs, as one room serves them all
    interact: Option<(MatchSizing, MatchSizing)>,
    /// Warnings about the patterns, one line each
    warnings: Vec<String>,
    /// The variables given to the script whose values are numbers, which
    /// constants worked out as it is parsed may use: each name, without
    /// its `$`, and its value
    constants: Vec<(String, crate::expr::Num)>,
}

impl Budget {
    /// Make an empty budget.
    ///
    /// # Arguments
    ///
    /// * `limit` - The most bytes the matcher may use, or None for no
    ///             limit
    ///
    /// # Returns
    ///
    /// The budget.
    pub fn new(limit: Option<u64>) -> Budget {
        Budget {
            limit,
            sizing: MatchSizing::default(),
            largest: None,
            interact: None,
            warnings: Vec::new(),
            constants: Vec::new(),
        }
    }

    /// Give the variables given to the script, for constants to use: a
    /// number, or text that is a decimal number, as `--var n=5` gives.
    ///
    /// # Arguments
    ///
    /// * `variables` - Each name, without its `$`, and its value
    pub fn set_constants(&mut self, variables: &[(&str, crate::value::Value)]) {
        use crate::expr::Num;
        use crate::value::Value;
        self.constants = variables
            .iter()
            .filter_map(|(name, value)| {
                let n = match value {
                    Value::Num(n) => *n,
                    Value::Number(x) => Num::f64(*x),
                    Value::Bytes(b) => {
                        let text = std::str::from_utf8(b).ok()?;
                        match text.parse::<i128>() {
                            Ok(i) => Num::int(i),
                            Err(_) => Num::float(text.parse::<f64>().ok()?),
                        }
                    }
                    _ => return None,
                };
                Some((name.to_string(), n))
            })
            .collect();
    }

    /// Give a variable's value, for a constant.
    ///
    /// # Arguments
    ///
    /// * `name` - The name, without its `$`
    ///
    /// # Returns
    ///
    /// The number, or None if no such variable with a number was given.
    pub fn constant(&self, name: &str) -> Option<crate::expr::Num> {
        self.constants
            .iter()
            .find(|(n, _)| n == name)
            .map(|(_, v)| *v)
    }

    /// Account for a command's patterns, and say whether the script still
    /// fits.
    ///
    /// # Arguments
    ///
    /// * `kind`  - The command's name, "expect" or "match"
    /// * `line`  - The line it starts on
    /// * `horns` - Its patterns
    ///
    /// # Returns
    ///
    /// True if the script so far fits the limit, so the command should be
    /// compiled.
    pub fn admit(
        &mut self,
        kind: &'static str,
        line: usize,
        horns: &[&Pattern],
    ) -> bool {
        let insts = Program::size(horns);
        self.sizing
            .combine(&MatchSizing::for_program(insts, horns.len() as u64));
        if self.largest.map_or(true, |largest| insts > largest.insts) {
            self.largest = Some(Largest { kind, line, insts });
        }

        self.fits()
    }

    /// Account for an interact's patterns, and say whether the script
    /// still fits. Its programs are counted with the others, and its two
    /// matchers, which it has as well as the script's, by the room the
    /// largest interact's need.
    ///
    /// # Arguments
    ///
    /// * `line`    - The line it starts on
    /// * `inputs`  - Its patterns on what the person types
    /// * `outputs` - Its patterns on what the I/O object sends
    ///
    /// # Returns
    ///
    /// True if the script so far fits the limit, so the interact's
    /// patterns should be compiled.
    pub fn admit_interact(
        &mut self,
        line: usize,
        inputs: &[&Pattern],
        outputs: &[&Pattern],
    ) -> bool {
        let side = |horns: &[&Pattern]| {
            MatchSizing::for_program(Program::size(horns), horns.len() as u64)
        };
        let (input, output) = (side(inputs), side(outputs));
        self.sizing.insts = self
            .sizing
            .insts
            .saturating_add(input.insts)
            .saturating_add(output.insts);
        for insts in [input.insts, output.insts] {
            if self.largest.map_or(true, |largest| insts > largest.insts) {
                self.largest = Some(Largest {
                    kind: "interact",
                    line,
                    insts,
                });
            }
        }
        match &mut self.interact {
            Some((i, o)) => {
                i.most(&input);
                o.most(&output);
            }
            None => self.interact = Some((input, output)),
        }

        self.fits()
    }

    /// Give the number of bytes the matcher needs: the script's, and the
    /// two of an interact's room, if it has one.
    ///
    /// # Returns
    ///
    /// The number of bytes.
    pub fn bytes(&self) -> u64 {
        let interact = self
            .interact
            .map_or(0, |(i, o)| i.room_bytes().saturating_add(o.room_bytes()));
        self.sizing.bytes().saturating_add(interact)
    }

    /// Say whether the script fits the limit.
    ///
    /// # Returns
    ///
    /// True if it fits.
    pub fn fits(&self) -> bool {
        self.limit.map_or(true, |limit| self.bytes() <= limit)
    }

    /// Give the warnings about the patterns.
    ///
    /// # Returns
    ///
    /// The warnings, one line each.
    pub fn warnings(&self) -> &[String] {
        &self.warnings
    }

    /// Describe the command with the largest program.
    ///
    /// # Returns
    ///
    /// A phrase such as "the largest command is the match at line 30,
    /// with 8200 instructions", or an empty string if there is no
    /// matching command.
    fn largest_phrase(&self) -> String {
        match self.largest {
            None => String::new(),
            Some(largest) => format!(
                "; the largest command is the {} at line {}, with {} \
                 instructions",
                largest.kind, largest.line, largest.insts
            ),
        }
    }

    /// Describe a script that needs more than the limit.
    ///
    /// # Returns
    ///
    /// The error message.
    pub fn over_message(&self) -> String {
        format!(
            "matching needs {} bytes, more than --max-match-memory {}{}",
            self.bytes(),
            self.limit.unwrap_or(u64::MAX),
            self.largest_phrase()
        )
    }

    /// Describe how much of the limit a script uses.
    ///
    /// # Returns
    ///
    /// The report.
    pub fn usage_message(&self) -> String {
        match self.limit {
            Some(limit) => format!(
                "matching uses {} bytes of --max-match-memory {}{}",
                self.bytes(),
                limit,
                self.largest_phrase()
            ),
            None => format!(
                "matching uses {} bytes, with no --max-match-memory \
                 limit{}",
                self.bytes(),
                self.largest_phrase()
            ),
        }
    }
}
