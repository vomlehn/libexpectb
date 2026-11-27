//! Compile patterns into Thompson programs for the matcher.
//!
//! The horns of one command, the patterns of its `try` clauses or the one
//! pattern of an `expect`, are compiled into a single program, each horn
//! with its own start and its own `Match` instruction. A program's size
//! can be worked out from the patterns by arithmetic alone, before
//! anything is compiled, so a script can be checked against its memory
//! limit without allocating.

use crate::pattern::{ByteAtom, Pattern};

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
    /// Go on at both instructions, preferring the first
    Split(u32, u32),
    /// Go on at the instruction
    Jmp(u32),
    /// The end of the horn with this index: a match
    Match(u32),
}

/// The compiled horns of one command.
#[derive(Clone, Debug, PartialEq)]
pub struct Program {
    /// The instructions of every horn, the first horn's first
    insts: Vec<Inst>,
    /// The index of each horn's first instruction, in horn order
    starts: Vec<u32>,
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
        let mut compiler = Compiler {
            insts: Vec::with_capacity(len as usize),
        };
        let mut starts = Vec::with_capacity(horns.len());

        for (index, horn) in horns.iter().enumerate() {
            starts.push(compiler.here());
            compiler.emit(horn);
            compiler.push(Inst::Match(index as u32));
        }
        debug_assert_eq!(compiler.insts.len() as u64, len);

        Program {
            insts: compiler.insts,
            starts,
        }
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
        Pattern::Literal(atoms) => atoms.len() as u64,
        Pattern::Any | Pattern::End => 1,
        // Filled in when the command runs, and compiled then
        Pattern::Name(_) => 0,
        Pattern::Concat(parts) => parts
            .iter()
            .fold(0u64, |total, part| total.saturating_add(size(part))),
        Pattern::Alt(parts) => parts.iter().fold(
            2u64.saturating_mul(parts.len().saturating_sub(1) as u64),
            |total, part| total.saturating_add(size(part)),
        ),
        Pattern::Group(sub) => size(sub),
        Pattern::Repeat { sub, min, max, .. } => {
            let sub = size(sub);
            let min = *min as u64;
            match max {
                // A split, the body and a jump back
                None if min == 0 => sub.saturating_add(2),
                // min copies, the last followed by a split back
                None => min.saturating_mul(sub).saturating_add(1),
                // min copies, then max - min copies each after a split
                Some(max) => min.saturating_mul(sub).saturating_add(
                    (*max as u64)
                        .saturating_sub(min)
                        .saturating_mul(sub.saturating_add(1)),
                ),
            }
        }
    }
}

/// The state of compiling one program.
struct Compiler {
    /// The instructions so far
    insts: Vec<Inst>,
}

impl Compiler {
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
    fn emit(&mut self, pattern: &Pattern) {
        match pattern {
            Pattern::Literal(atoms) => {
                for atom in atoms {
                    self.push(Inst::Byte(*atom));
                }
            }
            Pattern::Any => {
                self.push(Inst::Any);
            }
            Pattern::End => {
                self.push(Inst::End);
            }
            Pattern::Name(name) => {
                panic!("internal error: {} wasn't filled in", name)
            }
            Pattern::Concat(parts) => {
                for part in parts {
                    self.emit(part);
                }
            }
            Pattern::Alt(parts) => self.emit_alt(parts),
            Pattern::Group(sub) => self.emit(sub),
            Pattern::Repeat {
                sub,
                min,
                max,
                lazy,
            } => self.emit_repeat(sub, *min, *max, *lazy),
        }
    }

    /// Add the instructions for alternatives. Each but the last is
    /// preceded by a split to the next and followed by a jump to the end.
    ///
    /// # Arguments
    ///
    /// * `parts` - The alternatives, the earliest preferred
    fn emit_alt(&mut self, parts: &[Pattern]) {
        let mut jumps = Vec::with_capacity(parts.len());

        for (index, part) in parts.iter().enumerate() {
            if index + 1 == parts.len() {
                self.emit(part);
                break;
            }
            let split = self.push(Inst::Split(0, 0));
            self.emit(part);
            jumps.push(self.push(Inst::Jmp(0)));
            let next = self.here();
            self.insts[split as usize] = Inst::Split(split + 1, next);
        }

        let end = self.here();
        for jump in jumps {
            self.insts[jump as usize] = Inst::Jmp(end);
        }
    }

    /// Add the instructions for a repetition, copying the body.
    ///
    /// # Arguments
    ///
    /// * `sub`  - The pattern repeated
    /// * `min`  - The fewest repetitions
    /// * `max`  - The most repetitions, or None for no limit
    /// * `lazy` - True to prefer fewer repetitions
    fn emit_repeat(
        &mut self,
        sub: &Pattern,
        min: u32,
        max: Option<u32>,
        lazy: bool,
    ) {
        match max {
            None if min == 0 => {
                let split = self.push(Inst::Split(0, 0));
                self.emit(sub);
                self.push(Inst::Jmp(split));
                let out = self.here();
                self.patch_split(split, split + 1, out, lazy);
            }
            None => {
                for _ in 1..min {
                    self.emit(sub);
                }
                let last = self.here();
                self.emit(sub);
                let split = self.push(Inst::Split(0, 0));
                self.patch_split(split, last, split + 1, lazy);
            }
            Some(max) => {
                for _ in 0..min {
                    self.emit(sub);
                }
                let mut splits = Vec::with_capacity((max - min) as usize);
                for _ in min..max {
                    splits.push(self.push(Inst::Split(0, 0)));
                    self.emit(sub);
                }
                let out = self.here();
                for split in splits {
                    self.patch_split(split, split + 1, out, lazy);
                }
            }
        }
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
