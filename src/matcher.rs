//! The streaming matcher: a Pike VM that runs a command's program over
//! input bytes as they arrive.
//!
//! Each horn runs leftmost-first: its threads are kept in priority order,
//! and when one reaches the horn's `Match`, its match is recorded and the
//! horn's lower-priority threads are dropped. A command is decided when no
//! thread is left in any horn. The winner is the horn with the longest
//! recorded match, the first on a tie, and every byte that some thread
//! advanced over is consumed.
//!
//! All the memory the matcher uses is allocated by `Matcher::new`, sized
//! from the largest program of the script, so nothing is allocated while
//! the script runs.

use crate::nfa::{Inst, Program};
use std::mem::size_of;

/// How many of the bytes looked at are kept for error messages
pub const TAIL_SIZE: usize = 256;

/// What the matcher needs for a script, from which its memory is sized.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct MatchSizing {
    /// The instructions of every command's program, added together
    pub insts: u64,
    /// The instructions of the largest program
    pub max_insts: u64,
    /// The horns of the command with the most
    pub max_horns: u64,
}

impl MatchSizing {
    /// Give the sizing for one command's program.
    ///
    /// # Arguments
    ///
    /// * `insts` - The number of instructions in the program
    /// * `horns` - The number of horns
    ///
    /// # Returns
    ///
    /// The sizing.
    pub fn for_program(insts: u64, horns: u64) -> MatchSizing {
        MatchSizing {
            insts,
            max_insts: insts,
            max_horns: horns,
        }
    }

    /// Add another command's needs to these.
    ///
    /// # Arguments
    ///
    /// * `other` - The other command's sizing
    pub fn combine(&mut self, other: &MatchSizing) {
        self.insts = self.insts.saturating_add(other.insts);
        self.max_insts = self.max_insts.max(other.max_insts);
        self.max_horns = self.max_horns.max(other.max_horns);
    }

    /// Take, for each measure, the larger of these and another's, for a
    /// matcher that runs either's program at a time.
    ///
    /// # Arguments
    ///
    /// * `other` - The other sizing
    pub fn most(&mut self, other: &MatchSizing) {
        self.insts = self.insts.max(other.insts);
        self.max_insts = self.max_insts.max(other.max_insts);
        self.max_horns = self.max_horns.max(other.max_horns);
    }

    /// Work out how many bytes the matcher needs: the programs, the
    /// thread lists and closure stack for the largest program, the record
    /// of each horn's match and the tail of bytes looked at.
    ///
    /// # Returns
    ///
    /// The number of bytes, saturating rather than overflowing.
    pub fn bytes(&self) -> u64 {
        self.insts
            .saturating_mul(size_of::<Inst>() as u64)
            .saturating_add(self.room_bytes())
    }

    /// Work out how many bytes a matcher needs besides the programs: the
    /// thread lists and closure stack for the largest program, the record
    /// of each horn's match and the tail of bytes looked at.
    ///
    /// # Returns
    ///
    /// The number of bytes, saturating rather than overflowing.
    pub fn room_bytes(&self) -> u64 {
        let threads = self
            .max_insts
            .saturating_mul(THREAD_BYTES_PER_INST)
            .saturating_add(size_of::<u32>() as u64);
        let horns = self
            .max_horns
            .saturating_mul(size_of::<Option<(u64, u64)>>() as u64);
        threads
            .saturating_add(horns)
            .saturating_add(TAIL_SIZE as u64)
    }
}

/// The bytes of thread storage for each instruction of the largest
/// program: two sparse sets of two u32 arrays and a u64 array of where
/// each thread's match started, and a closure stack with room for two
/// entries per instruction (plus one, counted separately)
const THREAD_BYTES_PER_INST: u64 = 2 * 2 * size_of::<u32>() as u64
    + 2 * size_of::<u64>() as u64
    + 2 * size_of::<u32>() as u64;

/// A set of threads, each an instruction index and where its match
/// started, that remembers the order they were added in, with
/// constant-time insertion, membership and clearing.
struct SparseSet {
    /// The members' instructions, in the order they were added
    dense: Vec<u32>,
    /// Where each member's match started, by its index in dense: the
    /// number of bytes the command had consumed then
    starts: Vec<u64>,
    /// For each instruction, its index in dense if it is a member
    sparse: Vec<u32>,
    /// The number of members
    len: usize,
}

impl SparseSet {
    /// Make an empty set.
    ///
    /// # Arguments
    ///
    /// * `capacity` - The number of instructions it must have room for
    ///
    /// # Returns
    ///
    /// The set.
    fn new(capacity: usize) -> SparseSet {
        SparseSet {
            dense: vec![0; capacity],
            starts: vec![0; capacity],
            sparse: vec![0; capacity],
            len: 0,
        }
    }

    /// Say whether an instruction is a member.
    ///
    /// # Arguments
    ///
    /// * `pc` - The instruction's index
    ///
    /// # Returns
    ///
    /// True if it is a member.
    fn contains(&self, pc: u32) -> bool {
        let index = self.sparse[pc as usize] as usize;
        index < self.len && self.dense[index] == pc
    }

    /// Add an instruction that isn't a member.
    ///
    /// # Arguments
    ///
    /// * `pc`    - The instruction's index
    /// * `start` - Where its thread's match started
    fn insert(&mut self, pc: u32, start: u64) {
        self.dense[self.len] = pc;
        self.starts[self.len] = start;
        self.sparse[pc as usize] = self.len as u32;
        self.len += 1;
    }

    /// Remove every member.
    fn clear(&mut self) {
        self.len = 0;
    }
}

/// The result of a decided or cut-short command.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Outcome {
    /// The horn that won, or None if no horn matched
    pub winner: Option<usize>,
    /// True if the command was cut short, by a timeout, the end of the
    /// input or the maximum number of reads, before it was decided
    pub cut_short: bool,
}

/// The state of matching one command's program.
pub struct Matcher {
    /// The threads waiting for the next byte, in priority order
    clist: SparseSet,
    /// The threads being built from the next byte
    nlist: SparseSet,
    /// The stack used while following splits and jumps
    stack: Vec<u32>,
    /// For each horn, where the match it recorded starts and ends, in
    /// bytes from the start of the command
    best: Vec<Option<(u64, u64)>>,
    /// The number of bytes consumed so far
    consumed: u64,
    /// True once no thread is left
    decided: bool,
    /// The last bytes looked at, as a ring
    tail: [u8; TAIL_SIZE],
    /// The number of bytes looked at, which may be more than TAIL_SIZE
    looked_at: u64,
}

impl Matcher {
    /// Make a matcher with room for any program of a script.
    ///
    /// # Arguments
    ///
    /// * `sizing` - What the script needs
    ///
    /// # Returns
    ///
    /// The matcher, with all its memory allocated.
    pub fn new(sizing: &MatchSizing) -> Matcher {
        let insts = sizing.max_insts as usize;
        Matcher {
            clist: SparseSet::new(insts),
            nlist: SparseSet::new(insts),
            stack: Vec::with_capacity(2 * insts + 1),
            best: vec![None; sizing.max_horns as usize],
            consumed: 0,
            decided: true,
            tail: [0; TAIL_SIZE],
            looked_at: 0,
        }
    }

    /// Make room for a program bigger than the matcher was sized for, as
    /// one compiled while the script runs from a pattern that uses names.
    ///
    /// # Arguments
    ///
    /// * `prog` - The program
    pub fn make_room(&mut self, prog: &Program) {
        self.reserve(prog.insts().len(), prog.horns());
    }

    /// Make room for programs of up to this size, before a run, so that
    /// matching one compiled while it runs allocates nothing.
    ///
    /// # Arguments
    ///
    /// * `insts` - The most instructions
    /// * `horns` - The most horns
    pub fn reserve(&mut self, insts: usize, horns: usize) {
        if insts > self.clist.dense.len() || horns > self.best.len() {
            let sizing = MatchSizing::for_program(
                insts.max(self.clist.dense.len()) as u64,
                horns.max(self.best.len()) as u64,
            );
            *self = Matcher::new(&sizing);
        }
    }

    /// Start matching a program, before any input has been looked at. An
    /// empty pattern is decided at once.
    ///
    /// # Arguments
    ///
    /// * `prog` - The program
    ///
    /// # Panics
    ///
    /// Panics if the program is bigger than the matcher was sized for.
    pub fn start(&mut self, prog: &Program) {
        assert!(
            prog.insts().len() <= self.clist.dense.len()
                && prog.horns() <= self.best.len(),
            "program is bigger than the matcher was sized for"
        );
        self.clist.clear();
        self.best[..prog.horns()].fill(None);
        self.consumed = 0;
        self.looked_at = 0;
        for horn in 0..prog.horns() {
            Self::closure(
                &mut self.clist,
                &mut self.stack,
                prog,
                prog.start(horn),
                0,
                0,
            );
        }
        self.settle(prog);
    }

    /// Give the matcher the next input byte. As in expect(1), a pattern
    /// is searched for in what comes, so a new thread of each horn that
    /// isn't anchored with `^`, and hasn't matched yet, starts after each
    /// byte, behind the horn's others: a match that starts earlier wins.
    ///
    /// # Arguments
    ///
    /// * `prog`    - The program given to start()
    /// * `byte`    - The byte
    /// * `anycase` - True for a letter to match the pattern in either
    ///               case, as config anycase and the anycase option ask
    ///
    /// # Returns
    ///
    /// True if the byte is consumed: some thread advanced over it, or a
    /// horn is still searching, so it is skipped; false if every thread
    /// failed on it, which leaves it for the next command and decides
    /// this one.
    pub fn step(&mut self, prog: &Program, byte: u8, anycase: bool) -> bool {
        if self.decided {
            return false;
        }

        self.tail[(self.looked_at % TAIL_SIZE as u64) as usize] = byte;
        self.looked_at += 1;

        let next = self.consumed + 1;
        self.nlist.clear();
        // The list is in horn order, so each horn's threads are together
        let mut index = 0;
        for horn in 0..prog.horns() {
            let end = prog.end(horn);
            while index < self.clist.len && self.clist.dense[index] < end {
                let pc = self.clist.dense[index];
                let start = self.clist.starts[index];
                index += 1;
                let advances = match prog.insts()[pc as usize] {
                    // With anycase, a letter matches in either case
                    Inst::Byte(atom) => {
                        atom.matches(byte)
                            || (anycase
                                && byte.is_ascii_alphabetic()
                                && atom.matches(byte ^ 0x20))
                    }
                    Inst::Any => true,
                    _ => false,
                };
                if advances {
                    Self::closure(
                        &mut self.nlist,
                        &mut self.stack,
                        prog,
                        pc + 1,
                        start,
                        next,
                    );
                }
            }
            if !prog.anchored(horn) && self.best[horn].is_none() {
                Self::closure(
                    &mut self.nlist,
                    &mut self.stack,
                    prog,
                    prog.start(horn),
                    next,
                    next,
                );
            }
        }

        std::mem::swap(&mut self.clist, &mut self.nlist);
        let consumed = self.clist.len > 0;
        if consumed {
            self.consumed += 1;
        }
        self.settle(prog);
        consumed
    }

    /// Tell the matcher that the input that has arrived has all been looked
    /// at, as at the end of a read: the threads waiting at `$` go on, and
    /// any that then reach the end of their horn record a match. A thread
    /// that goes past `$` and then wants a byte fails, since `$` means no
    /// byte has come after it.
    ///
    /// # Arguments
    ///
    /// * `prog` - The program given to start()
    pub fn end_of_input(&mut self, prog: &Program) {
        if self.decided {
            return;
        }

        self.nlist.clear();
        for index in 0..self.clist.len {
            let pc = self.clist.dense[index];
            let start = self.clist.starts[index];
            match prog.insts()[pc as usize] {
                Inst::End => Self::closure_after_end(
                    &mut self.nlist,
                    &mut self.stack,
                    prog,
                    pc + 1,
                    start,
                    self.consumed,
                ),
                _ => {
                    if !self.nlist.contains(pc) {
                        self.nlist.insert(pc, start);
                    }
                }
            }
        }

        std::mem::swap(&mut self.clist, &mut self.nlist);
        self.settle(prog);
    }

    /// Say whether the command is decided, with no thread left.
    ///
    /// # Returns
    ///
    /// True if it is decided.
    pub fn is_decided(&self) -> bool {
        self.decided
    }

    /// Say whether any horn has recorded a match, so that the command can
    /// decide at the end of a read.
    ///
    /// # Arguments
    ///
    /// * `prog` - The program given to start()
    ///
    /// # Returns
    ///
    /// True if some horn has a match.
    pub fn has_match(&self, prog: &Program) -> bool {
        self.best[..prog.horns()].iter().any(|best| best.is_some())
    }

    /// Give where the match a horn recorded ends.
    ///
    /// # Arguments
    ///
    /// * `horn` - The horn
    ///
    /// # Returns
    ///
    /// The number of bytes from the start of the command to the end of
    /// the match, or None if the horn recorded none.
    pub fn match_len(&self, horn: usize) -> Option<u64> {
        self.best[horn].map(|(_, end)| end)
    }

    /// Give where the match a horn recorded starts.
    ///
    /// # Arguments
    ///
    /// * `horn` - The horn
    ///
    /// # Returns
    ///
    /// The number of bytes from the start of the command to the start of
    /// the match, or None if the horn recorded none.
    pub fn match_start(&self, horn: usize) -> Option<u64> {
        self.best[horn].map(|(start, _)| start)
    }

    /// Give the result of the command, once it is decided or cut short.
    ///
    /// # Arguments
    ///
    /// * `prog`      - The program given to start()
    /// * `cut_short` - True if it was cut short
    ///
    /// # Returns
    ///
    /// The winning horn, if any: the first, in the order written, that
    /// recorded a match, as in expect(1).
    pub fn outcome(&self, prog: &Program, cut_short: bool) -> Outcome {
        Outcome {
            winner: self.best[..prog.horns()]
                .iter()
                .position(|best| best.is_some()),
            cut_short: cut_short && !self.decided,
        }
    }

    /// Give the last bytes looked at, for an error message: at most
    /// TAIL_SIZE of them, including a byte on which every thread failed.
    ///
    /// # Returns
    ///
    /// The bytes, oldest first.
    pub fn looked_at(&self) -> Vec<u8> {
        let ring = TAIL_SIZE as u64;
        let start = self.looked_at.saturating_sub(ring);
        (start..self.looked_at)
            .map(|n| self.tail[(n % ring) as usize])
            .collect()
    }

    /// Give where the earliest match any thread is still working on
    /// starts, so that the bytes before it can no longer be part of a
    /// match, as an interact sends on what is typed once nothing can
    /// still match it.
    ///
    /// # Returns
    ///
    /// The number of bytes from the start of the command to where it
    /// starts; the bytes consumed, if no thread is working on one.
    pub fn earliest_start(&self) -> u64 {
        self.clist.starts[..self.clist.len]
            .iter()
            .copied()
            .min()
            .unwrap_or(self.consumed)
    }

    /// Give the number of bytes consumed so far.
    ///
    /// # Returns
    ///
    /// The number of bytes.
    pub fn consumed(&self) -> u64 {
        self.consumed
    }

    /// Add the threads reached from an instruction by following splits
    /// and jumps, depth first so that they are in priority order. `^`
    /// goes on only at the first byte.
    ///
    /// # Arguments
    ///
    /// * `list`  - The list to add to
    /// * `stack` - Room for the instructions still to follow
    /// * `prog`  - The program
    /// * `pc`    - The instruction to start from
    /// * `start` - Where the threads' match started
    /// * `at`    - The bytes consumed so far, where the threads are
    fn closure(
        list: &mut SparseSet,
        stack: &mut Vec<u32>,
        prog: &Program,
        pc: u32,
        start: u64,
        at: u64,
    ) {
        stack.push(pc);
        while let Some(pc) = stack.pop() {
            if list.contains(pc) {
                continue;
            }
            list.insert(pc, start);
            match prog.insts()[pc as usize] {
                Inst::Jmp(to) => stack.push(to),
                Inst::Split(first, second) => {
                    stack.push(second);
                    stack.push(first);
                }
                Inst::Begin if at == 0 => stack.push(pc + 1),
                _ => {}
            }
            debug_assert!(stack.len() <= stack.capacity());
        }
    }

    /// Add the threads reached from an instruction just after `$`, as
    /// closure() does, but leave out those that want a byte: no byte has
    /// come after `$`, so they can never match.
    ///
    /// # Arguments
    ///
    /// * `list`  - The list to add to
    /// * `stack` - Room for the instructions still to follow
    /// * `prog`  - The program
    /// * `pc`    - The instruction to start from
    /// * `start` - Where the threads' match started
    /// * `at`    - The bytes consumed so far, where the threads are
    fn closure_after_end(
        list: &mut SparseSet,
        stack: &mut Vec<u32>,
        prog: &Program,
        pc: u32,
        start: u64,
        at: u64,
    ) {
        stack.push(pc);
        while let Some(pc) = stack.pop() {
            if list.contains(pc) {
                continue;
            }
            match prog.insts()[pc as usize] {
                Inst::Byte(_) | Inst::Any => continue,
                Inst::Jmp(to) => stack.push(to),
                Inst::Split(first, second) => {
                    stack.push(second);
                    stack.push(first);
                }
                Inst::Begin if at == 0 => stack.push(pc + 1),
                _ => {}
            }
            list.insert(pc, start);
        }
    }

    /// Record the matches in the current list and drop the threads that
    /// come after a match in its horn, which have lower priority. Then see
    /// whether any thread is left that can consume a byte.
    ///
    /// The list is in horn order, because each horn's threads only lead
    /// to threads of the same horn.
    ///
    /// # Arguments
    ///
    /// * `prog` - The program
    fn settle(&mut self, prog: &Program) {
        let list = &mut self.clist;
        let mut kept = 0;
        let mut cut_until: Option<u32> = None;
        let mut live = false;

        for index in 0..list.len {
            let pc = list.dense[index];
            if let Some(end) = cut_until {
                if pc < end {
                    continue;
                }
                cut_until = None;
            }
            let start = list.starts[index];
            list.dense[kept] = pc;
            list.starts[kept] = start;
            list.sparse[pc as usize] = kept as u32;
            kept += 1;
            match prog.insts()[pc as usize] {
                Inst::Match(horn) => {
                    self.best[horn as usize] = Some((start, self.consumed));
                    cut_until = Some(prog.end(horn as usize));
                }
                Inst::Byte(_) | Inst::Any | Inst::End => live = true,
                _ => {}
            }
        }

        list.len = kept;
        self.decided = !live;
    }
}

#[cfg(test)]
mod tests {
    use super::{MatchSizing, Matcher, Outcome};
    use crate::nfa::Program;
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

    /// Run horns over input until decided or the input runs out, each
    /// anchored with `^`, as these tests of the matching machinery want.
    ///
    /// # Arguments
    ///
    /// * `horns` - The patterns
    /// * `input` - The input bytes
    ///
    /// # Returns
    ///
    /// The outcome, cut short if the input ran out first, and the number
    /// of bytes consumed.
    fn run(horns: &[&Pattern], input: &[u8]) -> (Outcome, u64) {
        let anchored: Vec<Pattern> = horns
            .iter()
            .map(|p| Pattern::Concat(vec![Pattern::Start, (*p).clone()]))
            .collect();
        let refs: Vec<&Pattern> = anchored.iter().collect();
        let (outcome, consumed, _) = search(&refs, input);
        (outcome, consumed)
    }

    /// Run horns over input until decided or the input runs out, as they
    /// are: searched for, unless anchored.
    ///
    /// # Arguments
    ///
    /// * `horns` - The patterns
    /// * `input` - The input bytes
    ///
    /// # Returns
    ///
    /// The outcome, cut short if the input ran out first, the number of
    /// bytes consumed, and where the winner's match starts and ends.
    fn search(
        horns: &[&Pattern],
        input: &[u8],
    ) -> (Outcome, u64, Option<(u64, u64)>) {
        let prog = Program::compile(horns);
        let sizing = MatchSizing::for_program(
            prog.insts().len() as u64,
            prog.horns() as u64,
        );
        let mut matcher = Matcher::new(&sizing);
        let stack_capacity = matcher.stack.capacity();
        matcher.start(&prog);
        for byte in input {
            if matcher.is_decided() || !matcher.step(&prog, *byte, false) {
                break;
            }
        }
        assert_eq!(matcher.stack.capacity(), stack_capacity);
        let outcome = matcher.outcome(&prog, true);
        let span = outcome.winner.and_then(|horn| {
            Some((matcher.match_start(horn)?, matcher.match_len(horn)?))
        });
        (outcome, matcher.consumed(), span)
    }

    #[test]
    fn test_search() {
        // A pattern is found anywhere, and the match starts where it does
        let p = Pattern::bytes(b"Hi");
        let (outcome, consumed, span) = search(&[&p], b"xxHiyy");
        assert_eq!((outcome.winner, span), (Some(0), Some((2, 4))));
        assert_eq!(consumed, 4);
        // Not finding it consumes everything, waiting for more
        let (outcome, consumed, _) = search(&[&p], b"xHxH");
        assert_eq!(
            (outcome.winner, outcome.cut_short, consumed),
            (None, true, 4)
        );
        // The leftmost match wins within a horn
        let ab =
            Pattern::Alt(vec![Pattern::bytes(b"abc"), Pattern::bytes(b"b")]);
        let (_, _, span) = search(&[&ab], b"xabc");
        assert_eq!(span, Some((1, 4)));
        // ^ anchors a horn at the first byte, so it can fail at once
        let anchored = Pattern::Concat(vec![Pattern::Start, p.clone()]);
        let (outcome, consumed, _) = search(&[&anchored], b"xHi");
        assert_eq!((outcome, consumed), (decided(None), 0));
        // ^ after the start never matches
        let late = Pattern::Concat(vec![Pattern::bytes(b"x"), Pattern::Start]);
        let (outcome, _, _) = search(&[&late], b"xx");
        assert_eq!(outcome.winner, None);
    }

    /// Make the outcome of a decided command.
    ///
    /// # Arguments
    ///
    /// * `winner` - The winning horn, if any
    ///
    /// # Returns
    ///
    /// The outcome.
    fn decided(winner: Option<usize>) -> Outcome {
        Outcome {
            winner,
            cut_short: false,
        }
    }

    #[test]
    fn test_literal() {
        let p = Pattern::bytes(b"Hi");
        assert_eq!(run(&[&p], b"Hix"), (decided(Some(0)), 2));
        assert_eq!(run(&[&p], b"Hx"), (decided(None), 1));
        let (outcome, consumed) = run(&[&p], b"H");
        assert_eq!(
            (outcome.winner, outcome.cut_short, consumed),
            (None, true, 1)
        );
    }

    #[test]
    fn test_empty_is_decided_at_once() {
        assert_eq!(run(&[&Pattern::empty()], b"x"), (decided(Some(0)), 0));
    }

    #[test]
    fn test_first_horn_with_a_match_wins() {
        // The matcher looks at every byte some thread can use; the first
        // horn with a match wins, however long another's is. Giving back
        // the bytes after the winner's match is Expectb's, in decide()
        let short = Pattern::bytes(&[1]);
        let long = Pattern::bytes(&[1, 2, 3]);
        assert_eq!(run(&[&short, &long], &[1, 2, 5]), (decided(Some(0)), 2));
        assert_eq!(run(&[&short, &long], &[1, 2, 3]), (decided(Some(0)), 3));
        assert_eq!(run(&[&long, &short], &[1, 2, 3]), (decided(Some(0)), 3));
        assert_eq!(run(&[&short, &short], &[1]), (decided(Some(0)), 1));
    }

    #[test]
    fn test_greedy_optional_overreaches() {
        // "ab" ( "cd" )? given abcx: matches ab but consumes the c too
        let p = Pattern::concat(vec![
            Pattern::bytes(b"ab"),
            repeat(Pattern::bytes(b"cd"), 0, Some(1), false),
        ]);
        assert_eq!(run(&[&p], b"abcx"), (decided(Some(0)), 3));
        assert_eq!(run(&[&p], b"abcdx"), (decided(Some(0)), 4));
    }

    #[test]
    fn test_lazy_scan_to_crlf() {
        let p = Pattern::concat(vec![
            repeat(Pattern::Any, 0, None, true),
            Pattern::bytes(b"\r\n"),
        ]);
        assert_eq!(run(&[&p], b"xy\r\nmore\r\n"), (decided(Some(0)), 4));
    }

    #[test]
    fn test_greedy_scan_is_cut_short() {
        let p = Pattern::concat(vec![
            repeat(Pattern::Any, 0, None, false),
            Pattern::bytes(b"\r\n"),
        ]);
        let (outcome, consumed) = run(&[&p], b"xy\r\nmore\r\nz");
        assert_eq!(outcome.winner, Some(0));
        assert!(outcome.cut_short);
        assert_eq!(consumed, 11);
    }

    #[test]
    fn test_plus_and_counted() {
        let digit =
            Pattern::Literal(vec![ByteAtom::Range { lo: b'0', hi: b'9' }]);
        let p = Pattern::concat(vec![
            Pattern::bytes(b"ERR"),
            repeat(digit.clone(), 1, None, false),
        ]);
        assert_eq!(run(&[&p], b"ERR42;"), (decided(Some(0)), 5));
        assert_eq!(run(&[&p], b"ERR;"), (decided(None), 3));
        let p = repeat(digit.clone(), 2, Some(3), false);
        assert_eq!(run(&[&p], b"1;"), (decided(None), 1));
        assert_eq!(run(&[&p], b"12;"), (decided(Some(0)), 2));
        assert_eq!(run(&[&p], b"12345"), (decided(Some(0)), 3));
        let p = repeat(digit, 2, Some(3), true);
        assert_eq!(run(&[&p], b"12345"), (decided(Some(0)), 2));
    }

    #[test]
    fn test_alternation_priority() {
        // Within a horn the earlier alternative wins, even if shorter
        let p = Pattern::Alt(vec![Pattern::bytes(b"a"), Pattern::bytes(b"ab")]);
        assert_eq!(run(&[&p], b"abc"), (decided(Some(0)), 1));
        // Across horns the first with a match wins
        let a = Pattern::bytes(b"a");
        let ab = Pattern::bytes(b"ab");
        assert_eq!(run(&[&a, &ab], b"abc"), (decided(Some(0)), 2));
        assert_eq!(run(&[&ab, &a], b"abc"), (decided(Some(0)), 2));
    }

    #[test]
    fn test_masks() {
        let p = Pattern::Literal(vec![
            ByteAtom::Mask {
                value: 0xa0,
                mask: 0xf0,
            },
            ByteAtom::Mask {
                value: 0x80,
                mask: 0x80,
            },
        ]);
        assert_eq!(run(&[&p], &[0xa7, 0xff]), (decided(Some(0)), 2));
        assert_eq!(run(&[&p], &[0xb7]), (decided(None), 0));
    }

    #[test]
    fn test_empty_loop_terminates() {
        let p = repeat(
            repeat(Pattern::bytes(b"a"), 0, Some(1), false),
            0,
            None,
            false,
        );
        assert_eq!(run(&[&p], b"aab"), (decided(Some(0)), 2));
    }

    #[test]
    fn test_looked_at_tail() {
        let p = repeat(Pattern::Any, 0, None, false);
        let prog = Program::compile(&[&p]);
        let sizing = MatchSizing::for_program(prog.insts().len() as u64, 1);
        let mut matcher = Matcher::new(&sizing);
        matcher.start(&prog);
        for n in 0..300u32 {
            matcher.step(&prog, (n % 200) as u8, false);
        }
        let tail = matcher.looked_at();
        assert_eq!(tail.len(), super::TAIL_SIZE);
        assert_eq!(tail[0], 44); // byte 44 of 300, which is 44 % 200
        assert_eq!(*tail.last().unwrap(), 99);
    }

    #[test]
    fn test_sizing_bytes() {
        let mut sizing = MatchSizing::for_program(5, 1);
        sizing.combine(&MatchSizing::for_program(4, 2));
        assert_eq!(sizing.insts, 9);
        assert_eq!(sizing.max_insts, 5);
        assert_eq!(sizing.max_horns, 2);
        // 9 * 12 + 5 * 40 + 4 + 2 * 24 + 256
        assert_eq!(sizing.bytes(), 616);
    }
}
