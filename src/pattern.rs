//! The syntax tree of a pattern, the data an `expect` or `try` matches.
//!
//! A pattern is built from atoms (hex strings, text strings and `.`) with
//! the operators of POSIX extended regular expressions, plus the lazy
//! quantifiers of Perl. docs/matching.md gives the reasons for the design
//! and expectb(1) describes how patterns match.

use crate::resolve::{Resolver, Size};
use crate::value::{NameRef, NameType};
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
    /// `^`, the first byte the command looks at: a pattern starting with
    /// it is anchored there, as in expect(1), rather than found anywhere
    /// in what comes
    Start,
    /// A name: the bytes it holds, matched exactly, or the pattern it
    /// holds. It is filled in when the command runs.
    Name(NameRef),
    /// An XTCE container, `${/SC/Tlm/HK}`: its bytes, as the XTCE gives
    /// them, those it fixes matched exactly and the others any byte,
    /// found when the script is resolved
    Xtce(crate::xtce::XtceRef, Option<Vec<ByteAtom>>),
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

    /// Say whether every match of the pattern starts with `^`, so that it
    /// is only tried at the first byte the command looks at, rather than
    /// searched for. A name is taken as not anchored, as its value can
    /// change.
    ///
    /// # Returns
    ///
    /// True if it is anchored.
    pub fn anchored(&self) -> bool {
        match self {
            Pattern::Start => true,
            Pattern::Concat(parts) => {
                parts.first().is_some_and(Pattern::anchored)
            }
            Pattern::Alt(parts) => {
                !parts.is_empty() && parts.iter().all(Pattern::anchored)
            }
            Pattern::Group(sub) => sub.anchored(),
            Pattern::Repeat { sub, min, .. } => *min > 0 && sub.anchored(),
            _ => false,
        }
    }

    /// Say whether the pattern uses names, so that it must be filled in
    /// with their values each time its command runs.
    ///
    /// # Returns
    ///
    /// True if it uses a name.
    pub fn has_names(&self) -> bool {
        match self {
            Pattern::Name(_) | Pattern::Xtce(_, None) => true,
            Pattern::Concat(parts) | Pattern::Alt(parts) => {
                parts.iter().any(Pattern::has_names)
            }
            Pattern::Group(sub) | Pattern::Repeat { sub, .. } => {
                sub.has_names()
            }
            _ => false,
        }
    }

    /// Give the XTCE container whose size varies a pattern is, if it is
    /// just one, once resolved: its prefix is matched, then the rest of a
    /// packet read.
    ///
    /// # Returns
    ///
    /// The container's handle and the most bytes a packet of it can have,
    /// or None.
    pub fn varying_container(
        &self,
    ) -> Option<(crate::xtce::XtceId, Option<usize>)> {
        match self {
            Pattern::Xtce(x, Some(_)) if x.varies => Some((x.id, x.most)),
            Pattern::Group(sub) => sub.varying_container(),
            Pattern::Concat(parts) => {
                let mut rest = parts
                    .iter()
                    .filter(|p| !matches!(p, Pattern::Start | Pattern::End));
                match (rest.next(), rest.next()) {
                    (Some(only), None) => only.varying_container(),
                    _ => None,
                }
            }
            _ => None,
        }
    }

    /// Report a container whose size varies that isn't the whole of its
    /// pattern: its packet's rest is read after its prefix matches, which
    /// can't be done in the middle of a pattern.
    ///
    /// # Arguments
    ///
    /// * `r` - The resolver
    pub fn check_varying(&self, r: &mut Resolver) {
        if self.varying_container().is_some() {
            return;
        }
        self.visit_xtce(&mut |x| {
            if x.varies {
                r.error(
                    x.line,
                    &format!(
                        "{} varies in size, so it must be the whole \
                         pattern, as ^ {}, with its own try",
                        x, x
                    ),
                );
            }
        });
    }

    /// Call a function on each XTCE name the pattern holds.
    ///
    /// # Arguments
    ///
    /// * `f` - The function
    fn visit_xtce(&self, f: &mut dyn FnMut(&crate::xtce::XtceRef)) {
        match self {
            Pattern::Xtce(x, _) => f(x),
            Pattern::Concat(parts) | Pattern::Alt(parts) => {
                for part in parts {
                    part.visit_xtce(f);
                }
            }
            Pattern::Group(sub) => sub.visit_xtce(f),
            Pattern::Repeat { sub, .. } => sub.visit_xtce(f),
            _ => {}
        }
    }

    /// Give the XTCE container a pattern is, if it is just one, once
    /// resolved, so that what it matches has the container's type. `^`
    /// and `$` around it match no bytes, so `^ ${C}` is the container too.
    ///
    /// # Returns
    ///
    /// The container's handle, or None.
    pub fn container(&self) -> Option<crate::xtce::XtceId> {
        match self {
            Pattern::Xtce(x, Some(_)) => Some(x.id),
            Pattern::Group(sub) => sub.container(),
            Pattern::Concat(parts) => {
                let mut rest = parts
                    .iter()
                    .filter(|p| !matches!(p, Pattern::Start | Pattern::End));
                match (rest.next(), rest.next()) {
                    (Some(only), None) => only.container(),
                    _ => None,
                }
            }
            _ => None,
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
            Pattern::Xtce(x, atoms) => *atoms = r.xtce_pattern(x),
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
    pub fn max_len(&self, r: &Resolver) -> Option<Size> {
        match self {
            Pattern::Literal(atoms) => Some(Size::bytes(atoms.len() as u64)),
            Pattern::Any => Some(Size::bytes(1)),
            Pattern::End | Pattern::Start => Some(Size::default()),
            Pattern::Name(name) if name.slot == usize::MAX => None,
            // A container whose size varies matches its prefix, then has
            // the rest of a packet read, so it keeps a whole packet
            Pattern::Xtce(x, Some(_)) if x.varies => {
                x.most.map(|most| Size::bytes(most as u64))
            }
            Pattern::Xtce(_, Some(atoms)) => {
                Some(Size::bytes(atoms.len() as u64))
            }
            Pattern::Xtce(_, None) => None,
            Pattern::Name(name) => r.slot(name.slot).max_len,
            Pattern::Concat(parts) => {
                parts.iter().try_fold(Size::default(), |total, p| {
                    Some(total.plus(p.max_len(r)?))
                })
            }
            Pattern::Alt(parts) => {
                parts.iter().try_fold(Size::default(), |most, p| {
                    Some(most.most(p.max_len(r)?))
                })
            }
            Pattern::Group(sub) => sub.max_len(r),
            Pattern::Repeat { sub, max, .. } => {
                let sub = sub.max_len(r)?;
                match max {
                    None if sub == Size::default() => Some(sub),
                    None => None,
                    Some(max) => Some(sub.times(*max as u64)),
                }
            }
        }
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

/// Write items with a separator between them, without joining them in a
/// string first.
///
/// # Arguments
///
/// * `f`     - Where to write
/// * `items` - The items
/// * `sep`   - The separator
///
/// # Errors
///
/// Returns an error if writing fails.
fn write_joined<T: fmt::Display>(
    f: &mut fmt::Formatter<'_>,
    items: &[T],
    sep: &str,
) -> fmt::Result {
    for (i, item) in items.iter().enumerate() {
        if i > 0 {
            write!(f, "{}", sep)?;
        }
        write_part(f, item)?;
    }
    Ok(())
}

/// Write a part of a pattern in the form the whole is being written in:
/// with `{:#}` when the whole is, so that its literals are text strings
/// there too.
///
/// # Arguments
///
/// * `f`    - Where to write
/// * `part` - The part
///
/// # Errors
///
/// Returns an error if writing fails.
fn write_part<T: fmt::Display>(
    f: &mut fmt::Formatter<'_>,
    part: &T,
) -> fmt::Result {
    if f.alternate() {
        write!(f, "{:#}", part)
    } else {
        write!(f, "{}", part)
    }
}

/// Give the bytes a literal matches, if it matches only one byte in each
/// place.
///
/// # Arguments
///
/// * `atoms` - The literal's atoms
///
/// # Returns
///
/// The bytes, or None if an atom is a mask or a range.
fn exact_bytes(atoms: &[ByteAtom]) -> Option<Vec<u8>> {
    atoms
        .iter()
        .map(|atom| match *atom {
            ByteAtom::Mask { value, mask: 0xff } => Some(value),
            _ => None,
        })
        .collect()
}

impl fmt::Display for Pattern {
    /// Write the pattern in script syntax. A literal is written as a hex
    /// string, and an empty pattern as `0x[]`; with `{:#}`, for a message
    /// a person reads, a literal that can be is written as a text string
    /// instead, as `"hello\n"`.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Pattern::Literal(atoms) if f.alternate() => {
                match exact_bytes(atoms).and_then(crate::text_string) {
                    Some(text) => write!(f, "{}", text),
                    None => {
                        write!(f, "0x[")?;
                        write_joined(f, atoms, " ")?;
                        write!(f, "]")
                    }
                }
            }
            Pattern::Literal(atoms) => {
                write!(f, "0x[")?;
                write_joined(f, atoms, " ")?;
                write!(f, "]")
            }
            Pattern::Any => write!(f, "."),
            Pattern::End => write!(f, "$"),
            Pattern::Start => write!(f, "^"),
            Pattern::Name(name) => write!(f, "{}", name),
            Pattern::Xtce(x, _) => write!(f, "{}", x),
            Pattern::Concat(parts) if parts.is_empty() => write!(f, "0x[]"),
            Pattern::Concat(parts) => write_joined(f, parts, " "),
            Pattern::Alt(parts) => write_joined(f, parts, " | "),
            Pattern::Group(sub) => {
                write!(f, "( ")?;
                write_part(f, sub.as_ref())?;
                write!(f, " )")
            }
            Pattern::Repeat {
                sub,
                min,
                max,
                lazy,
            } => {
                write_part(f, sub.as_ref())?;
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

/// Helpers the tests of the pattern, the NFA and the matcher share.
#[cfg(test)]
pub(crate) mod test_util {
    use super::Pattern;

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
    pub(crate) fn repeat(
        sub: Pattern,
        min: u32,
        max: Option<u32>,
        lazy: bool,
    ) -> Pattern {
        Pattern::Repeat {
            sub: Box::new(sub),
            min,
            max,
            lazy,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::test_util::repeat;
    use super::{ByteAtom, Pattern};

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
            "0x[02] ( 0x[6f 6b] | 0x[e0:f0] ) .{2} .*? 0x[30-39]{1,3} 0x[03]{2,}"
        );
        assert_eq!(Pattern::empty().to_string(), "0x[]");
    }
}
