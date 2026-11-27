//! The syntax tree of a pattern, the data an `expect` or `try` matches.
//!
//! A pattern is built from atoms (hex strings, text strings and `.`) with
//! the operators of POSIX extended regular expressions, plus the lazy
//! quantifiers of Perl. docs/matching.md gives the reasons for the design
//! and expectb(1) describes how patterns match.

use crate::resolve::Resolver;
use crate::value::{NameRef, NameType, Value};
use crate::{Expectb, ExpectbExecutorError};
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
    /// `$`, the end of the input that has arrived so far, as in expect(1)
    End,
    /// A name: the bytes it holds, matched exactly, or the pattern it
    /// holds. It is filled in when the command runs.
    Name(NameRef),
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

    /// Say whether the pattern uses names, so that it must be filled in
    /// with their values each time its command runs.
    ///
    /// # Returns
    ///
    /// True if it uses a name.
    pub fn has_names(&self) -> bool {
        match self {
            Pattern::Name(_) => true,
            Pattern::Concat(parts) | Pattern::Alt(parts) => {
                parts.iter().any(Pattern::has_names)
            }
            Pattern::Group(sub) | Pattern::Repeat { sub, .. } => {
                sub.has_names()
            }
            _ => false,
        }
    }

    /// Resolve the names a pattern uses.
    ///
    /// # Arguments
    ///
    /// * `r` - The resolver
    pub fn resolve(&mut self, r: &mut Resolver) {
        match self {
            Pattern::Name(name) => {
                r.lookup(name);
            }
            Pattern::Concat(parts) | Pattern::Alt(parts) => {
                for part in parts {
                    part.resolve(r);
                }
            }
            Pattern::Group(sub) | Pattern::Repeat { sub, .. } => sub.resolve(r),
            _ => {}
        }
    }

    /// Give the longest match a pattern can have, once its names are
    /// resolved.
    ///
    /// # Arguments
    ///
    /// * `r` - The resolver, which knows how long names' values can be
    ///
    /// # Returns
    ///
    /// The number of bytes, or None if there is no limit or it can't be
    /// known.
    pub fn max_len(&self, r: &Resolver) -> Option<u64> {
        match self {
            Pattern::Literal(atoms) => Some(atoms.len() as u64),
            Pattern::Any => Some(1),
            Pattern::End => Some(0),
            Pattern::Name(name) if name.slot == usize::MAX => None,
            Pattern::Name(name) => r.slot(name.slot).max_len,
            Pattern::Concat(parts) => {
                parts.iter().try_fold(0u64, |total, p| {
                    Some(total.saturating_add(p.max_len(r)?))
                })
            }
            Pattern::Alt(parts) => parts
                .iter()
                .try_fold(0u64, |most, p| Some(most.max(p.max_len(r)?))),
            Pattern::Group(sub) => sub.max_len(r),
            Pattern::Repeat { sub, max, .. } => {
                let sub = sub.max_len(r)?;
                match max {
                    None if sub == 0 => Some(0),
                    None => None,
                    Some(max) => Some(sub.saturating_mul(*max as u64)),
                }
            }
        }
    }

    /// Fill in the names a pattern uses with their values: bytes become
    /// literals, and a pattern is put in place.
    ///
    /// # Arguments
    ///
    /// * `expectb` - The running script
    ///
    /// # Returns
    ///
    /// The pattern with no names.
    ///
    /// # Errors
    ///
    /// Returns an error if a name holds a value that isn't bytes or a
    /// pattern.
    pub fn substitute(
        &self,
        expectb: &Expectb,
    ) -> Result<Pattern, ExpectbExecutorError> {
        Ok(match self {
            Pattern::Name(name) => match name.get(expectb) {
                Value::Bytes(bytes) => Pattern::bytes(bytes),
                Value::Pattern(p) => Pattern::Group(Box::new(p.clone())),
                other => {
                    return Err(ExpectbExecutorError::NotBytes(
                        name.to_string(),
                        other.kind_word().to_string(),
                    ))
                }
            },
            Pattern::Concat(parts) => Pattern::Concat(
                parts
                    .iter()
                    .map(|p| p.substitute(expectb))
                    .collect::<Result<_, _>>()?,
            ),
            Pattern::Alt(parts) => Pattern::Alt(
                parts
                    .iter()
                    .map(|p| p.substitute(expectb))
                    .collect::<Result<_, _>>()?,
            ),
            Pattern::Group(sub) => {
                Pattern::Group(Box::new(sub.substitute(expectb)?))
            }
            Pattern::Repeat {
                sub,
                min,
                max,
                lazy,
            } => Pattern::Repeat {
                sub: Box::new(sub.substitute(expectb)?),
                min: *min,
                max: *max,
                lazy: *lazy,
            },
            other => other.clone(),
        })
    }

    /// Say whether a name holds a pattern, once resolved, for the type
    /// checks of the resolver.
    ///
    /// # Arguments
    ///
    /// * `r` - The resolver
    ///
    /// # Returns
    ///
    /// True if some name in the pattern holds a pattern.
    pub fn uses_pattern_names(&self, r: &Resolver) -> bool {
        match self {
            Pattern::Name(name) if name.slot != usize::MAX => {
                r.slot(name.slot).ty == NameType::Pattern
            }
            Pattern::Concat(parts) | Pattern::Alt(parts) => {
                parts.iter().any(|p| p.uses_pattern_names(r))
            }
            Pattern::Group(sub) | Pattern::Repeat { sub, .. } => {
                sub.uses_pattern_names(r)
            }
            _ => false,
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
            Pattern::End => write!(f, "$"),
            Pattern::Name(name) => write!(f, "{}", name),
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
}
