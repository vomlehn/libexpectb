//! Compile patterns into Thompson programs for the matcher.
//!
//! The horns of one command, the patterns of its `try` clauses or the one
//! pattern of an `expect`, are compiled into a single program, each horn
//! with its own start and its own `Match` instruction. A program's size
//! can be worked out from the patterns by arithmetic alone, before
//! anything is compiled, so a script can be checked against its memory
//! limit without allocating.
//!
//! A pattern that uses names is compiled each time its command runs, into
//! a program whose room was made before the run, so that compiling it
//! allocates nothing when the names' values are no longer than the
//! resolver worked out.

use crate::pattern::{ByteAtom, Pattern};
use crate::resolve::Size;
use crate::value::{NameRef, Value};
use crate::ExpectbExecutorError;

/// Where a placeholder jump or split has no next placeholder in its chain
const CHAIN_END: u32 = u32::MAX;

/// One instruction of a program.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Inst {
    /// Consume a byte the atom matches
    Byte(ByteAtom),
    /// Consume any byte
    Any,
    /// Wait for the end of the input that has arrived: go on if a read
    /// ends here, and fail if another byte comes
    End,
    /// Go on only at the first byte the command looks at, for `^`
    Begin,
    /// Go on at both instructions, preferring the first
    Split(u32, u32),
    /// Go on at the instruction
    Jmp(u32),
    /// The end of the horn with this index: a match
    Match(u32),
}

/// The compiled horns of one command.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Program {
    /// The instructions of every horn, the first horn's first
    insts: Vec<Inst>,
    /// The index of each horn's first instruction, in horn order
    starts: Vec<u32>,
    /// For each horn, true if it is anchored with `^`, so it is only
    /// tried at the first byte, rather than searched for
    anchored: Vec<bool>,
}

impl Program {
    /// Work out how many instructions the horns would compile into.
    ///
    /// # Arguments
    ///
    /// * `horns` - The patterns, in order
    ///
    /// # Returns
    ///
    /// The number of instructions, saturating rather than overflowing.
    pub fn size(horns: &[&Pattern]) -> u64 {
        horns.iter().fold(0u64, |total, horn| {
            total.saturating_add(size(horn).saturating_add(1))
        })
    }

    /// Compile horns into a program.
    ///
    /// # Arguments
    ///
    /// * `horns` - The patterns, in order
    ///
    /// # Returns
    ///
    /// The program.
    ///
    /// # Panics
    ///
    /// Panics if the program would have 2^32 instructions or more; the
    /// parser's memory limit keeps programs far smaller.
    pub fn compile(horns: &[&Pattern]) -> Program {
        let len = Program::size(horns);
        assert!(len < u32::MAX as u64, "program too big to compile");
        let mut program = Program::with_capacity(len as usize, horns.len());
        program
            .compile_into(horns.len(), |i| horns[i], &[])
            .expect("internal error: a pattern with no names didn't compile");
        debug_assert_eq!(program.insts.len() as u64, len);
        program
    }

    /// Make an empty program with room for instructions and horns, to
    /// compile into while a script runs.
    ///
    /// # Arguments
    ///
    /// * `insts` - The room for instructions
    /// * `horns` - The room for horns
    ///
    /// # Returns
    ///
    /// The program, with no horns.
    pub fn with_capacity(insts: usize, horns: usize) -> Program {
        Program {
            insts: Vec::with_capacity(insts),
            starts: Vec::with_capacity(horns),
            anchored: Vec::with_capacity(horns),
        }
    }

    /// Make room for more instructions and horns than now.
    ///
    /// # Arguments
    ///
    /// * `insts` - The room for instructions wanted
    /// * `horns` - The room for horns wanted
    pub fn reserve(&mut self, insts: usize, horns: usize) {
        self.insts.reserve(insts.saturating_sub(self.insts.len()));
        self.starts.reserve(horns.saturating_sub(self.starts.len()));
        self.anchored
            .reserve(horns.saturating_sub(self.anchored.len()));
    }

    /// Compile horns into this program, in place of what it held, filling
    /// in the names they use with their values: bytes are matched
    /// exactly, and a pattern is compiled in place, with the names it uses
    /// filled in too. Nothing is allocated if the program has room.
    ///
    /// # Arguments
    ///
    /// * `count`  - The number of horns
    /// * `horn`   - Gives each horn's pattern, by index
    /// * `values` - The value of each slot, for the names
    ///
    /// # Errors
    ///
    /// Returns `NotBytes` if a name holds a value that is neither bytes
    /// nor a pattern.
    ///
    /// # Panics
    ///
    /// Panics if the program would have 2^32 instructions or more; the
    /// parser's memory limit keeps programs far smaller.
    pub fn compile_into<'p>(
        &mut self,
        count: usize,
        horn: impl Fn(usize) -> &'p Pattern,
        values: &[Value],
    ) -> Result<(), ExpectbExecutorError> {
        self.insts.clear();
        self.starts.clear();
        self.anchored.clear();
        let mut compiler = Compiler {
            insts: &mut self.insts,
            values,
        };
        for index in 0..count {
            self.starts.push(compiler.here());
            self.anchored.push(horn(index).anchored());
            compiler.emit(horn(index))?;
            compiler.push(Inst::Match(index as u32));
        }
        assert!(
            (self.insts.len() as u64) < u32::MAX as u64,
            "program too big to compile"
        );
        Ok(())
    }

    /// Give the instructions.
    ///
    /// # Returns
    ///
    /// The instructions of every horn.
    pub fn insts(&self) -> &[Inst] {
        &self.insts
    }

    /// Give the number of horns.
    ///
    /// # Returns
    ///
    /// How many patterns were compiled.
    pub fn horns(&self) -> usize {
        self.starts.len()
    }

    /// Say whether a horn is anchored with `^`.
    ///
    /// # Arguments
    ///
    /// * `horn` - The index of the horn
    ///
    /// # Returns
    ///
    /// True if it is only tried at the first byte.
    pub fn anchored(&self, horn: usize) -> bool {
        self.anchored[horn]
    }

    /// Give a horn's first instruction.
    ///
    /// # Arguments
    ///
    /// * `horn` - The index of the horn
    ///
    /// # Returns
    ///
    /// The index of its first instruction.
    pub fn start(&self, horn: usize) -> u32 {
        self.starts[horn]
    }

    /// Give the end of a horn's instructions.
    ///
    /// # Arguments
    ///
    /// * `horn` - The index of the horn
    ///
    /// # Returns
    ///
    /// The index just past its last instruction.
    pub fn end(&self, horn: usize) -> u32 {
        match self.starts.get(horn + 1) {
            Some(start) => *start,
            None => self.insts.len() as u32,
        }
    }
}

/// Work out how many instructions a pattern compiles into, not counting
/// the `Match` at the end of a horn.
///
/// # Arguments
///
/// * `pattern` - The pattern
///
/// # Returns
///
/// The number of instructions, saturating rather than overflowing.
fn size(pattern: &Pattern) -> u64 {
    match pattern {
        Pattern::Literal(atoms) | Pattern::Xtce(_, Some(atoms)) => {
            atoms.len() as u64
        }
        Pattern::Any | Pattern::End | Pattern::Start => 1,
        // Filled in when the command runs, and compiled then
        Pattern::Name(_) | Pattern::Xtce(_, None) => 0,
        Pattern::Concat(parts) => parts
            .iter()
            .fold(0u64, |total, part| total.saturating_add(size(part))),
        Pattern::Alt(parts) => parts.iter().fold(
            2u64.saturating_mul(parts.len().saturating_sub(1) as u64),
            |total, part| total.saturating_add(size(part)),
        ),
        Pattern::Group(sub) => size(sub),
        Pattern::Repeat { sub, min, max, .. } => {
            repeat_size(size(sub), *min, *max)
        }
    }
}

/// Work out the most instructions a pattern can compile into once the
/// names it uses are filled in, not counting the `Match` at the end of a
/// horn.
///
/// # Arguments
///
/// * `pattern`   - The pattern
/// * `name_size` - Gives the most instructions a name's value compiles
///                 into, or None if there is no limit
///
/// # Returns
///
/// The number of instructions, saturating rather than overflowing, or
/// None if a name's value has no limit.
pub fn size_bound(
    pattern: &Pattern,
    name_size: &dyn Fn(&NameRef) -> Option<Size>,
) -> Option<Size> {
    let sum = |parts: &[Pattern], start: u64| {
        parts.iter().try_fold(Size::bytes(start), |total, part| {
            Some(total.plus(size_bound(part, name_size)?))
        })
    };
    Some(match pattern {
        Pattern::Name(name) => name_size(name)?,
        // Replaced by its bytes when resolved, so unknown only if it
        // couldn't be; one whose size varies keeps a whole packet
        Pattern::Xtce(x, Some(_)) if x.varies => Size::bytes(x.most? as u64),
        Pattern::Xtce(_, Some(atoms)) => Size::bytes(atoms.len() as u64),
        Pattern::Xtce(_, None) => return None,
        Pattern::Concat(parts) => sum(parts, 0)?,
        Pattern::Alt(parts) => sum(
            parts,
            2u64.saturating_mul(parts.len().saturating_sub(1) as u64),
        )?,
        Pattern::Group(sub) => size_bound(sub, name_size)?,
        Pattern::Repeat { sub, min, max, .. } => {
            let sub = size_bound(sub, name_size)?;
            // The same arithmetic as repeat_size(), on each part
            let min = *min as u64;
            match max {
                None if min == 0 => sub.plus(Size::bytes(2)),
                None => sub.times(min).plus(Size::bytes(1)),
                Some(max) => sub.times(min).plus(
                    sub.plus(Size::bytes(1))
                        .times((*max as u64).saturating_sub(min)),
                ),
            }
        }
        other => Size::bytes(size(other)),
    })
}

/// Work out how many instructions a repetition compiles into.
///
/// # Arguments
///
/// * `sub` - The instructions of the pattern repeated
/// * `min` - The fewest repetitions
/// * `max` - The most repetitions, or None for no limit
///
/// # Returns
///
/// The number of instructions, saturating rather than overflowing.
fn repeat_size(sub: u64, min: u32, max: Option<u32>) -> u64 {
    let min = min as u64;
    match max {
        // A split, the body and a jump back
        None if min == 0 => sub.saturating_add(2),
        // min copies, the last followed by a split back
        None => min.saturating_mul(sub).saturating_add(1),
        // min copies, then max - min copies each after a split
        Some(max) => min.saturating_mul(sub).saturating_add(
            (max as u64)
                .saturating_sub(min)
                .saturating_mul(sub.saturating_add(1)),
        ),
    }
}

/// The state of compiling one program.
struct Compiler<'a> {
    /// The instructions so far
    insts: &'a mut Vec<Inst>,
    /// The value of each slot, for the names patterns use; empty for
    /// patterns that use none
    values: &'a [Value],
}

impl Compiler<'_> {
    /// Give the index the next instruction will have.
    ///
    /// # Returns
    ///
    /// The index.
    fn here(&self) -> u32 {
        self.insts.len() as u32
    }

    /// Add an instruction.
    ///
    /// # Arguments
    ///
    /// * `inst` - The instruction
    ///
    /// # Returns
    ///
    /// Its index.
    fn push(&mut self, inst: Inst) -> u32 {
        self.insts.push(inst);
        self.here() - 1
    }

    /// Fill in a placeholder split, preferring to match more unless the
    /// split is lazy.
    ///
    /// # Arguments
    ///
    /// * `at`    - The index of the placeholder to fill in
    /// * `more`  - Where to go to match more
    /// * `fewer` - Where to go to match less
    /// * `lazy`  - True to prefer matching less
    fn patch_split(&mut self, at: u32, more: u32, fewer: u32, lazy: bool) {
        self.insts[at as usize] = match lazy {
            false => Inst::Split(more, fewer),
            true => Inst::Split(fewer, more),
        };
    }

    /// Add the instructions for a pattern.
    ///
    /// # Arguments
    ///
    /// * `pattern` - The pattern
    ///
    /// # Errors
    ///
    /// Returns `NotBytes` if a name holds a value that is neither bytes
    /// nor a pattern.
    ///
    /// # Panics
    ///
    /// Panics if a name is used where no values were given.
    fn emit(&mut self, pattern: &Pattern) -> Result<(), ExpectbExecutorError> {
        match pattern {
            Pattern::Literal(atoms) | Pattern::Xtce(_, Some(atoms)) => {
                for atom in atoms {
                    self.push(Inst::Byte(*atom));
                }
            }
            Pattern::Any => {
                self.push(Inst::Any);
            }
            Pattern::Start => {
                self.push(Inst::Begin);
            }
            Pattern::End => {
                self.push(Inst::End);
            }
            Pattern::Name(name) => self.emit_name(name)?,
            Pattern::Xtce(x, None) => {
                panic!("internal error: {} wasn't resolved", x)
            }
            Pattern::Concat(parts) => {
                for part in parts {
                    self.emit(part)?;
                }
            }
            Pattern::Alt(parts) => self.emit_alt(parts)?,
            Pattern::Group(sub) => self.emit(sub)?,
            Pattern::Repeat {
                sub,
                min,
                max,
                lazy,
            } => self.emit_repeat(sub, *min, *max, *lazy)?,
        }
        Ok(())
    }

    /// Add the instructions for a name's value: its bytes, matched
    /// exactly, or the pattern it holds.
    ///
    /// # Arguments
    ///
    /// * `name` - The name
    ///
    /// # Errors
    ///
    /// Returns `NotBytes` if it holds a value that is neither.
    ///
    /// # Panics
    ///
    /// Panics if no values were given.
    fn emit_name(
        &mut self,
        name: &NameRef,
    ) -> Result<(), ExpectbExecutorError> {
        let values = self.values;
        match values.get(name.slot) {
            None => panic!("internal error: {} wasn't filled in", name),
            Some(Value::Bytes(bytes)) => {
                for byte in bytes {
                    self.push(Inst::Byte(ByteAtom::byte(*byte)));
                }
                Ok(())
            }
            Some(Value::Pattern(p)) => self.emit(p),
            // A typed number, or an array of them, matches its bytes, in
            // its type's byte order, as it is sent
            Some(Value::Num(n)) => {
                self.emit_nums(name, std::slice::from_ref(n))
            }
            Some(Value::Array(a)) => self.emit_nums(name, &a.data),
            Some(other) => Err(ExpectbExecutorError::NotBytes(
                name.to_string(),
                other.kind_word().to_string(),
            )),
        }
    }

    /// Add the instructions that match numbers' bytes exactly.
    ///
    /// # Arguments
    ///
    /// * `name` - The name that holds them, for errors
    /// * `nums` - The numbers
    ///
    /// # Errors
    ///
    /// Returns an error if a number's type has no byte order.
    fn emit_nums(
        &mut self,
        name: &NameRef,
        nums: &[crate::expr::Num],
    ) -> Result<(), ExpectbExecutorError> {
        let mut word = [0u8; 8];
        for n in nums {
            let size = n.encode(&mut word).map_err(|m| {
                ExpectbExecutorError::AtLine(
                    name.line,
                    format!("{} can't be matched: {}", name, m),
                )
            })?;
            for byte in &word[..size] {
                self.push(Inst::Byte(ByteAtom::byte(*byte)));
            }
        }
        Ok(())
    }

    /// Fill in a chain of placeholders, each of whose last operand is the
    /// index of the one before it, or CHAIN_END.
    ///
    /// # Arguments
    ///
    /// * `last` - The index of the last placeholder, or CHAIN_END
    /// * `fill` - Gives the instruction that replaces the placeholder at
    ///            an index
    fn patch_chain(&mut self, last: u32, fill: impl Fn(u32) -> Inst) {
        let mut at = last;
        while at != CHAIN_END {
            let before = match self.insts[at as usize] {
                Inst::Jmp(before) | Inst::Split(_, before) => before,
                _ => panic!("internal error: a placeholder was lost"),
            };
            self.insts[at as usize] = fill(at);
            at = before;
        }
    }

    /// Add the instructions for alternatives. Each but the last is
    /// preceded by a split to the next and followed by a jump to the end.
    ///
    /// # Arguments
    ///
    /// * `parts` - The alternatives, the earliest preferred
    ///
    /// # Errors
    ///
    /// As emit().
    fn emit_alt(
        &mut self,
        parts: &[Pattern],
    ) -> Result<(), ExpectbExecutorError> {
        // The jumps to the end are chained through their operands until
        // the end is known
        let mut jumps = CHAIN_END;

        for (index, part) in parts.iter().enumerate() {
            if index + 1 == parts.len() {
                self.emit(part)?;
                break;
            }
            let split = self.push(Inst::Split(0, 0));
            self.emit(part)?;
            jumps = self.push(Inst::Jmp(jumps));
            let next = self.here();
            self.insts[split as usize] = Inst::Split(split + 1, next);
        }

        let end = self.here();
        self.patch_chain(jumps, |_| Inst::Jmp(end));
        Ok(())
    }

    /// Add the instructions for a repetition, copying the body.
    ///
    /// # Arguments
    ///
    /// * `sub`  - The pattern repeated
    /// * `min`  - The fewest repetitions
    /// * `max`  - The most repetitions, or None for no limit
    /// * `lazy` - True to prefer fewer repetitions
    ///
    /// # Errors
    ///
    /// As emit().
    fn emit_repeat(
        &mut self,
        sub: &Pattern,
        min: u32,
        max: Option<u32>,
        lazy: bool,
    ) -> Result<(), ExpectbExecutorError> {
        match max {
            None if min == 0 => {
                let split = self.push(Inst::Split(0, 0));
                self.emit(sub)?;
                self.push(Inst::Jmp(split));
                let out = self.here();
                self.patch_split(split, split + 1, out, lazy);
            }
            None => {
                for _ in 1..min {
                    self.emit(sub)?;
                }
                let last = self.here();
                self.emit(sub)?;
                let split = self.push(Inst::Split(0, 0));
                self.patch_split(split, last, split + 1, lazy);
            }
            Some(max) => {
                for _ in 0..min {
                    self.emit(sub)?;
                }
                // The splits out are chained through their operands until
                // the way out is known
                let mut splits = CHAIN_END;
                for _ in min..max {
                    splits = self.push(Inst::Split(0, splits));
                    self.emit(sub)?;
                }
                let out = self.here();
                self.patch_chain(splits, |split| match lazy {
                    false => Inst::Split(split + 1, out),
                    true => Inst::Split(out, split + 1),
                });
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::{Inst, Program};
    use crate::pattern::{ByteAtom, Pattern};

    /// Make a repetition of a pattern.
    ///
    /// # Arguments
    ///
    /// * `sub`  - The pattern repeated
    /// * `min`  - The fewest repetitions
    /// * `max`  - The most repetitions, or None for no limit
    /// * `lazy` - True for a lazy repetition
    ///
    /// # Returns
    ///
    /// The repetition.
    fn repeat(sub: Pattern, min: u32, max: Option<u32>, lazy: bool) -> Pattern {
        Pattern::Repeat {
            sub: Box::new(sub),
            min,
            max,
            lazy,
        }
    }

    #[test]
    fn test_compile_star() {
        let p = Program::compile(&[&repeat(Pattern::Any, 0, None, false)]);
        assert_eq!(
            p.insts(),
            &[Inst::Split(1, 3), Inst::Any, Inst::Jmp(0), Inst::Match(0)]
        );
        let p = Program::compile(&[&repeat(Pattern::Any, 0, None, true)]);
        assert_eq!(p.insts()[0], Inst::Split(3, 1));
    }

    #[test]
    fn test_compile_alt() {
        let a = Pattern::bytes(b"a");
        let p = Program::compile(&[&Pattern::Alt(vec![
            a.clone(),
            Pattern::Any,
            a,
        ])]);
        let byte = Inst::Byte(ByteAtom::byte(b'a'));
        assert_eq!(
            p.insts(),
            &[
                Inst::Split(1, 3),
                byte,
                Inst::Jmp(7),
                Inst::Split(4, 6),
                Inst::Any,
                Inst::Jmp(7),
                byte,
                Inst::Match(0),
            ]
        );
    }

    #[test]
    fn test_sizes_match_compiled() {
        let a = Pattern::bytes(b"ab");
        let patterns = [
            Pattern::empty(),
            a.clone(),
            repeat(a.clone(), 0, None, false),
            repeat(a.clone(), 1, None, false),
            repeat(a.clone(), 3, None, true),
            repeat(a.clone(), 0, Some(1), false),
            repeat(a.clone(), 2, Some(5), false),
            repeat(a.clone(), 0, Some(0), false),
            Pattern::Alt(vec![a.clone(), Pattern::Any, Pattern::empty()]),
            repeat(
                Pattern::Group(Box::new(Pattern::Alt(vec![
                    repeat(a.clone(), 1, Some(2), true),
                    Pattern::Any,
                ]))),
                2,
                Some(4),
                false,
            ),
        ];
        for pattern in &patterns {
            let p = Program::compile(&[pattern]);
            assert_eq!(
                p.insts().len() as u64,
                Program::size(&[pattern]),
                "{}",
                pattern
            );
        }
        let all: Vec<&Pattern> = patterns.iter().collect();
        let p = Program::compile(&all);
        assert_eq!(p.horns(), patterns.len());
        assert_eq!(p.insts().len() as u64, Program::size(&all));
        assert_eq!(p.end(p.horns() - 1) as usize, p.insts().len());
    }

    #[test]
    fn test_size_saturates() {
        let huge = repeat(
            repeat(Pattern::Any, u32::MAX, Some(u32::MAX), false),
            u32::MAX,
            Some(u32::MAX),
            false,
        );
        assert_eq!(Program::size(&[&repeat(huge, 9, None, false)]), u64::MAX);
    }
}
