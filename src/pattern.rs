//! The syntax tree of a pattern, the data an `expect` or `try` matches.
//!
//! A pattern is built from atoms (hex strings, text strings and `.`) with
//! the operators of POSIX extended regular expressions, plus the lazy
//! quantifiers of Perl. docs/matching.md gives the reasons for the design
//! and expectb(1) describes how patterns match.

use std::fmt;

/// One byte position in a hex string: the set of input bytes it matches.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum ByteAtom {
    /// A byte that equals `value` in the bits that are set in `mask`
    Mask {
        /// The byte to compare with, after both are ANDed with `mask`
        value: u8,
        /// The bits to compare; ff compares them all
        mask: u8,
    },
    /// A byte from `lo` to `hi`, inclusive
    Range {
        /// The smallest byte matched
        lo: u8,
        /// The largest byte matched
        hi: u8,
    },
}

impl ByteAtom {
    /// Make an atom that matches exactly one byte.
    ///
    /// # Arguments
    ///
    /// * `value` - The byte to match
    ///
    /// # Returns
    ///
    /// The atom, with a mask that compares every bit.
    pub fn byte(value: u8) -> ByteAtom {
        ByteAtom::Mask { value, mask: 0xff }
    }

    /// Say whether an input byte is one this atom matches.
    ///
    /// # Arguments
    ///
    /// * `byte` - The input byte
    ///
    /// # Returns
    ///
    /// True if the atom matches `byte`.
    pub fn matches(&self, byte: u8) -> bool {
        match *self {
            ByteAtom::Mask { value, mask } => byte & mask == value & mask,
            ByteAtom::Range { lo, hi } => lo <= byte && byte <= hi,
        }
    }

    /// Say whether this atom matches every byte, as `00:00` and `00-ff`
    /// do.
    ///
    /// # Returns
    ///
    /// True if no input byte can fail to match.
    pub fn matches_all(&self) -> bool {
        match *self {
            ByteAtom::Mask { mask, .. } => mask == 0,
            ByteAtom::Range { lo, hi } => lo == 0 && hi == 0xff,
        }
    }
}

impl fmt::Display for ByteAtom {
    /// Write the atom as it is written in a hex string: `hh`, `hh:mm`
    /// when the mask isn't ff, or `lo-hi`.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match *self {
            ByteAtom::Mask { value, mask: 0xff } => write!(f, "{:02x}", value),
            ByteAtom::Mask { value, mask } => {
                write!(f, "{:02x}:{:02x}", value, mask)
            }
            ByteAtom::Range { lo, hi } => write!(f, "{:02x}-{:02x}", lo, hi),
        }
    }
}

/// A pattern, or a part of one.
#[derive(Clone, Debug, PartialEq)]
pub enum Pattern {
    /// A sequence of byte atoms, from hex and text strings
    Literal(Vec<ByteAtom>),
    /// `.`, any one byte
    Any,
    /// Each part in turn
    Concat(Vec<Pattern>),
    /// One of the alternatives, the earliest preferred
    Alt(Vec<Pattern>),
    /// A pattern in parentheses
    Group(Box<Pattern>),
    /// A repeated pattern
    Repeat {
        /// The pattern repeated
        sub: Box<Pattern>,
        /// The fewest times it may match
        min: u32,
        /// The most times it may match, or None for no limit
        max: Option<u32>,
        /// True to prefer as few repetitions as will do
        lazy: bool,
    },
}

impl Pattern {
    /// Make the empty pattern, which matches no bytes at all.
    ///
    /// # Returns
    ///
    /// An empty sequence.
    pub fn empty() -> Pattern {
        Pattern::Concat(Vec::new())
    }

    /// Make a pattern that matches exactly the given bytes.
    ///
    /// # Arguments
    ///
    /// * `bytes` - The bytes to match
    ///
    /// # Returns
    ///
    /// A literal with one atom for each byte.
    pub fn bytes(bytes: &[u8]) -> Pattern {
        Pattern::Literal(bytes.iter().map(|b| ByteAtom::byte(*b)).collect())
    }

    /// Join a sequence of parts into one pattern. Next-door literals are
    /// joined into one, so `"A" [42]` becomes `[41 42]`, and a sequence of
    /// one part is just that part.
    ///
    /// # Arguments
    ///
    /// * `parts` - The parts, in order
    ///
    /// # Returns
    ///
    /// The sequence.
    pub fn concat(parts: Vec<Pattern>) -> Pattern {
        let mut joined: Vec<Pattern> = Vec::new();

        for part in parts {
            match (joined.last_mut(), part) {
                (Some(Pattern::Literal(prev)), Pattern::Literal(mut next)) => {
                    prev.append(&mut next)
                }
                (_, part) => joined.push(part),
            }
        }

        match joined.len() {
            1 => joined.pop().unwrap(),
            _ => Pattern::Concat(joined),
        }
    }

    /// Say whether the pattern is empty: a sequence of nothing, as written
    /// by `expect;`.
    ///
    /// # Returns
    ///
    /// True if the pattern has no parts.
    pub fn is_empty(&self) -> bool {
        matches!(self, Pattern::Concat(parts) if parts.is_empty())
    }

    /// Say whether the pattern can match at least one byte.
    ///
    /// # Returns
    ///
    /// True if some match of the pattern is not empty.
    fn can_consume(&self) -> bool {
        match self {
            Pattern::Literal(atoms) => !atoms.is_empty(),
            Pattern::Any => true,
            Pattern::Concat(parts) | Pattern::Alt(parts) => {
                parts.iter().any(|p| p.can_consume())
            }
            Pattern::Group(sub) => sub.can_consume(),
            Pattern::Repeat { sub, max, .. } => {
                *max != Some(0) && sub.can_consume()
            }
        }
    }

    /// Say whether every byte that comes along can be matched by the
    /// pattern until the pattern is complete, so that no input can make
    /// a match of it fail.
    ///
    /// # Returns
    ///
    /// True if the pattern can't fail partway.
    fn never_fails(&self) -> bool {
        match self {
            Pattern::Literal(atoms) => atoms.iter().all(|a| a.matches_all()),
            Pattern::Any => true,
            Pattern::Concat(parts) => parts.iter().all(|p| p.never_fails()),
            Pattern::Alt(parts) => {
                parts.iter().any(|p| p.never_fails())
                    || self.single_bytes().map_or(false, |set| {
                        set.iter().all(|word| *word == u64::MAX)
                    })
            }
            Pattern::Group(sub) | Pattern::Repeat { sub, .. } => {
                sub.never_fails()
            }
        }
    }

    /// Find the bytes matched by a pattern that always matches exactly
    /// one byte, such as `[30-39]`, `.` or `( [00-7f] | [80-ff] )`.
    ///
    /// # Returns
    ///
    /// The set of bytes, one bit for each, or None if the pattern isn't
    /// always one byte long.
    fn single_bytes(&self) -> Option<[u64; 4]> {
        match self {
            Pattern::Literal(atoms) if atoms.len() == 1 => {
                let mut set = [0u64; 4];
                for byte in 0..=255u8 {
                    if atoms[0].matches(byte) {
                        set[byte as usize / 64] |= 1 << (byte % 64);
                    }
                }
                Some(set)
            }
            Pattern::Any => Some([u64::MAX; 4]),
            Pattern::Group(sub) => sub.single_bytes(),
            Pattern::Alt(parts) => {
                let mut set = [0u64; 4];
                for part in parts {
                    let part_set = part.single_bytes()?;
                    for (word, part_word) in set.iter_mut().zip(part_set) {
                        *word |= part_word;
                    }
                }
                Some(set)
            }
            _ => None,
        }
    }

    /// Say whether the pattern has a greedy repetition with no upper limit
    /// whose body can match every byte, such as `.*`. Once a match gets
    /// that far, the repetition's thread can never fail, so the command
    /// can only finish by being cut short.
    ///
    /// # Returns
    ///
    /// True if the pattern can only finish by being cut short.
    pub fn waits_for_cut_short(&self) -> bool {
        match self {
            Pattern::Literal(_) | Pattern::Any => false,
            Pattern::Concat(parts) | Pattern::Alt(parts) => {
                parts.iter().any(|p| p.waits_for_cut_short())
            }
            Pattern::Group(sub) => sub.waits_for_cut_short(),
            Pattern::Repeat { sub, max, lazy, .. } => {
                (max.is_none()
                    && !lazy
                    && sub.can_consume()
                    && sub.never_fails())
                    || sub.waits_for_cut_short()
            }
        }
    }
}

impl fmt::Display for Pattern {
    /// Write the pattern in script syntax. A literal is always written as
    /// a hex string, and an empty pattern as `[]`.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Pattern::Literal(atoms) => {
                let atoms: Vec<String> =
                    atoms.iter().map(|a| a.to_string()).collect();
                write!(f, "[{}]", atoms.join(" "))
            }
            Pattern::Any => write!(f, "."),
            Pattern::Concat(parts) if parts.is_empty() => write!(f, "[]"),
            Pattern::Concat(parts) => {
                let parts: Vec<String> =
                    parts.iter().map(|p| p.to_string()).collect();
                write!(f, "{}", parts.join(" "))
            }
            Pattern::Alt(parts) => {
                let parts: Vec<String> =
                    parts.iter().map(|p| p.to_string()).collect();
                write!(f, "{}", parts.join(" | "))
            }
            Pattern::Group(sub) => write!(f, "( {} )", sub),
            Pattern::Repeat {
                sub,
                min,
                max,
                lazy,
            } => {
                write!(f, "{}", sub)?;
                match (*min, *max) {
                    (0, None) => write!(f, "*")?,
                    (1, None) => write!(f, "+")?,
                    (0, Some(1)) => write!(f, "?")?,
                    (min, None) => write!(f, "{{{},}}", min)?,
                    (min, Some(max)) if min == max => write!(f, "{{{}}}", min)?,
                    (min, Some(max)) => write!(f, "{{{},{}}}", min, max)?,
                }
                if *lazy {
                    write!(f, "?")?;
                }
                Ok(())
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{ByteAtom, Pattern};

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
    fn test_atoms() {
        let mask = ByteAtom::Mask {
            value: 0x41,
            mask: 0xf0,
        };
        assert!(mask.matches(0x4f));
        assert!(!mask.matches(0x50));
        let range = ByteAtom::Range { lo: 0x30, hi: 0x39 };
        assert!(range.matches(0x30) && range.matches(0x39));
        assert!(!range.matches(0x2f) && !range.matches(0x3a));
        assert!(ByteAtom::Mask { value: 5, mask: 0 }.matches_all());
        assert!(ByteAtom::Range { lo: 0, hi: 0xff }.matches_all());
        assert!(!range.matches_all());
    }

    #[test]
    fn test_concat_joins_literals() {
        let p =
            Pattern::concat(vec![Pattern::bytes(b"A"), Pattern::bytes(b"B")]);
        assert_eq!(p, Pattern::bytes(b"AB"));
        assert!(Pattern::concat(vec![]).is_empty());
    }

    #[test]
    fn test_display() {
        let p = Pattern::concat(vec![
            Pattern::bytes(&[2]),
            Pattern::Group(Box::new(Pattern::Alt(vec![
                Pattern::bytes(b"ok"),
                Pattern::Literal(vec![ByteAtom::Mask {
                    value: 0xe0,
                    mask: 0xf0,
                }]),
            ]))),
            repeat(Pattern::Any, 2, Some(2), false),
            repeat(Pattern::Any, 0, None, true),
            repeat(
                Pattern::Literal(vec![ByteAtom::Range { lo: 0x30, hi: 0x39 }]),
                1,
                Some(3),
                false,
            ),
            repeat(Pattern::bytes(&[3]), 2, None, false),
        ]);
        assert_eq!(
            p.to_string(),
            "[02] ( [6f 6b] | [e0:f0] ) .{2} .*? [30-39]{1,3} [03]{2,}"
        );
        assert_eq!(Pattern::empty().to_string(), "[]");
    }

    #[test]
    fn test_waits_for_cut_short() {
        let any_star = repeat(Pattern::Any, 0, None, false);
        assert!(any_star.waits_for_cut_short());
        // Anything after it doesn't help
        assert!(
            Pattern::concat(vec![any_star.clone(), Pattern::bytes(b"x")])
                .waits_for_cut_short()
        );
        // Lazy, bounded or stoppable repetitions are fine
        assert!(!repeat(Pattern::Any, 0, None, true).waits_for_cut_short());
        assert!(!repeat(Pattern::Any, 0, Some(9), false).waits_for_cut_short());
        let digits =
            Pattern::Literal(vec![ByteAtom::Range { lo: 0x30, hi: 0x39 }]);
        assert!(!repeat(digits, 1, None, false).waits_for_cut_short());
        // Masks and alternatives that cover every byte
        let all = Pattern::Literal(vec![ByteAtom::Mask { value: 0, mask: 0 }]);
        assert!(repeat(all, 1, None, false).waits_for_cut_short());
        let range = |lo, hi| Pattern::Literal(vec![ByteAtom::Range { lo, hi }]);
        let halves = Pattern::Group(Box::new(Pattern::Alt(vec![
            range(0, 0x7f),
            range(0x80, 0xff),
        ])));
        assert!(repeat(halves, 2, None, false).waits_for_cut_short());
        let gap = Pattern::Alt(vec![range(0, 0x7f), range(0x81, 0xff)]);
        assert!(!repeat(gap, 0, None, false).waits_for_cut_short());
        // A repetition of nothing never consumes anything
        let nothing = repeat(Pattern::empty(), 0, None, false);
        assert!(!nothing.waits_for_cut_short());
    }
}
