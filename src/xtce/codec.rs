//! Reading XTCE documents for scripts, with tcsxtce-parse's run-time
//! codec: the [`Xtce`] libexpectb's scripts take.
//!
//! A program reads a document once, as an [`XtceDoc`], and gives each
//! script it compiles a [`Codec`] of its own, which the script is
//! compiled with, borrowed, and run with, owned:
//!
//! ```ignore
//! let doc = XtceDoc::read("mission.xtce", &std::fs::read("mission.xtce")?)?;
//! let codec = doc.codec();
//! let compiled = compile_with_xtce(script, &options, &functions, &vars,
//!                                  Some(&codec))?;
//! let mut expectb = Expectb::new(io, compiled.cmds, &run_options)?;
//! expectb.set_xtce(Box::new(codec));
//! ```
//!
//! The C, C++ and Python bindings read XTCE with it too.

use crate::expr::{Num, NumKind, NumType, Order, Prim, Raw};
use crate::xtce::{Measure, Xtce, XtceError, XtceId, XtceType, XtceValue};
use std::sync::{Arc, Mutex, MutexGuard};
use tcsxtce_parse::dynxtce::{
    Datum, Error as MissionError, Measured, Mission, NodeId, RunError, Scratch,
    SetError, SlotId, Slots, SpaceSystemId, Store, Type, ValueSpace,
};
use tcsxtce_parse::model::{self, Encoding};
use tcsxtce_parse::resolve::Resolutions;
use tcsxtce_parse::{Buffer, PacketError};

/// An XTCE document, read and resolved: the mission it describes, which
/// any number of scripts can be compiled with, each with a Codec of its
/// own.
#[derive(Clone)]
pub struct XtceDoc {
    /// The mission
    mission: Arc<Mission>,
}

/// What kind of error reading XTCE documents met.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum XtceReadKind {
    /// A document isn't XTCE, isn't well-formed XML, or can't be read
    Read,
    /// A document has something expectb or tcs-xtce doesn't support, such
    /// as an active part
    Unsupported,
    /// The documents have a mistake in them
    Invalid,
    /// The documents define something in terms of itself
    Cycle,
    /// A kind of error tcs-xtce has that this version of expectb doesn't
    /// know
    Other,
}

/// Why XTCE documents couldn't be read: its kind, where it is, as far as
/// that is known, and the message.
#[derive(Clone, Debug, PartialEq)]
pub struct XtceReadError {
    /// What kind of error it is
    pub kind: XtceReadKind,
    /// The document it is in, from 0 in the order given, if known
    pub document: Option<usize>,
    /// The line it is at, from 1, or 0 if not known
    pub line: usize,
    /// The column it is at, in characters, from 1, or 0 if not known
    pub column: usize,
    /// What is wrong, with the document's name and the place where they
    /// are known
    pub message: String,
}

impl std::fmt::Display for XtceReadError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for XtceReadError {}

impl XtceDoc {
    /// Read an XTCE document.
    ///
    /// # Arguments
    ///
    /// * `name` - The document's name, for messages: its file's path, or
    ///            what the program calls it
    /// * `text` - The document's text
    ///
    /// # Returns
    ///
    /// The document.
    ///
    /// # Errors
    ///
    /// Returns why the document can't be read or resolved.
    pub fn read(name: &str, text: &[u8]) -> Result<XtceDoc, XtceReadError> {
        XtceDoc::read_all(&[(name, text)])
    }

    /// Read the documents a mission is split across, resolved together,
    /// as `expectb -x core.xtce -x payload.xtce` reads them.
    ///
    /// # Arguments
    ///
    /// * `docs` - Each document's name, for messages, and its text, in
    ///            the order they build on one another
    ///
    /// # Returns
    ///
    /// The documents, as one.
    ///
    /// # Errors
    ///
    /// Returns why a document can't be read, or they can't be resolved
    /// together.
    pub fn read_all(docs: &[(&str, &[u8])]) -> Result<XtceDoc, XtceReadError> {
        XtceDoc::read_all_with(docs, &XtceReadOptions::default())
    }

    /// Read the documents a mission is split across, as read_all() does,
    /// reading what XTCE leaves open as the options say.
    ///
    /// # Arguments
    ///
    /// * `docs`    - Each document's name, for messages, and its text, in
    ///               the order they build on one another
    /// * `options` - How to read what XTCE leaves open
    ///
    /// # Returns
    ///
    /// The documents, as one.
    ///
    /// # Errors
    ///
    /// Returns why a document can't be read, or they can't be resolved
    /// together.
    pub fn read_all_with(
        docs: &[(&str, &[u8])],
        options: &XtceReadOptions,
    ) -> Result<XtceDoc, XtceReadError> {
        for (i, (name, text)) in docs.iter().enumerate() {
            refuse_active_parts(i, name, text)?;
        }
        let mission =
            Mission::read_from_with(docs.iter().copied(), &options.resolve)
                .map_err(read_error)?;
        Ok(XtceDoc {
            mission: Arc::new(mission),
        })
    }

    /// Make the XTCE one script is compiled and run with: the document,
    /// and the current value of each of its parameters, none yet.
    ///
    /// # Returns
    ///
    /// The codec.
    pub fn codec(&self) -> Codec {
        let mission = Arc::clone(&self.mission);
        let store = mission.store();
        let decoded = mission.store();
        let scratch = mission.scratch();
        Codec {
            mission,
            store,
            scratch,
            decoded,
            out: Mutex::new(Buffer::with_capacity(0)),
            handles: Mutex::new(Vec::new()),
            types: Mutex::new(Vec::new()),
        }
    }
}

/// How to read what XTCE leaves open in a mission's documents, as
/// tcs-xtce's own `--resolve-open` and `--match-implementation` options
/// say: by default, a point XTCE leaves open is refused, and each option
/// names a reading that accepts one. Made once, before any document is
/// read, so that a mistake in an option is found first.
#[derive(Clone, Debug, Default)]
pub struct XtceReadOptions {
    /// The readings, as tcs-xtce parses the two options' text
    resolve: Resolutions,
}

impl XtceReadOptions {
    /// Make the options from the text of each option given, in order, as
    /// tcs-xtce takes them: `--resolve-open` values are comma-separated
    /// lists of `issue:reading`, or `all:tcsxtce-0` for tcs-xtce 0's
    /// readings; `--match-implementation` values, of
    /// `departure:implementation`, to read as another implementation does.
    ///
    /// # Arguments
    ///
    /// * `resolve_open`         - Each `--resolve-open` value
    /// * `match_implementation` - Each `--match-implementation` value
    ///
    /// # Returns
    ///
    /// The options.
    ///
    /// # Errors
    ///
    /// Returns tcs-xtce's message, which names the option and lists what
    /// it may be, if a value names an issue, reading, departure or
    /// implementation tcs-xtce doesn't know, or isn't of the form it must
    /// be; or expectb's, if a value gives a reading expectb doesn't take:
    /// `boolean-value:string`.
    pub fn new(
        resolve_open: &[&str],
        match_implementation: &[&str],
    ) -> Result<XtceReadOptions, String> {
        let mut resolve = Resolutions::parse(resolve_open.iter().copied())
            .map_err(|e| format!("--resolve-open: {}", e))?;
        resolve
            .match_implementations(match_implementation.iter().copied())
            .map_err(|e| format!("--match-implementation: {}", e))?;
        // A boolean's value is true or false in expectb's scripts, so the
        // reading that makes it the text of oneStringValue or
        // zeroStringValue is refused, not for its cost
        if resolve.is("boolean-value", "string") {
            return Err("--resolve-open: boolean-value:string makes a \
                 boolean's value the text of its oneStringValue or \
                 zeroStringValue, which expectb doesn't take: in expectb's \
                 scripts a boolean is true or false; give \
                 boolean-value:boolean instead"
                .to_string());
        }
        Ok(XtceReadOptions { resolve })
    }
}

/// A mission's XTCE, as tcsxtce-parse reads it, with the current value
/// of each of its parameters: what one script's `${...}` names come from.
/// It implements the Xtce trait, so a script is compiled with it,
/// borrowed, then run with it, given to Expectb::set_xtce().
pub struct Codec {
    /// The mission
    mission: Arc<Mission>,
    /// Each parameter's current value
    store: Store,
    /// Where unpacking puts the values it decodes, until they are
    /// committed to the store
    scratch: Scratch,
    /// The values of the latest container decoded to read a field of a
    /// script's value, kept apart from the current values
    decoded: Store,
    /// Where pack() packs a container, with room made for the longest of
    /// those looked up, as they are, so that packing allocates nothing
    out: Mutex<Buffer>,
    /// The parameters and containers looked up, by the handle given for
    /// each: the handle is the index
    handles: Mutex<Vec<Handle>>,
    /// The parameter types looked up, each with the room checking a value
    /// of it needs, made when it is looked up; a Handle::Type holds the
    /// index
    types: Mutex<Vec<TypeRoom>>,
}

/// A parameter type a script's name is declared with, and what checking a
/// value of it needs, made once, so that checking allocates nothing.
struct TypeRoom {
    /// The type
    ty: Type,
    /// The kind of each of its values: an array's elements' kind
    kind: String,
    /// Where encoding a value of it works
    space: ValueSpace,
    /// Where a value of it is encoded, as long as the longest
    out: Vec<u8>,
}

/// What a handle libexpectb holds stands for.
#[derive(Clone, Debug)]
enum Handle {
    /// A parameter's slot, and the type of its value
    Parameter(SlotId, XtceType),
    /// A container
    Container(NodeId),
    /// A SpaceSystem
    SpaceSystem(SpaceSystemId),
    /// An aggregate, used whole: each member's name and type
    Aggregate(Vec<(String, XtceType)>),
    /// An array, used whole, by its elements, and whether its count may
    /// vary, as one in a container laid out by its data may
    Array(bool),
    /// A parameter type, by its place in the codec's types
    Type(usize),
}

impl Codec {
    /// Find a container's node in the model, which holds its layout.
    ///
    /// # Arguments
    ///
    /// * `node` - The container's handle
    ///
    /// # Returns
    ///
    /// Its node in the model.
    ///
    /// # Errors
    ///
    /// Returns a message if the model has no such node.
    fn model_node(
        &self,
        node: NodeId,
    ) -> Result<tcsxtce_parse::dump::Shared<model::Node>, String> {
        let key = self.mission.path_of_node(node);
        self.mission
            .model()
            .nodes
            .iter()
            .find(|n| n.get(&self.mission.model().recs).key == key)
            .copied()
            .ok_or_else(|| format!("{} isn't in the model", key))
    }

    /// Give every scalar a container leaves free, which packing it
    /// needs a value for.
    ///
    /// # Arguments
    ///
    /// * `node` - The container's handle
    ///
    /// # Returns
    ///
    /// The slots.
    ///
    /// # Errors
    ///
    /// Returns a message if the container's fields can't be found.
    fn free_slots(&self, node: NodeId) -> Result<Vec<SlotId>, String> {
        let model = self.model_node(node)?;
        let mut slots = Vec::new();
        for (_, local) in &model.get(&self.mission.model().recs).fields {
            let name = &local.get(&self.mission.model().recs).name;
            let found = self
                .mission
                .entry_slots(node, name)
                .map_err(|e| e.to_string())?;
            slots.extend(found.iter());
        }
        Ok(slots)
    }

    /// Pack a container many times, with different values of the fields
    /// it leaves free, to find which of its bits the XTCE fixes: all
    /// zeros, all ones, then values drawn at random, from a fixed seed,
    /// so that a field the codec works out from the others, as a CRC,
    /// checksum or parity bit, is seen to vary: a bit of it agrees
    /// across them all only by a chance of one in 2^(PACKINGS - 1). A
    /// field whose size varies is given contents of every length from
    /// none to its longest, the longest among them, and the codec works
    /// out the field that gives its size, so a bit of that field is
    /// fixed only if no packet can set it.
    ///
    /// # Arguments
    ///
    /// * `node`  - The container's handle
    /// * `slots` - The scalars it leaves free
    ///
    /// # Returns
    ///
    /// The bytes of each packing.
    ///
    /// # Errors
    ///
    /// Returns a message for a field of a kind that can't be packed so,
    /// or a packing that fails.
    fn packings(
        &self,
        node: NodeId,
        slots: &[SlotId],
    ) -> Result<Vec<Vec<u8>>, String> {
        use tcsxtce_parse::compile::layout::fixed_bits;
        /// How many times the container is packed
        const PACKINGS: usize = 64;
        /// The most choices of its arrays' counts a packing that fails is
        /// tried again with
        const MOST_CHOICES: usize = 256;
        let labels: Vec<Vec<i64>> = slots
            .iter()
            .map(|s| {
                let t = self.mission.slot_type(*s);
                t.labels().iter().map(|(_, v)| *v).collect()
            })
            .collect();
        let variants =
            labels.iter().map(Vec::len).max().unwrap_or(0).max(PACKINGS);
        // In a container laid out by its data, the arrays whose count may
        // vary, as a repeated entry's copies are, each as its scalars'
        // places in slots with the element each is of, and how many
        // elements it has
        let arrays: Vec<(Vec<(usize, usize)>, usize)> =
            match self.static_bits(node)?.1 {
                true => Vec::new(),
                false => self.varying_arrays(slots),
            };
        // A packing with values drawn for its fields fails, as for a
        // value worked out from others in a way expectb doesn't follow:
        // it can't be a pattern
        let trial = |e: String| {
            format!(
                "it isn't supported in a pattern, as packing it with trial \
                 values fails: {}",
                e
            )
        };
        // Pack the container the k-th time, with a field whose size varies
        // at most `longest` bytes, each array whose count varies given
        // only as many elements as `counts` says, and, if `ranged`, each
        // integer one in its valid range, as one that is a count must be
        let pack = |k: usize,
                    longest: usize,
                    counts: &[usize],
                    ranged: bool|
         -> Result<Vec<u8>, String> {
            let mut store = self.mission.store();
            for (i, (slot, labels)) in slots.iter().zip(&labels).enumerate() {
                // An element past its array's count this time is left out
                let past =
                    arrays.iter().zip(counts).any(|((scalars, _), n)| {
                        scalars
                            .iter()
                            .any(|(at, element)| *at == i && element >= n)
                    });
                if past {
                    continue;
                }
                // A value the XTCE fixes, as an argument assignment a
                // copy inherits does, is given as it must be
                if let Some(want) = self.mission.required(node, *slot) {
                    store.set(*slot, want).map_err(|e| trial(e.to_string()))?;
                    continue;
                }
                let vt = self.mission.slot_type(*slot);
                let random = || mix(((k as u64) << 32) | i as u64);
                // How long a field whose size varies is this time: none,
                // its longest, or a length drawn at random
                let longest = self
                    .mission
                    .max_encoded_bytes(&vt)
                    .unwrap_or(0)
                    .min(longest);
                let varying = || match k {
                    0 => 0,
                    1 => longest,
                    _ => random() as usize % (longest + 1),
                };
                let fixed = fixed_bits(vt.model()).is_some();
                // An integer is drawn as an i128, so one wider can't be
                if let Encoding::Int(e) = &vt.model().enc {
                    if e.bits > 127 {
                        return Err(format!(
                            "{}: a {}-bit integer field isn't supported in \
                             a pattern",
                            self.mission.path_of_slot(*slot),
                            e.bits
                        ));
                    }
                }
                let text;
                let bytes;
                let datum = match (vt.kind(), &vt.model().enc) {
                    ("enum", _) => {
                        Datum::Enum(labels[k % labels.len()] as i128)
                    }
                    // Any value but 0 is true, so a boolean's bits are set
                    // raw, as an integer's are
                    ("bool", Encoding::Int(e)) => {
                        let ones = (1i128 << e.bits) - 1;
                        let n = match k {
                            0 => 0,
                            1 => ones,
                            _ => random() as i128 & ones,
                        };
                        store
                            .set_raw(*slot, Datum::Int(n))
                            .map_err(|e| trial(e.to_string()))?;
                        continue;
                    }
                    // 0.0 and the NaN whose bits are all ones differ in
                    // every bit, as an integer's zeros and ones do
                    ("float", Encoding::Float(e)) => {
                        let bits = match k {
                            0 => 0,
                            1 => u64::MAX,
                            _ => random(),
                        };
                        // Set raw, as only the bits matter here: a value
                        // outside the field's valid range is one a packet
                        // may still carry, and decoding it refuses it
                        let x = match e.bits {
                            32 => f32::from_bits(bits as u32) as f64,
                            _ => f64::from_bits(bits),
                        };
                        store
                            .set_raw(*slot, Datum::Float(x))
                            .map_err(|e| trial(e.to_string()))?;
                        continue;
                    }
                    ("int", Encoding::Int(e)) => {
                        let ones = (1i128 << e.bits) - 1;
                        let n = match k {
                            0 => 0,
                            1 => ones,
                            _ => random() as i128 & ones,
                        };
                        // A signed field's top bit is its sign
                        let top = 1i128 << (e.bits - 1);
                        let n = match e.signed() && n & top != 0 {
                            true => n - (1i128 << e.bits),
                            false => n,
                        };
                        // Set raw, as a float is, so that a valid range
                        // doesn't stop the bits being found; but a value
                        // that counts others is read as it is, not raw,
                        // so one in its valid range is set as it is
                        match (ranged, vt.model().valid_range) {
                            (true, Some((lo, hi))) if lo <= hi => {
                                let span = (hi - lo) as u64 + 1;
                                let n = lo as i128 + (random() % span) as i128;
                                store.set(*slot, Datum::Int(n))
                            }
                            _ => store.set_raw(*slot, Datum::Int(n)),
                        }
                        .map_err(|e| trial(e.to_string()))?;
                        continue;
                    }
                    ("binary", Encoding::Binary(e)) => {
                        let n = match fixed {
                            true => (e.bits as usize).div_ceil(8),
                            false => varying(),
                        };
                        bytes = (0..n)
                            .map(|j| match k {
                                0 => 0,
                                1 => 0xff,
                                _ => mix(random() ^ j as u64) as u8,
                            })
                            .collect::<Vec<u8>>();
                        Datum::Binary(&bytes)
                    }
                    ("string", Encoding::String(e)) => {
                        let n = match fixed {
                            true => {
                                let room =
                                    (e.fixed_bits.unwrap_or(e.max_bits).max(0)
                                        as usize)
                                        / 8;
                                // A terminator that always follows takes
                                // room of its own
                                let term = match e.always_terminated {
                                    true => e
                                        .terminator
                                        .as_ref()
                                        .map_or(0, |t| t.len()),
                                    false => 0,
                                };
                                room.saturating_sub(term)
                            }
                            false => varying(),
                        };
                        // A string that must fill its field gets values
                        // that do, under --resolve-open
                        // string-fixed-padding:keep-padding: all zeros,
                        // and an odd byte after the two-byte characters
                        text = match (k % 3, e.must_fill) {
                            (0, false) => String::new(),
                            (0, true) => "\0".repeat(n),
                            (1, _) => "\x7f".repeat(n),
                            (_, false) => "\u{ff}".repeat(n / 2),
                            (_, true) => {
                                "\u{ff}".repeat(n / 2)
                                    + "\x7f".repeat(n % 2).as_str()
                            }
                        };
                        Datum::Str(&text)
                    }
                    (kind, _) => {
                        return Err(format!(
                            "a {} field isn't supported in a pattern",
                            kind
                        ))
                    }
                };
                store.set(*slot, datum).map_err(|e| trial(e.to_string()))?;
            }
            let mut out = Buffer::with_capacity(
                self.mission.max_bytes(node).unwrap_or(0),
            );
            // A value given for an entry whose include condition doesn't
            // hold this time is refused, under --resolve-open
            // excluded-value:runtime-error, so it is taken away and the
            // packing done again. Each time takes one away, so this ends
            // within as many packings as there are fields
            for _ in 0..=slots.len() {
                let e = match self.mission.pack(node, &store, &mut out) {
                    Ok(bytes) => return Ok(bytes.to_vec()),
                    Err(e) => e,
                };
                let excluded = match &e {
                    RunError::Packet(c) => {
                        matches!(c.error, PacketError::Excluded { .. })
                            .then(|| self.mission.field_name(c))
                    }
                    _ => None,
                };
                // The error names a parameter by its path and an
                // argument by its name alone, which a slot's path ends
                // with after a '#'; two slots that could be it are
                // ambiguous, and the error stands
                let given = excluded.and_then(|name| {
                    let mut found = slots.iter().filter(|s| {
                        let path = self.mission.path_of_slot(**s);
                        let is = path == name
                            || path
                                .strip_suffix(name)
                                .is_some_and(|p| p.ends_with('#'));
                        is && store.get_raw(**s).is_some()
                    });
                    match (found.next(), found.next()) {
                        (Some(slot), None) => Some(slot),
                        _ => None,
                    }
                });
                match given {
                    Some(slot) => store.clear(*slot),
                    None => {
                        return Err(trial(
                            codec_error(&self.mission, &e).to_string(),
                        ))
                    }
                }
            }
            Err(trial("a field left out can't be found".to_string()))
        };
        // A field whose size varies has at most what the container holds
        // beyond its other fields, shared among such fields; packed with
        // all of them empty, the container is those other fields
        let varying = slots
            .iter()
            .filter(|s| {
                fixed_bits(self.mission.slot_type(**s).model()).is_none()
            })
            .count();
        // Pack the k-th time with each array given as many elements as
        // `counts` says; if that doesn't pack, as when a count another
        // field gives differs, with every choice of counts, the values
        // drawn at random and then in their valid ranges. If none packs,
        // the error is that of the last choice, which gives each array
        // all its elements, rather than of the first, which may give it
        // none and so fail only for that
        let choices: usize =
            arrays.iter().map(|(_, n)| n + 1).product::<usize>();
        let pack_any = |k: usize, longest: usize, counts: &[usize]| {
            let first = pack(k, longest, counts, false);
            if first.is_ok() || arrays.is_empty() {
                return first;
            }
            let mut last = first;
            for ranged in [false, true] {
                for mut choice in 0..choices.min(MOST_CHOICES) {
                    let counts: Vec<usize> = arrays
                        .iter()
                        .map(|e| {
                            let n = choice % (e.1 + 1);
                            choice /= e.1 + 1;
                            n
                        })
                        .collect();
                    match pack(k, longest, &counts, ranged) {
                        Ok(bytes) => return Ok(bytes),
                        Err(e) => last = Err(e),
                    }
                }
            }
            last
        };
        let none = vec![0; arrays.len()];
        let longest = match varying {
            0 => 0,
            n => {
                let base = pack_any(0, 0, &none)?.len();
                let most = self.mission.max_bytes(node).unwrap_or(base);
                most.saturating_sub(base) / n
            }
        };
        // Each array whose count varies is given none of its elements, all
        // of them, then a count drawn at random
        (0..variants)
            .map(|k| {
                let counts: Vec<usize> = arrays
                    .iter()
                    .enumerate()
                    .map(|(a, elements)| match k {
                        0 => 0,
                        1 => elements.1,
                        _ => {
                            mix(((k as u64) << 32) | (a as u64 | 1 << 31))
                                as usize
                                % (elements.1 + 1)
                        }
                    })
                    .collect();
                pack_any(k, longest, &counts)
            })
            .collect()
    }

    /// Group the scalars of a container's arrays by array, as those of the
    /// elements of an array of numbers, `Points[2]`, or of the copies of a
    /// repeated container, `Pair[1].PairB`, whose count may vary.
    ///
    /// # Arguments
    ///
    /// * `slots` - The container's scalars
    ///
    /// # Returns
    ///
    /// Each array, as its scalars' places in slots with the element each
    /// is of, and how many elements it has.
    fn varying_arrays(
        &self,
        slots: &[SlotId],
    ) -> Vec<(Vec<(usize, usize)>, usize)> {
        /// One array of the container, as its scalars are found.
        struct Array<'a> {
            /// Its path, up to the index of its elements.
            path: &'a str,
            /// Its scalars' places in slots, with the element each is of.
            scalars: Vec<(usize, usize)>,
            /// How many elements it has.
            elements: usize,
            /// The index the XTCE gives its latest element, as a subset's
            /// start from 2.
            last: &'a str,
        }
        let mut arrays: Vec<Array> = Vec::new();
        for (i, slot) in slots.iter().enumerate() {
            let path = self.mission.path_of_slot(*slot);
            // The first index after the entry's name is the element's
            let name = path.rfind(['/', '#']).map_or(0, |at| at + 1);
            let Some(open) = path[name..].find('[').map(|at| name + at) else {
                continue;
            };
            let Some((index, _)) = path[open + 1..].split_once(']') else {
                continue;
            };
            let array = &path[..open];
            // Elements are counted in the order they come, from 0
            match arrays.last_mut() {
                Some(a) if a.path == array => {
                    if a.last != index {
                        a.elements += 1;
                        a.last = index;
                    }
                    a.scalars.push((i, a.elements - 1));
                }
                _ => arrays.push(Array {
                    path: array,
                    scalars: vec![(i, 0)],
                    elements: 1,
                    last: index,
                }),
            }
        }
        arrays
            .into_iter()
            .map(|a| (a.scalars, a.elements))
            .collect()
    }

    /// Say how much of a container is laid out the same whatever its data:
    /// the bits from its start to the first item whose size or place
    /// depends on a value, and whether that is all of it.
    ///
    /// # Arguments
    ///
    /// * `node` - The container
    ///
    /// # Returns
    ///
    /// The bits, and true if the whole container is laid out so.
    ///
    /// # Errors
    ///
    /// Returns a message if the container isn't in the model.
    fn static_bits(&self, node: NodeId) -> Result<(i64, bool), String> {
        use tcsxtce_parse::compile::layout::static_end;
        let model = self.model_node(node)?;
        let items = model.all_items(&self.mission.model().recs);
        let start = match items.first() {
            Some(model::Item::Mark(m)) => m.id,
            _ => i64::MIN,
        };
        let mut bits = 0;
        for k in 1..=items.len() {
            match static_end(&items[..k], start, &self.mission.model().recs) {
                Some((pos, _)) => bits = pos,
                None => return Ok((bits, false)),
            }
        }
        Ok((bits, true))
    }

    /// Give the value a container, or one it restricts, fixes a field to,
    /// as its restriction criteria do, or a MetaCommand, or one it is
    /// based on, fixes an argument to, as its argument assignments do.
    ///
    /// # Arguments
    ///
    /// * `node` - The container
    /// * `slot` - The field's slot
    /// * `ty`   - The type a script holds the field as
    ///
    /// # Returns
    ///
    /// The value, or None if the field isn't fixed.
    fn fixed(
        &self,
        node: NodeId,
        slot: SlotId,
        ty: XtceType,
    ) -> Option<XtceValue<'static>> {
        use num_traits::ToPrimitive;
        // A parameter's path ends in its name; an argument's in its
        // MetaCommand's, `#` and its own
        let path = self.mission.path_of_slot(slot);
        let field = path.rsplit(['/', '#']).next()?;
        let key = self.mission.path_of_node(node);
        let mut node = self
            .mission
            .model()
            .nodes
            .iter()
            .find(|n| n.get(&self.mission.model().recs).key == key)
            .copied()?;
        loop {
            for (local, value) in &node.get(&self.mission.model().recs).fixed.0
            {
                if local.get(&self.mission.model().recs).name == field {
                    let XtceType::Num(t) = ty else {
                        return None;
                    };
                    let n = match value {
                        model::Lit::Int(i) => Num::int(i.to_i128()?),
                        model::Lit::Bool(b) => Num::bool(*b),
                        model::Lit::Float(x) => Num::float(*x),
                        _ => return None,
                    };
                    return n.fit(t).ok().map(XtceValue::Num);
                }
            }
            let base = node.get(&self.mission.model().recs).base?;
            node = base;
        }
    }

    /// Make the room a value of a type is encoded in, so that encoding
    /// one allocates nothing.
    ///
    /// # Arguments
    ///
    /// * `ty`   - The type
    /// * `kind` - The kind of each of its values, as tcsxtce-parse names
    ///            it: an array's elements' kind
    ///
    /// # Returns
    ///
    /// Its place in the codec's types, or None if a value of the type has
    /// no longest encoding.
    fn room(&self, ty: Type, kind: String) -> Option<usize> {
        let bytes = self.mission.max_encoded_bytes(&ty)?;
        let space = self.mission.value_space(&ty);
        let mut types = locked(&self.types);
        types.push(TypeRoom {
            ty,
            kind,
            space,
            out: vec![0; bytes],
        });
        Some(types.len() - 1)
    }

    /// Encode a value of a type in its room.
    ///
    /// # Arguments
    ///
    /// * `index` - The type's place in the codec's types
    /// * `count` - How many scalars are given
    /// * `value` - Gives each scalar by its place
    /// * `bytes` - Given the bytes encoded
    ///
    /// # Errors
    ///
    /// Returns a message if the value isn't one of the type.
    fn encode_in<'v>(
        &self,
        index: usize,
        count: usize,
        value: &mut dyn FnMut(usize) -> XtceValue<'v>,
        bytes: &mut dyn FnMut(&[u8]),
    ) -> Result<(), XtceError> {
        let mut types = locked(&self.types);
        let TypeRoom {
            ty,
            kind,
            space,
            out,
        } = &mut types[index];
        let len = self
            .mission
            .encode_from(
                ty,
                count,
                &mut |i| to_datum(kind, value(i)),
                space,
                out,
            )
            .map_err(XtceError::new)?;
        bytes(&out[..len]);
        Ok(())
    }

    /// Give a handle for something looked up.
    ///
    /// # Arguments
    ///
    /// * `handle` - What it stands for
    ///
    /// # Returns
    ///
    /// The handle.
    fn handle(&self, handle: Handle) -> XtceId {
        let mut handles = locked(&self.handles);
        handles.push(handle);
        XtceId(handles.len() - 1)
    }

    /// Give the slot and type a handle stands for.
    ///
    /// # Arguments
    ///
    /// * `id` - The handle
    ///
    /// # Returns
    ///
    /// The slot and the type, or None if it isn't a parameter's.
    fn parameter_of(&self, id: XtceId) -> Option<(SlotId, XtceType)> {
        match locked(&self.handles).get(id.0)? {
            Handle::Parameter(slot, ty) => Some((*slot, *ty)),
            _ => None,
        }
    }

    /// Give the SpaceSystem a relative path is taken from.
    ///
    /// # Arguments
    ///
    /// * `base` - Its handle, or None for the top
    ///
    /// # Returns
    ///
    /// The SpaceSystem.
    ///
    /// # Errors
    ///
    /// Returns a message if the handle isn't a SpaceSystem's.
    fn base_of(&self, base: Option<XtceId>) -> Result<SpaceSystemId, String> {
        match base {
            None => Ok(self.mission.top()),
            Some(id) => match locked(&self.handles).get(id.0) {
                Some(Handle::SpaceSystem(space)) => Ok(*space),
                _ => Err("not a SpaceSystem".to_string()),
            },
        }
    }

    /// Give the container a handle stands for.
    ///
    /// # Arguments
    ///
    /// * `id` - The handle
    ///
    /// # Returns
    ///
    /// The container.
    ///
    /// # Errors
    ///
    /// Returns a message if it isn't a container's.
    fn container_of(&self, id: XtceId) -> Result<NodeId, String> {
        match locked(&self.handles).get(id.0) {
            Some(Handle::Container(node)) => Ok(*node),
            _ => Err("not a container".to_string()),
        }
    }

    /// Give a handle for a parameter's slot, with the type of its value as
    /// a script holds it.
    ///
    /// # Arguments
    ///
    /// * `slot` - The slot
    ///
    /// # Returns
    ///
    /// The handle and type.
    ///
    /// # Errors
    ///
    /// Returns a message for a type a script can't hold.
    fn slot_handle(&self, slot: SlotId) -> Result<(XtceId, XtceType), String> {
        let ty = script_type(self.mission.slot_type(slot).model())?;
        Ok((self.handle(Handle::Parameter(slot, ty)), ty))
    }

    /// Give a handle for an element of an array, as `Arr[i]`, by its place
    /// among the elements sent, from 0: an array that is a subset of its
    /// argument's, as one from index 2, has elements whose own paths
    /// start from 2, and is read whole from 0, so an element is too.
    ///
    /// # Arguments
    ///
    /// * `path`  - The element's path, as the script names it
    /// * `slots` - Gives the slots of the array's elements, by its path
    ///
    /// # Returns
    ///
    /// The handle and type, or None if the path isn't an element's past
    /// a scalar array's.
    ///
    /// # Errors
    ///
    /// Returns a message for a type a script can't hold.
    fn element(
        &self,
        path: &str,
        slots: impl FnOnce(&str) -> Option<Slots>,
    ) -> Option<Result<(XtceId, XtceType), String>> {
        let (array, index) = path.strip_suffix(']')?.rsplit_once('[')?;
        let index: usize = index.parse().ok()?;
        let slots = slots(array)?;
        // Each element a scalar, not an aggregate or array of its own
        let tail = self.mission.path_of_slot(slots.get(0)?);
        if !tail.ends_with(']') {
            return None;
        }
        Some(self.slot_handle(slots.get(index)?))
    }

    /// Give a handle for an aggregate or array used whole, from the slots
    /// of its scalars, whose paths, as `/T/Att.x` and `/T/Arr[0]`, give
    /// its shape.
    ///
    /// # Arguments
    ///
    /// * `path`   - Its path, as the script names it
    /// * `slots`  - Its scalars' slots
    /// * `varies` - Whether an array's count may vary
    ///
    /// # Returns
    ///
    /// The handle and type.
    ///
    /// # Errors
    ///
    /// Returns a message for an aggregate or array a script can't use
    /// whole, such as an array of anything but numbers.
    fn whole(
        &self,
        path: &str,
        slots: &[SlotId],
        varies: bool,
    ) -> Result<(XtceId, XtceType), String> {
        let first = slots
            .first()
            .ok_or_else(|| format!("{} holds nothing", path))?;
        let first = self.mission.path_of_slot(*first);
        // Where its own path ends in its scalars' paths: a parameter's
        // start after the last `/`, an argument's after its MetaCommand's
        // path and `#`
        let tail = path.rsplit(['/', '#']).next().unwrap_or(path);
        let start = first.rfind(['/', '#']).map_or(0, |i| i + 1);
        if !first[start..].starts_with(tail) {
            return Err(format!("{}: its slots are named {}", path, first));
        }
        let end = start + tail.len();
        let mut scalars = Vec::new();
        for slot in slots {
            let ty = script_type(self.mission.slot_type(*slot).model())?;
            let p = self.mission.path_of_slot(*slot);
            scalars.push((p[end..].to_string(), ty));
        }
        let ty = self.shape(path, &scalars)?;
        let id = match ty {
            XtceType::Aggregate(id) => id,
            _ => self.handle(Handle::Array(varies)),
        };
        Ok((id, ty))
    }

    /// Give the type of an aggregate or array used whole, from what
    /// follows its path in its scalars' paths.
    ///
    /// # Arguments
    ///
    /// * `path`    - Its path, for errors
    /// * `scalars` - Each scalar's path past the aggregate's or array's,
    ///               as `.x` or `[0]`, with its type
    ///
    /// # Returns
    ///
    /// The type.
    ///
    /// # Errors
    ///
    /// Returns a message for an array of anything but numbers.
    fn shape(
        &self,
        path: &str,
        scalars: &[(String, XtceType)],
    ) -> Result<XtceType, String> {
        // The first step of a path, `.name` or `[i]`, and the rest
        let step = |p: &str| -> (String, String) {
            let close = if p.starts_with('[') {
                p.find(']')
            } else {
                None
            };
            let end = match close {
                Some(i) => i + 1,
                None => p[1..].find(['.', '[']).map_or(p.len(), |i| i + 1),
            };
            (p[..end].to_string(), p[end..].to_string())
        };
        // Group the scalars by their first step, in order
        let mut groups: Vec<(String, Vec<(String, XtceType)>)> = Vec::new();
        for (p, ty) in scalars {
            let (first, rest) = step(p);
            match groups.last_mut() {
                Some((g, members)) if *g == first => members.push((rest, *ty)),
                _ => groups.push((first, vec![(rest, *ty)])),
            }
        }
        let part = |g: &str, members: &[(String, XtceType)]| match members {
            [(rest, ty)] if rest.is_empty() => Ok(*ty),
            _ => self.shape(&format!("{}{}", path, g), members),
        };
        if groups.iter().all(|(g, _)| g.starts_with('[')) {
            // An array of aggregates, as the copies of a container an
            // entry repeats, is an aggregate whose members are its
            // elements, named [0], [1] and so on
            let parts = groups
                .iter()
                .map(|(g, members)| Ok((g.clone(), part(g, members)?)))
                .collect::<Result<Vec<(String, XtceType)>, String>>()?;
            if parts
                .iter()
                .all(|(_, t)| matches!(t, XtceType::Aggregate(_)))
            {
                return Ok(XtceType::Aggregate(
                    self.handle(Handle::Aggregate(parts)),
                ));
            }
            let mut elem = None;
            for (g, members) in &groups {
                match part(g, members)? {
                    XtceType::Num(t) if elem.is_none_or(|e| e == t) => {
                        elem = Some(t)
                    }
                    _ => {
                        return Err(format!(
                            "{}: only an array of numbers of one type can \
                             be used whole",
                            path
                        ))
                    }
                }
            }
            let elem =
                elem.ok_or_else(|| format!("{} has no elements", path))?;
            return Ok(XtceType::Array(elem, groups.len()));
        }
        let mut members = Vec::new();
        for (g, scalars) in &groups {
            let name = g.trim_start_matches('.').to_string();
            members.push((name, part(g, scalars)?));
        }
        Ok(XtceType::Aggregate(self.handle(Handle::Aggregate(members))))
    }
}

/// Give the type a script holds a value of an XTCE type as: the value it
/// is encoded as, which is what is sent.
///
/// # Arguments
///
/// * `vt` - The XTCE type, as tcs-xtce's model gives it
///
/// # Returns
///
/// The type.
///
/// # Errors
///
/// Returns a message for a type a script can't hold, such as an
/// aggregate, an array, a number of a size expectb has no type of, or a
/// boolean whose raw values other than 0 and 1 are kept as integers.
fn script_type(vt: &model::VType) -> Result<XtceType, String> {
    let order = |o: &model::Order, bits: i64| match (o, bits) {
        (_, ..=8) => Ok(None),
        (model::Order::Be, _) => Ok(Some(Order::Be)),
        (model::Order::Le, _) => Ok(Some(Order::Le)),
        _ => Err(format!("{}: its byte order has no expectb type", vt.key)),
    };
    let num = |prim, order| Ok(XtceType::Num(NumType { prim, order }));
    match (vt.kind.as_str(), &vt.enc) {
        ("int", Encoding::Int(e)) => {
            let prim = int_prim(vt, e.bits, e.signed())?;
            num(prim, order(&e.order, e.bits)?)
        }
        ("float", Encoding::Float(e)) => {
            let prim = match e.bits {
                32 => Prim::F32,
                64 => Prim::F64,
                bits => {
                    return Err(format!(
                        "{}: a {}-bit float has no expectb type",
                        vt.key, bits
                    ))
                }
            };
            num(prim, order(&e.order, e.bits)?)
        }
        // Under --resolve-open unlisted-enum:accept, tcs-xtce keeps a raw
        // value other than 0 and 1 of a boolean held in more than one bit
        // as that integer; in a script a boolean is true or false
        ("bool", Encoding::Int(e)) if vt.bool_raw => Err(format!(
            "{}: a boolean held in {} bits, whose raw values other than 0 \
             and 1 --resolve-open unlisted-enum:accept keeps as integers, \
             isn't supported: in expectb's scripts a boolean is true or \
             false; give unlisted-enum:runtime-error, which refuses such a \
             value when a packet holds it",
            vt.key, e.bits
        )),
        ("bool", Encoding::Int(e)) if (1..=64).contains(&e.bits) => {
            num(Prim::Bool, None)
        }
        // An enumeration is its value, an integer of its encoding's size
        ("enum", Encoding::Int(e)) => {
            let prim = int_prim(vt, e.bits, e.signed())?;
            num(prim, order(&e.order, e.bits)?)
        }
        // A string is its bytes, at most as many as it may hold
        ("string", Encoding::String(e)) => Ok(XtceType::Bytes(
            (e.fixed_bits.unwrap_or(e.max_bits).max(0) as usize).div_ceil(8),
        )),
        ("binary", Encoding::Binary(e)) => {
            Ok(XtceType::Bytes((e.bits as usize).div_ceil(8)))
        }
        (kind, _) => Err(format!(
            "{}: a {} parameter isn't supported yet",
            vt.key, kind
        )),
    }
}

/// Refuse an XTCE document that has an active part: a calibrator, an
/// alarm, an algorithm or a command verifier, which tcs-xtce calls its
/// behaviour. expectb uses only what lays packets out, and gives values
/// as they are sent. tcs-xtce, built without its behaviour feature,
/// refuses them too, but its message names an option of its own program
/// that expectb doesn't have; this one says what to do in expectb.
///
/// # Arguments
///
/// * `document` - The document's place among those given, from 0
/// * `name`     - The document's name, for the message
/// * `text`     - The document
///
/// # Errors
///
/// Returns an error naming the first active part and where it is. A
/// document that stops being well-formed XML before any active part
/// passes, for reading it to refuse in its own words.
fn refuse_active_parts(
    document: usize,
    name: &str,
    text: &[u8],
) -> Result<(), XtceReadError> {
    use tcsxtce_parse::behaviour;
    use tcsxtce_parse::xml::{decode, Lines};
    let Some(found) = behaviour::find(text).first().copied() else {
        return Ok(());
    };
    // find's offsets are into the decoded text, which has no byte order
    // mark; the column counts characters. find decoded the text, so
    // decoding it again succeeds
    let Ok(decoded) = decode(text) else {
        return Ok(());
    };
    let (line, column) = Lines::new(decoded.text()).at(found.offset);
    Err(XtceReadError {
        kind: XtceReadKind::Unsupported,
        document: Some(document),
        line,
        column,
        message: format!(
            "{}: {}:{}: <{}> holds {}, which expectb doesn't support: \
             expectb uses only how an XTCE document lays packets out, not \
             what calibrates, monitors or acts on their values; remove it, \
             or use a copy of the document without it",
            name,
            line,
            column,
            found.name(),
            found.kind().name()
        ),
    })
}

/// Turn tcs-xtce's error in reading documents into expectb's: its kind,
/// its text, which names each document as it was given, and the place of
/// its first issue that tcs-xtce gives one for.
///
/// # Arguments
///
/// * `error` - tcs-xtce's error
///
/// # Returns
///
/// The error.
fn read_error(error: MissionError) -> XtceReadError {
    let kind = match error {
        MissionError::Read(_) => XtceReadKind::Read,
        MissionError::Unsupported(_) => XtceReadKind::Unsupported,
        MissionError::Invalid(_) => XtceReadKind::Invalid,
        MissionError::Cycle(_) => XtceReadKind::Cycle,
        _ => XtceReadKind::Other,
    };
    let located = error.issues().iter().filter_map(|i| i.location.as_ref());
    let document = located.clone().next().map(|l| l.document);
    let (line, column) = located
        .filter_map(|l| l.position)
        .next()
        .map_or((0, 0), |p| (p.line, p.column));
    XtceReadError {
        kind,
        document,
        line,
        column,
        message: error.to_string(),
    }
}

/// Give expectb's error for one the codec gave when packing or unpacking:
/// what went wrong, and the field it went wrong in, by name, so that a
/// script's user sees which field a packet failed in. Making it allocates
/// nothing: the name is borrowed from the mission.
///
/// # Arguments
///
/// * `mission` - The mission the error is of, which holds the names
/// * `error`   - The codec's error, which holds the field's number
///
/// # Returns
///
/// The error.
fn codec_error(mission: &Mission, error: &RunError) -> XtceError {
    match error {
        // The error holds the field's number, looked up in the mission,
        // as Mission::describe does, but written in place
        RunError::Packet(e) => XtceError::new(format_args!(
            "{}: {}",
            mission.field_name(e),
            e.error
        )),
        RunError::Unsupported(_) => XtceError::unsupported(error),
        // Any other names its fields, as the mission describes it
        other => {
            let mut e = XtceError::new("");
            // A full buffer stops writing, which isn't an error here
            let _ = mission.write_error(other, &mut e);
            e
        }
    }
}

/// Give the bits that are the same in every packing of a container, of
/// its first bytes.
///
/// # Arguments
///
/// * `packed` - The packings, each at least `len` bytes long
/// * `len`    - How many of their first bytes to look at
///
/// # Returns
///
/// Each byte's value in the first packing, and the mask of its bits that
/// are the same in all of them.
fn fixed_bits_of(packed: &[Vec<u8>], len: usize) -> Vec<(u8, u8)> {
    let first = &packed[0];
    (0..len)
        .map(|i| {
            let differ = packed.iter().fold(0u8, |d, p| d | (p[i] ^ first[i]));
            (first[i], !differ)
        })
        .collect()
}

/// Give a number that looks random, the same each time for the same
/// input: SplitMix64's mixing of it.
///
/// # Arguments
///
/// * `x` - The input
///
/// # Returns
///
/// The number.
fn mix(x: u64) -> u64 {
    let mut z = x.wrapping_add(0x9e37_79b9_7f4a_7c15);
    z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
    z ^ (z >> 31)
}

/// Give the built-in integer type a script holds an XTCE integer as: the
/// smallest of 8, 16, 32 and 64 bits that holds its encoding's, so that
/// a field of 11 bits, as a CCSDS APID, is held as 16. The XTCE type
/// still checks each value, so 2048 isn't an 11-bit APID.
///
/// # Arguments
///
/// * `vt`     - The XTCE type
/// * `bits`   - Its encoding's size in bits
/// * `signed` - True if it is signed
///
/// # Returns
///
/// The type.
///
/// # Errors
///
/// Returns a message for an integer of more than 64 bits.
fn int_prim(
    vt: &model::VType,
    bits: i64,
    signed: bool,
) -> Result<Prim, String> {
    Ok(match (bits, signed) {
        (1..=8, false) => Prim::U8,
        (9..=16, false) => Prim::U16,
        (17..=32, false) => Prim::U32,
        (33..=64, false) => Prim::U64,
        (1..=8, true) => Prim::I8,
        (9..=16, true) => Prim::I16,
        (17..=32, true) => Prim::I32,
        (33..=64, true) => Prim::I64,
        (bits, _) => {
            return Err(format!(
                "{}: {} bits has no expectb type",
                vt.key, bits
            ))
        }
    })
}

/// Give the value tcsxtce-parse takes for one a script gives, of a type of
/// a kind: an enumeration is given by its value, and a string as text.
///
/// # Arguments
///
/// * `kind`  - The type's kind, as tcsxtce-parse names it, such as "enum"
/// * `value` - The value
///
/// # Returns
///
/// The value.
///
/// # Errors
///
/// Returns `SetError::Kind` for a string that isn't UTF-8 text, which
/// isn't a value of a string's kind.
fn to_datum<'v>(
    kind: &str,
    value: XtceValue<'v>,
) -> Result<Datum<'v>, SetError> {
    Ok(match value {
        XtceValue::Num(n) => match (n.kind, n.raw) {
            (NumKind::Typed(t), Raw::Bool(b)) if t.prim == Prim::Bool => {
                Datum::Bool(b)
            }
            (_, Raw::Int(i)) if kind == "enum" => Datum::Enum(i),
            (_, Raw::Int(i)) => Datum::Int(i),
            (_, Raw::Float(x)) => Datum::Float(x),
            (_, Raw::Bool(b)) => Datum::Bool(b),
        },
        XtceValue::Bytes(b) if kind == "string" => Datum::Str(
            std::str::from_utf8(b)
                .map_err(|_| SetError::Kind { want: "string" })?,
        ),
        XtceValue::Bytes(b) => Datum::Binary(b),
    })
}

/// Give a parameter's value in a store, as a script holds it.
///
/// # Arguments
///
/// * `store` - The store
/// * `slot`  - The parameter's slot
/// * `ty`    - The type a script holds it as
///
/// # Returns
///
/// The value, or None if it has none, or one of a kind a script can't
/// hold.
fn value_of(
    store: &Store,
    slot: SlotId,
    ty: XtceType,
) -> Option<XtceValue<'_>> {
    let num = |n: Num| match ty {
        XtceType::Num(t) => n.fit(t).ok().map(XtceValue::Num),
        _ => None,
    };
    match store.get(slot)? {
        Datum::Int(n) | Datum::Enum(n) => num(Num::int(n)),
        Datum::Float(x) => num(Num::float(x)),
        Datum::Bool(b) => Some(XtceValue::Num(Num::bool(b))),
        Datum::Binary(b) => Some(XtceValue::Bytes(b)),
        Datum::Str(s) => Some(XtceValue::Bytes(s.as_bytes())),
        _ => None,
    }
}

/// Lock one of a codec's tables. A thread that panicked while holding the
/// lock left it poisoned, but each table is only ever added to, whole
/// entries at a time, so what it holds is still sound and is used.
///
/// # Arguments
///
/// * `table` - The table
///
/// # Returns
///
/// The table, locked.
fn locked<T>(table: &Mutex<T>) -> MutexGuard<'_, T> {
    table.lock().unwrap_or_else(|e| e.into_inner())
}

impl Xtce for Codec {
    fn space_system(
        &self,
        base: Option<XtceId>,
        path: &str,
    ) -> Result<XtceId, String> {
        let space = self
            .mission
            .space_system(self.base_of(base)?, path)
            .map_err(|e| e.to_string())?;
        Ok(self.handle(Handle::SpaceSystem(space)))
    }

    fn parameter(
        &self,
        base: Option<XtceId>,
        path: &str,
    ) -> Result<(XtceId, XtceType), String> {
        let base = self.base_of(base)?;
        match self.mission.parameter(base, path) {
            Ok(slot) => self.slot_handle(slot),
            // An aggregate or array, used whole
            Err(e) => match self.mission.parameter_slots(base, path) {
                Ok(slots) if !slots.is_empty() => {
                    let slots: Vec<SlotId> =
                        (0..slots.len()).filter_map(|i| slots.get(i)).collect();
                    self.whole(path, &slots, false)
                }
                _ => Err(e.to_string()),
            },
        }
    }

    fn parameter_type(
        &self,
        base: Option<XtceId>,
        path: &str,
    ) -> Result<(XtceId, XtceType), String> {
        let base = self.base_of(base)?;
        let ty = self
            .mission
            .parameter_type(base, path)
            .map_err(|e| e.to_string())?;
        let values = self.mission.value_types(&ty).ok_or_else(|| {
            format!("{}: an array of no fixed size isn't a value", path)
        })?;
        let (script, kind) = match values.as_slice() {
            [(p, t)] if p.is_empty() => {
                (script_type(t.model())?, t.kind().to_string())
            }
            // An array of numbers of one type is an array value
            [(p, first), ..] if p.starts_with('[') => {
                let elem = script_type(first.model())?;
                let XtceType::Num(t) = elem else {
                    return Err(format!(
                        "{}: an array of anything but numbers isn't a value",
                        path
                    ));
                };
                for (_, other) in &values {
                    if script_type(other.model())? != elem {
                        return Err(format!(
                            "{}: an array's elements are of one type",
                            path
                        ));
                    }
                }
                (XtceType::Array(t, values.len()), first.kind().to_string())
            }
            _ => {
                return Err(format!(
                    "{}: an aggregate type isn't a value a name can hold; \
                     set a parameter of it by its members",
                    path
                ))
            }
        };
        let index = self.room(ty, kind).ok_or_else(|| {
            format!("{}: a value of the type has no longest encoding", path)
        })?;
        Ok((self.handle(Handle::Type(index)), script))
    }

    fn check_value<'v>(
        &self,
        ty: XtceId,
        count: usize,
        value: &mut dyn FnMut(usize) -> XtceValue<'v>,
    ) -> Result<(), XtceError> {
        let index = match locked(&self.handles).get(ty.0) {
            Some(Handle::Type(index)) => *index,
            _ => return Err("not a parameter type".into()),
        };
        self.encode_in(index, count, value, &mut |_| ())
    }

    fn container(
        &self,
        base: Option<XtceId>,
        path: &str,
    ) -> Result<(XtceId, Option<usize>), String> {
        let base = self.base_of(base)?;
        // A MetaCommand is a container of the bytes of a command, its
        // arguments its entries
        let node = self
            .mission
            .container(base, path)
            .or_else(|e| self.mission.meta_command(base, path).map_err(|_| e))
            .map_err(|e| e.to_string())?;
        let max = self.mission.max_bytes(node);
        // Room to pack it, made while the script is parsed
        if let Some(max) = max {
            let mut out = locked(&self.out);
            if out.capacity() < max {
                let len = out.len();
                out.reserve(max - len);
            }
        }
        Ok((self.handle(Handle::Container(node)), max))
    }

    fn entry(
        &self,
        container: XtceId,
        name: &str,
    ) -> Result<(XtceId, XtceType), String> {
        let node = self.container_of(container)?;
        // An element, by its place among those sent
        if let Some(found) =
            self.element(name, |p| self.mission.entry_slots(node, p).ok())
        {
            return found;
        }
        match self.mission.entry(node, name) {
            Ok(slot) => self.slot_handle(slot),
            // An aggregate or array, used whole
            Err(e) => match self.mission.entry_slots(node, name) {
                Ok(slots) if !slots.is_empty() => {
                    let slots: Vec<SlotId> =
                        (0..slots.len()).filter_map(|i| slots.get(i)).collect();
                    // In a container laid out by its data, an array's
                    // count may vary
                    let varies = !self.static_bits(node)?.1;
                    self.whole(name, &slots, varies)
                }
                _ => Err(e.to_string()),
            },
        }
    }

    fn get(&self, parameter: XtceId) -> Option<XtceValue<'_>> {
        let (slot, ty) = self.parameter_of(parameter)?;
        value_of(&self.store, slot, ty)
    }

    fn set(
        &mut self,
        parameter: XtceId,
        value: XtceValue<'_>,
    ) -> Result<(), XtceError> {
        let (slot, _) = self
            .parameter_of(parameter)
            .ok_or(XtceError::from("not a parameter"))?;
        // The kind is borrowed from the mission, as copying it would
        // allocate each time a parameter is set
        let ty = self.mission.slot_type(slot);
        let datum = to_datum(ty.kind(), value).map_err(XtceError::new)?;
        self.store.set(slot, datum).map_err(XtceError::new)
    }

    fn count_varies(&self, array: XtceId) -> bool {
        matches!(
            locked(&self.handles).get(array.0),
            Some(Handle::Array(true))
        )
    }

    fn clear(&mut self, parameter: XtceId) -> Result<(), XtceError> {
        let (slot, ..) = self
            .parameter_of(parameter)
            .ok_or(XtceError::from("not a parameter"))?;
        self.store.clear(slot);
        Ok(())
    }

    fn pack(
        &mut self,
        container: XtceId,
        out: &mut Vec<u8>,
    ) -> Result<(), XtceError> {
        let node = self.container_of(container)?;
        let packed = self
            .mission
            .pack(
                node,
                &self.store,
                self.out.get_mut().unwrap_or_else(|e| e.into_inner()),
            )
            .map_err(|e| codec_error(&self.mission, &e))?;
        out.clear();
        out.extend_from_slice(packed);
        Ok(())
    }

    /// The bytes the XTCE fixes are found by packing the container more
    /// than once, with different values of every field it leaves free:
    /// integers and binary fields all zeros and then all ones, strings
    /// empty, then filled with two characters whose bits between them
    /// differ from 0 in every place, and enumerations each of their
    /// values. The bits that are the same in every packing are fixed.
    fn pattern(&self, container: XtceId) -> Result<Vec<(u8, u8)>, String> {
        let node = self.container_of(container)?;
        let slots = self.free_slots(node)?;
        // A field whose size another gives makes the container's vary,
        // and a pattern is of fixed size
        for slot in &slots {
            let vt = self.mission.slot_type(*slot);
            if tcsxtce_parse::compile::layout::fixed_bits(vt.model()).is_none()
            {
                return Err(format!(
                    "its size isn't fixed: the size of {} varies",
                    self.mission.path_of_slot(*slot)
                ));
            }
        }
        let packed = self.packings(node, &slots)?;
        // A container whose layout depends on its values, as one with an
        // entry included only under a condition, varies in size, whether
        // or not the packings above happened to show it
        if !self.static_bits(node)?.1 {
            return Err("its size isn't fixed: its layout depends on its \
                        values"
                .to_string());
        }
        let first = &packed[0];
        if packed.iter().any(|p| p.len() != first.len()) {
            return Err("its size isn't fixed".to_string());
        }
        Ok(fixed_bits_of(&packed, first.len()))
    }

    /// tcsxtce-parse decodes as far as the bytes go, allocating nothing;
    /// bytes it can't decode, or a container it can't run, aren't one.
    fn measure(&mut self, container: XtceId, bytes: &[u8]) -> Measure {
        let Ok(node) = self.container_of(container) else {
            return Measure::Not;
        };
        match self.mission.measure(node, bytes, &mut self.scratch) {
            Ok(Measured::Need(n)) => Measure::Need(n),
            Ok(Measured::Length(n)) => Measure::Length(n),
            // Measured is non_exhaustive: a kind of answer this code
            // doesn't know isn't taken as a packet
            _ => Measure::Not,
        }
    }

    /// The prefix is the whole bytes before the first item whose size or
    /// place depends on a value, found from the container's layout; its
    /// fixed bits are found by packing it as pattern() does, with fields
    /// whose size varies given contents of different lengths.
    fn prefix(&self, container: XtceId) -> Result<Vec<(u8, u8)>, String> {
        let node = self.container_of(container)?;
        let (bits, _) = self.static_bits(node)?;
        let len = (bits / 8) as usize;
        let slots = self.free_slots(node)?;
        let packed = self.packings(node, &slots)?;
        if packed.iter().any(|p| p.len() < len) {
            return Err("a packing is shorter than its fixed prefix".into());
        }
        Ok(fixed_bits_of(&packed, len))
    }

    /// The entries are those of the container's base, its base's base and
    /// so on, the furthest first, then its own.
    fn members(
        &self,
        aggregate: XtceId,
    ) -> Result<Vec<(String, XtceType)>, String> {
        match locked(&self.handles).get(aggregate.0) {
            Some(Handle::Aggregate(members)) => Ok(members.clone()),
            _ => Err("not an aggregate".to_string()),
        }
    }

    fn entries(
        &self,
        container: XtceId,
    ) -> Result<(String, Vec<String>), String> {
        let node = self.container_of(container)?;
        let key = self.mission.path_of_node(node);
        let model = self
            .mission
            .model()
            .nodes
            .iter()
            .find(|n| n.get(&self.mission.model().recs).key == key)
            .copied()
            .ok_or_else(|| format!("{} isn't in the model", key))?;
        let mut chain = vec![model];
        while let Some(base) = chain
            .last()
            .and_then(|n| n.get(&self.mission.model().recs).base)
        {
            chain.push(base);
        }
        let mut names = Vec::new();
        for n in chain.iter().rev() {
            for item in &n.get(&self.mission.model().recs).items {
                if let model::Item::Value(v) = item {
                    names.push(
                        v.local.get(&self.mission.model().recs).name.clone(),
                    );
                }
            }
        }
        let name = key.rsplit('/').next().unwrap_or(key).to_string();
        Ok((name, names))
    }

    /// Bytes that aren't the container are a normal outcome as a script
    /// runs, so the message is an XtceError, which allocates nothing. What
    /// the codec allocates for its own error is counted as allocated
    /// while handling an error, which --mem-alloc=parsing-only allows.
    fn check(
        &mut self,
        container: XtceId,
        bytes: &[u8],
    ) -> Result<(), XtceError> {
        let node = self.container_of(container)?;
        let (mission, scratch) = (&self.mission, &mut self.scratch);
        crate::alloc::handling_error(|| {
            mission.unpack(node, bytes, scratch).map(|_| ())
        })
        .map_err(|e| codec_error(mission, &e))
    }

    fn field(
        &mut self,
        container: XtceId,
        bytes: &[u8],
        entry: XtceId,
    ) -> Result<XtceValue<'_>, XtceError> {
        let node = self.container_of(container)?;
        let (slot, ty) = self
            .parameter_of(entry)
            .ok_or(XtceError::from("not a field"))?;
        let (mission, scratch) = (&self.mission, &mut self.scratch);
        crate::alloc::handling_error(|| {
            mission
                .unpack(node, bytes, scratch)
                .map_err(|e| codec_error(mission, &e))
        })?;
        // Only this entry is read, so only it is cleared of the last
        // container's value
        self.decoded.clear(slot);
        self.decoded.commit(&self.scratch).map_err(XtceError::new)?;
        // A field the container fixes, such as one its restriction
        // criteria give, isn't decoded: its value is the fixed one
        if let Some(value) = value_of(&self.decoded, slot, ty)
            .or_else(|| self.fixed(node, slot, ty))
        {
            return Ok(value);
        }
        // An element of an array past the count the packet gives, or a
        // member of one, as a copy of a repeated container, isn't in it
        match self.mission.path_of_slot(slot).contains('[') {
            true => Err(XtceError::absent("it isn't in the packet")),
            false => Err(XtceError::from("it has no value")),
        }
    }

    fn unpack(
        &mut self,
        container: XtceId,
        bytes: &[u8],
    ) -> Result<(), XtceError> {
        let node = self.container_of(container)?;
        let (mission, scratch) = (&self.mission, &mut self.scratch);
        crate::alloc::handling_error(|| {
            mission
                .unpack(node, bytes, scratch)
                .map_err(|e| codec_error(mission, &e))
        })?;
        self.store.commit(&self.scratch).map_err(XtceError::new)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::functions::Functions;
    use crate::parse::{compile_with_xtce, CompileOptions};
    use crate::script::Script;
    use crate::test_util::TestDir;
    use crate::{Expectb, RunOptions};
    use std::path::{Path, PathBuf};

    /// The readings of what XTCE leaves open that the test documents need,
    /// tcs-xtce 0's: a boolean's value is true or false; a fixed value
    /// isn't checked when decoding; a fixed-size string with no end is its
    /// whole field, and must fill it; and an enumeration's value no label
    /// lists or a value outside a ValidRange is an error when it is met.
    const TEST_READINGS: &str = "boolean-value:boolean,\
         fixed-value-check:ignore,string-fixed-padding:keep-padding,\
         unlisted-enum:runtime-error,valid-range:runtime-error";

    /// Read a test document with the readings the tests need.
    ///
    /// # Arguments
    ///
    /// * `text` - The document
    ///
    /// # Returns
    ///
    /// The document, named test.xtce, or why it can't be read.
    fn test_doc(text: &[u8]) -> Result<XtceDoc, XtceReadError> {
        let options = XtceReadOptions::new(&[TEST_READINGS], &[]).unwrap();
        XtceDoc::read_all_with(&[("test.xtce", text)], &options)
    }

    /// Give the directory expectb's examples are in.
    fn examples() -> PathBuf {
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../examples")
    }

    #[test]
    fn test_codec_types() {
        let xtce = std::fs::read(examples().join("ping/icmp.xtce")).unwrap();
        let codec = test_doc(&xtce).unwrap().codec();
        let word = |w| XtceType::Num(NumType::parse(w).unwrap());
        assert_eq!(codec.parameter(None, "/ICMP/Type").unwrap().1, word("u8"));
        assert_eq!(
            codec.parameter(None, "/ICMP/SequenceNumber").unwrap().1,
            word("u16be")
        );
        assert_eq!(
            codec.parameter(None, "/ICMP/Data").unwrap().1,
            XtceType::Bytes(16)
        );
        let (request, max) =
            codec.container(None, "/ICMP/V4/EchoRequest").unwrap();
        assert_eq!(max, Some(24));
        assert!(codec.entry(request, "Checksum").is_ok());
        assert!(codec.parameter(None, "/ICMP/Nothing").is_err());
        // Type and Code, the first two bytes, are what the criteria fix
        for (path, ty) in
            [("/ICMP/V4/EchoReply", 0), ("/ICMP/V6/EchoReply", 129)]
        {
            let (reply, _) = codec.container(None, path).unwrap();
            let bytes = codec.pattern(reply).unwrap();
            assert_eq!(bytes.len(), 24);
            assert_eq!(bytes[..2], [(ty, 0xff), (0, 0xff)]);
            assert!(
                bytes[2..].iter().all(|(_, mask)| *mask == 0),
                "{:?}",
                bytes
            );
        }
    }

    /// Run a script with an XTCE document on bytes read from a file.
    ///
    /// # Arguments
    ///
    /// * `xtce`   - The document's file, beside this crate's sources or
    ///              in the examples
    /// * `script` - The script
    /// * `input`  - What it reads
    ///
    /// # Returns
    ///
    /// What it sent, and what it printed, logged to a file.
    fn run_logged(
        xtce: &Path,
        script: &str,
        input: &[u8],
    ) -> (Vec<u8>, String) {
        run_logged_with(xtce, script, input, None)
    }

    /// Run a script with an XTCE document on datagrams, which a peer sends
    /// before it runs, over a pair of UDP sockets on the loopback.
    ///
    /// # Arguments
    ///
    /// * `xtce`      - The document's file, beside this crate's sources
    /// * `script`    - The script
    /// * `datagrams` - What the peer sends, each a datagram
    ///
    /// # Returns
    ///
    /// What it printed, logged to a file.
    fn run_logged_datagrams(
        xtce: &Path,
        script: &str,
        datagrams: &[&[u8]],
    ) -> String {
        use std::os::unix::io::AsRawFd;
        let a = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
        let b = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
        a.connect(b.local_addr().unwrap()).unwrap();
        b.connect(a.local_addr().unwrap()).unwrap();
        for d in datagrams {
            b.send(d).unwrap();
        }
        let dir =
            TestDir::new(format!("libexpectb-xtce-dgram-{}", script.len()));
        let l = dir.join("log");
        let io = crate::io::open("fd", &[&a.as_raw_fd().to_string()]).unwrap();
        run_with_xtce(xtce, &logging(script, &l), io, RunOptions::default())
            .unwrap_or_else(|e| panic!("{}", e));
        read_log(&l)
    }

    /// Compile a script with an XTCE document and run it on an I/O
    /// object, as these tests do. The test binary has no counting
    /// allocator, so the run can't be checked.
    ///
    /// # Arguments
    ///
    /// * `xtce`    - The document's file
    /// * `script`  - The script
    /// * `io`      - The I/O object
    /// * `options` - The settings
    ///
    /// # Errors
    ///
    /// Returns the message of a script that doesn't compile or fails.
    fn run_with_xtce(
        xtce: &std::path::Path,
        script: &str,
        io: Box<dyn crate::io::Io>,
        options: RunOptions,
    ) -> Result<(), String> {
        let doc = test_doc(&std::fs::read(xtce).unwrap()).unwrap();
        let script = Script::compile(
            script,
            &CompileOptions::default(),
            &Functions::builtin(),
            &[],
            Some(&doc),
        )
        .map_err(|e| e.to_string())?;
        let options = RunOptions {
            check_allocation: false,
            ..options
        };
        script
            .run(io, &options, None, false)
            .map(|_| ())
            .map_err(|e| e.to_string())
    }

    /// Put before a script what makes it print to a log file and not to
    /// standard output.
    ///
    /// # Arguments
    ///
    /// * `script` - The script
    /// * `log`    - The log file
    ///
    /// # Returns
    ///
    /// The script that logs.
    fn logging(script: &str, log: &std::path::Path) -> String {
        format!(
            "config log_user = false; config log_file = \"{}\"; {}",
            log.display(),
            script
        )
    }

    /// Read what a script logged.
    ///
    /// # Arguments
    ///
    /// * `log` - The log file
    ///
    /// # Returns
    ///
    /// What it holds, or nothing if there is none.
    fn read_log(log: &std::path::Path) -> String {
        String::from_utf8_lossy(&std::fs::read(log).unwrap_or_default())
            .into_owned()
    }

    /// Run a script with an XTCE document on bytes read from a file, as
    /// run_logged() does, reading at most so many bytes at a time.
    ///
    /// # Arguments
    ///
    /// * `xtce`      - The document's file
    /// * `script`    - The script
    /// * `input`     - What it reads
    /// * `read_size` - The most a read gives, or None for the default
    ///
    /// # Returns
    ///
    /// What it sent, and what it printed, logged to a file.
    fn run_logged_with(
        xtce: &Path,
        script: &str,
        input: &[u8],
        read_size: Option<usize>,
    ) -> (Vec<u8>, String) {
        let dir = TestDir::new(format!("libexpectb-xtce-{}", script.len()));
        let (i, o, l) = (dir.file("in"), dir.file("out"), dir.join("log"));
        std::fs::write(&i, input).unwrap();
        let io = crate::io::open("file", &[&i, &o]).unwrap();
        let options = RunOptions {
            read_size,
            ..RunOptions::default()
        };
        run_with_xtce(xtce, &logging(script, &l), io, options)
            .unwrap_or_else(|e| panic!("{}", e));
        (std::fs::read(&o).unwrap(), read_log(&l))
    }

    #[test]
    fn test_printing_containers() {
        // A value of a container's type is printed with its fields, and
        // one that isn't the container as it is
        let (_, logged) = run_logged(
            &examples().join("ping/icmp.xtce"),
            "$r: /ICMP/V4/EchoReply = expect within 1; println $r; \
             $t: /ICMP/V4/EchoReply = expect within 1; println $t;",
            &[
                0, 0, 0xab, 0xcd, 0x12, 0x34, 0, 7, 1, 2, 3, 4, 5, 6, 7, 8, 9,
                10, 11, 12, 13, 14, 15, 16,
            ],
        );
        assert!(
            logged.contains(
                "EchoReply { Type: 0, Code: 0, Checksum: 43981, \
                 Identifier: 4660, SequenceNumber: 7, Data: 0x[01 02 03 04 \
                 05 06 07 08 09 0a 0b 0c 0d 0e 0f 10] }\n"
            ),
            "{}",
            logged
        );
        assert!(logged.contains("eof 0x[]\n"), "{}", logged);
    }

    #[test]
    fn test_whole_values() {
        // Arrays and aggregates set, read, built and printed whole
        let types =
            PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("xtce/types.xtce");
        let (sent, logged) = run_logged(
            &types,
            "${/T/Mode} = 2; ${/T/Name} = \"abcd\"; \
             ${/T/Att} = { x = 1; y = 2; }; ${/T/Arr} = [3, 4, 5]; \
             $a = ${/T/Arr}; send $a[2] as u8; println ${/T/Att}; \
             println ${/T/Arr}; $r = pack ${/T/Rec}; send $r; \
             $v: /T/Rec = { Mode = 1; Name = \"wxyz\"; \
                 Att = { x = 7; y = 8; }; Arr = $a; }; \
             send $v; send $v.Arr[1] as u8; println $v;",
            b"",
        );
        assert_eq!(
            sent,
            b"\x05\x02abcd\x00\x01\x00\x02\x00\x03\x00\x04\x00\x05\
              \x01wxyz\x00\x07\x00\x08\x00\x03\x00\x04\x00\x05\x04"
        );
        assert!(logged.contains("{ x: 1, y: 2 }\n"), "{}", logged);
        assert!(logged.contains("[3, 4, 5]\n"), "{}", logged);
        assert!(
            logged.contains(
                "Rec { Mode: 1, Name: 0x[77 78 79 7a], \
                 Att: { x: 7, y: 8 }, Arr: [3, 4, 5] }\n"
            ),
            "{}",
            logged
        );
    }

    #[test]
    fn test_packets() {
        // Packets back to back on a stream, each matched from the start of
        // what is left with ^, and read: an 11-bit APID, signed, little-
        // endian, float and boolean fields, and a CRC; then one whose
        // 8-bit boolean holds 0xff, which doesn't decode under
        // unlisted-enum:runtime-error; then one whose CRC is wrong, which
        // isn't the container
        let packets =
            PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("xtce/packets.xtce");
        let (sent, logged) = run_logged(
            &packets,
            "space_system ${/S} { \
                 $c: Checked = { Spare = 0; Length = 4; Value = 0x1234; }; \
                 send $c; \
                 $n = 0; \
                 loop { \
                     match within 1 { \
                         try($h) ^ ${Hk} { println \"Hk \" $h.APID \" \" \
                             $h.Temp \" \" $h.Uptime \" \" $h.Volts \" \" \
                             $h.Heater; } \
                         try($k) ^ ${Checked} { println \"Checked \" \
                             $k.Value \" \" $k.Length \" \" $k.Crc; } \
                     } \
                     $n += 1; \
                     if $n == 3 { break; } \
                 } \
                 $b: Checked = expect within 1; \
                 if $b == nomatch { println \"bad CRC\"; } \
             }",
            &[
                0x00, 0x03, 0x00, 0x04, 0x12, 0x34, 0x2f, 0xc4, // Checked
                0x00, 0x01, 0x00, 0x0b, 0xff, 0xf4, 0x04, 0x03, 0x02, 0x01,
                0x40, 0x50, 0x00, 0x00, 0x01, // Hk, Heater 1
                0x00, 0x01, 0x00, 0x0b, 0x00, 0x07, 0x01, 0x00, 0x00, 0x00,
                0xbf, 0xc0, 0x00, 0x00, 0xff, // Hk, Heater 0xff
                0x00, 0x03, 0x00, 0x04, 0x12, 0x34, 0x00, 0x00, // bad CRC
            ],
        );
        // What the script built is what came first
        assert_eq!(sent, [0x00, 0x03, 0x00, 0x04, 0x12, 0x34, 0x2f, 0xc4]);
        assert_eq!(
            logged,
            "Checked 4660 4 12228\nHk 1 -12 16909060 3.25 true\nbad CRC\n"
        );
    }

    #[test]
    fn test_booleans_kept_raw_are_refused() {
        // Under unlisted-enum:accept, tcs-xtce keeps an 8-bit boolean's raw
        // value other than 0 and 1 as an integer, which a script can't
        // take: a boolean is true or false in it
        let packets =
            PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("xtce/packets.xtce");
        let text = std::fs::read(&packets).unwrap();
        let options =
            XtceReadOptions::new(&[TEST_READINGS, "unlisted-enum:accept"], &[])
                .unwrap();
        let codec =
            XtceDoc::read_all_with(&[("packets.xtce", &text)], &options)
                .unwrap()
                .codec();
        let e = compile_with_xtce(
            "$h = ${/S/Heater};",
            &CompileOptions::default(),
            &Functions::builtin(),
            &[],
            Some(&codec),
        )
        .err()
        .expect("a boolean kept raw compiles")
        .to_string();
        assert!(
            e.contains("a boolean held in 8 bits")
                && e.contains("give unlisted-enum:runtime-error"),
            "{}",
            e
        );
    }

    #[test]
    fn test_match_packet_that_doesnt_decode() {
        // A packet that matches a container's pattern but doesn't decode,
        // as one whose CRC is wrong, doesn't run its try: its bytes are
        // taken and otherwise runs with them, and the packet after it is
        // matched; an assigned match is nomatch
        let packets =
            PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("xtce/packets.xtce");
        let bad = [0x00, 0x03, 0x00, 0x04, 0x12, 0x34, 0x00, 0x00];
        let good = [0x00, 0x03, 0x00, 0x04, 0x12, 0x34, 0x2f, 0xc4];
        let mut input = bad.to_vec();
        input.extend(good);
        input.extend(bad);
        input.extend(bad);
        let (_, logged) = run_logged(
            &packets,
            "space_system ${/S} { \
                 loop { \
                     match within 1 { \
                         try($k) ^ ${Checked} { println \"Checked \" \
                             $k.Value; break; } \
                         otherwise($o) { println \"otherwise \" $o; } \
                     } \
                 } \
                 $m = match within 1 { \
                     try($k) ^ ${Checked} { println \"ran\"; } \
                 } \
                 println $m; \
                 $x = expect within 1 ^ ${Checked}; \
                 println $x; \
             }",
            &input,
        );
        assert_eq!(
            logged,
            "otherwise nomatch 0x[00 03 00 04 12 34 00 00]\n\
             Checked 4660\n\
             nomatch 0x[00 03 00 04 12 34 00 00]\n\
             nomatch 0x[00 03 00 04 12 34 00 00]\n"
        );
        // A bare expect of the container fails on it, as on any pattern
        // that doesn't match
        let codec =
            test_doc(&std::fs::read(&packets).unwrap()).unwrap().codec();
        let compiled = compile_with_xtce(
            "expect within 1 ^ ${/S/Checked};",
            &CompileOptions::default(),
            &Functions::builtin(),
            &[],
            Some(&codec),
        )
        .unwrap_or_else(|e| panic!("{}", e));
        let dir = TestDir::new(format!(
            "libexpectb-xtce-bare-{}",
            std::process::id()
        ));
        let (i, o) = (dir.join("in"), dir.join("out"));
        std::fs::write(&i, bad).unwrap();
        let io = crate::io::open(
            "file",
            &[i.to_str().unwrap(), o.to_str().unwrap()],
        )
        .unwrap();
        let options = RunOptions {
            check_allocation: false,
            log_user: false,
            ..RunOptions::default()
        };
        let mut expectb = Expectb::new(io, compiled.cmds, &options).unwrap();
        expectb.set_xtce(Box::new(codec));
        let e = expectb.execute().unwrap_err().to_string();
        assert!(e.contains("Expected ^ ${/S/Checked}"), "{}", e);
    }

    #[test]
    fn test_varying_on_a_stream() {
        // Packets whose size varies, back to back with one of fixed size,
        // each matched by its prefix and then read whole, however the
        // reads split them; then one the input ends inside
        let packets =
            PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("xtce/packets.xtce");
        let hello =
            [0x00, 0x02, 0x00, 0x06, 0x05, b'h', b'e', b'l', b'l', b'o'];
        let empty = [0x00, 0x02, 0x00, 0x01, 0x00];
        let hk = [
            0x00, 0x01, 0x00, 0x0b, 0xff, 0xf4, 0x04, 0x03, 0x02, 0x01, 0x40,
            0x50, 0x00, 0x00, 0x01,
        ];
        let mut input = hello.to_vec();
        input.extend(hk);
        input.extend(empty);
        input.extend(&hello[..7]);
        let script = "space_system ${/S} { \
                 loop { \
                     match within 1 { \
                         try($e) ^ ${Event} { println \"Event [\" \
                             text($e.Note) \"]\"; } \
                         try($h) ^ ${Hk} { println \"Hk \" $h.Temp; } \
                         eof($x) { println \"eof \" $x; break; } \
                         timeout { println \"timeout\"; break; } \
                     } \
                 } \
             }";
        let want = "Event [hello]\nHk -12\nEvent []\n\
                    eof eof 0x[00 02 00 06 05 68 65]\n";
        for read_size in [None, Some(3)] {
            let (_, logged) =
                run_logged_with(&packets, script, &input, read_size);
            assert_eq!(logged, want, "reads of {:?}", read_size);
        }
        // A packet longer than the command keeps is overrun
        let (_, logged) = run_logged(
            &packets,
            "space_system ${/S} { $e: Event = expect within 1 max 6; \
             println $e; }",
            &hello,
        );
        assert!(logged.starts_with("overrun "), "{}", logged);
    }

    #[test]
    fn test_varying_on_datagrams() {
        // A datagram is one packet: its measured length must be its own
        let packets =
            PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("xtce/packets.xtce");
        let hello: &[u8] =
            &[0x00, 0x02, 0x00, 0x06, 0x05, b'h', b'e', b'l', b'l', b'o'];
        let longer: &[u8] = &[0x00, 0x02, 0x00, 0x01, 0x00, 0x99];
        let short: &[u8] = &[0x00, 0x02, 0x00, 0x06, 0x05, b'h'];
        let logged = run_logged_datagrams(
            &packets,
            "space_system ${/S} { loop { \
                 $e: Event = expect within 1; \
                 if $e == timeout { break; } \
                 if $e == nomatch { println \"nomatch\"; } \
                 else { println \"Event [\" text($e.Note) \"]\"; } \
             } }",
            &[hello, longer, short],
        );
        assert_eq!(logged, "Event [hello]\nnomatch\nnomatch\n");
    }

    #[test]
    fn test_packet_patterns() {
        // The bits a container's pattern fixes are those the XTCE fixes:
        // a CRC, a float and a boolean, which any value but 0 makes true,
        // are free, as the spare bits are, and so is the length, an
        // ordinary field, as standard XTCE can't mark one as the packet's
        let packets =
            PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("xtce/packets.xtce");
        let codec =
            test_doc(&std::fs::read(&packets).unwrap()).unwrap().codec();
        let (checked, _) = codec.container(None, "/S/Checked").unwrap();
        let pattern = codec.pattern(checked).unwrap();
        assert_eq!(pattern[..4], [(0, 0x07), (3, 0xff), (0, 0), (0, 0)]);
        assert!(pattern[4..].iter().all(|(_, mask)| *mask == 0));
        let (hk, _) = codec.container(None, "/S/Hk").unwrap();
        let pattern = codec.pattern(hk).unwrap();
        assert_eq!(pattern[..4], [(0, 0x07), (1, 0xff), (0, 0), (0, 0)]);
        assert!(pattern[4..].iter().all(|(_, mask)| *mask == 0));
        // A container whose size another field gives can't be one, and
        // the error says which field
        let (event, _) = codec.container(None, "/S/Event").unwrap();
        let e = codec.pattern(event).unwrap_err();
        assert!(e.contains("/S/Note"), "{}", e);
        // Its prefix is the five bytes before the note: the spare bits,
        // the length and the note's size free, and the APID fixed
        assert_eq!(
            codec
                .prefix(event)
                .unwrap()
                .iter()
                .map(|(_, mask)| *mask)
                .collect::<Vec<u8>>(),
            [0x07, 0xff, 0, 0, 0]
        );
        assert_eq!(codec.prefix(event).unwrap()[1].0, 0x02);
    }

    #[test]
    fn test_failed_decode_names_field() {
        // A packet that isn't the container gives an error naming the
        // field it failed in, as the codec reports it, both from the codec
        // and when it ends a script
        let packets =
            PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("xtce/packets.xtce");
        let mut codec =
            test_doc(&std::fs::read(&packets).unwrap()).unwrap().codec();
        let (checked, _) = codec.container(None, "/S/Checked").unwrap();
        let bad = [0x00, 0x03, 0x00, 0x04, 0x12, 0x34, 0x00, 0x00];
        let e = codec.check(checked, &bad).unwrap_err();
        assert!(e.as_str().contains("Crc"), "{}", e);
        let compiled = compile_with_xtce(
            "unpack ${/S/Checked} 0x[00 03 00 04 12 34 00 00];",
            &CompileOptions::default(),
            &Functions::builtin(),
            &[],
            Some(&codec),
        )
        .unwrap_or_else(|e| panic!("{}", e));
        let dir = TestDir::new(format!(
            "libexpectb-xtce-names-{}",
            std::process::id()
        ));
        let (i, o) = (dir.join("in"), dir.join("out"));
        std::fs::write(&i, b"").unwrap();
        let io = crate::io::open(
            "file",
            &[i.to_str().unwrap(), o.to_str().unwrap()],
        )
        .unwrap();
        let options = RunOptions {
            check_allocation: false,
            ..RunOptions::default()
        };
        let mut expectb = Expectb::new(io, compiled.cmds, &options).unwrap();
        expectb.set_xtce(Box::new(codec));
        let e = expectb.execute().unwrap_err().to_string();
        assert!(e.contains("Crc"), "{}", e);
    }

    #[test]
    fn test_xtce_error_holds_text() {
        // Text that fits is kept whole; longer text is cut at a
        // character's start, never inside one
        assert_eq!(XtceError::new("Crc: bad").as_str(), "Crc: bad");
        let long = "é".repeat(100);
        let cut = XtceError::new(&long);
        assert!(cut.as_str().len() <= crate::xtce::XTCE_ERROR_MAX);
        assert!(long.starts_with(cut.as_str()));
        assert!(!cut.as_str().is_empty());
    }

    #[test]
    fn test_searching_containers_warn() {
        // A match with more than one container, any of which searches,
        // is warned of; with each anchored by ^, or with one alone, it
        // isn't
        let packets =
            PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("xtce/packets.xtce");
        let codec =
            test_doc(&std::fs::read(&packets).unwrap()).unwrap().codec();
        let warnings = |tries: &str| {
            compile_with_xtce(
                &format!(
                    "space_system ${{/S}} {{\nmatch {{ {} timeout {{ }} }}\n}}",
                    tries
                ),
                &CompileOptions::default(),
                &Functions::builtin(),
                &[],
                Some(&codec),
            )
            .unwrap_or_else(|e| panic!("{}", e))
            .warnings
        };
        let warned = warnings("try($h) ${Hk} { } try($k) ^ ${Checked} { }");
        assert_eq!(warned.len(), 1, "{:?}", warned);
        assert!(warned[0].starts_with("line 2: warning:"), "{}", warned[0]);
        assert!(warned[0].contains("2 tries of XTCE containers, 1 of"));
        assert!(warned[0].contains("^ ${C}"), "{}", warned[0]);
        for quiet in [
            "try($h) ^ ${Hk} { } try($k) ^ ${Checked} { }",
            "try($h) ${Hk} { }",
            "try($h) ${Hk} { } try($k) 0x[00 03] { }",
        ] {
            assert!(warnings(quiet).is_empty(), "{}", quiet);
        }
    }

    #[test]
    fn test_whole_value_errors() {
        // An aggregate isn't a value, and an array is set from an array
        // of as many
        let types =
            PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("xtce/types.xtce");
        let codec = test_doc(&std::fs::read(&types).unwrap()).unwrap().codec();
        for (script, message) in [
            ("$a = ${/T/Att};", "isn't a value"),
            ("${/T/Att} = 1;", "set by its members"),
            ("${/T/Arr} = [1, 2];", "[u16be; 3]"),
        ] {
            let e = compile_with_xtce(
                script,
                &CompileOptions::default(),
                &Functions::builtin(),
                &[],
                Some(&codec),
            )
            .err()
            .unwrap_or_else(|| panic!("{} compiles", script))
            .to_string();
            assert!(e.contains(message), "{}: {}", script, e);
        }
    }

    /// Compile and run a script with typed.xtce's parameter types, on a
    /// file, giving what it sent.
    ///
    /// # Arguments
    ///
    /// * `script` - The script
    ///
    /// # Returns
    ///
    /// What it sent.
    ///
    /// # Errors
    ///
    /// Returns the message of a script that doesn't compile or fails.
    fn run_typed(script: &str) -> Result<Vec<u8>, String> {
        run_typed_on(script, b"")
    }

    /// Run a script with typed.xtce on a file, as run_typed does, the
    /// file holding some input.
    ///
    /// # Arguments
    ///
    /// * `script` - The script
    /// * `input`  - What the file holds
    ///
    /// # Returns
    ///
    /// What the script sent.
    ///
    /// # Errors
    ///
    /// Returns the script's error.
    fn run_typed_on(script: &str, input: &[u8]) -> Result<Vec<u8>, String> {
        let typed =
            PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("xtce/typed.xtce");
        let dir =
            TestDir::new(format!("libexpectb-xtce-typed-{}", script.len()));
        let (i, o) = (dir.file("in"), dir.file("out"));
        std::fs::write(&i, input).unwrap();
        let io = crate::io::open("file", &[&i, &o]).unwrap();
        let options = RunOptions {
            log_user: false,
            ..RunOptions::default()
        };
        run_with_xtce(&typed, script, io, options)?;
        Ok(std::fs::read(&o).unwrap())
    }

    #[test]
    fn test_parameter_types() {
        // A name declared with a parameter type holds a value of it, sent
        // as the type encodes it, and keeps the type when assigned again
        let sent = run_typed(
            "$c: /SC/CountType = 42; send $c; $c = $c + 1; send $c; \
             $t: /SC/TempType = 1.5; send $t; \
             $m: /SC/ModeType = 2; send $m; \
             $n: /SC/NameType = \"abcd\"; send $n; \
             $a: /SC/ArrType = [1, 2, 3]; send $a; \
             space_system ${/SC/Tlm} { $l: LevelType = -2; send $l; } \
             $i = $c as i32; if $i == 43 { send \"ok\"; } \
             $u = 7 as /SC/CountType; send $u; \
             space_system ${/SC/Tlm} { $v = 5 as LevelType; send $v; } \
             $w = ($u as /SC/CountType / 2) as u8; send $w;",
        )
        .unwrap();
        let mut want = vec![0, 42, 0, 43];
        want.extend(1.5f64.to_be_bytes());
        want.extend([2]);
        want.extend(b"abcd");
        want.extend([0, 1, 0, 2, 0, 3, 0xfe]);
        want.extend(b"ok");
        want.extend([0, 7, 5, 3]);
        assert_eq!(sent, want);
        // A parameter of a procedure may have one too, which its argument
        // is given
        let sent = run_typed(
            "fn f($c: /SC/CountType) -> u16be { return $c + 1; } \
             $r = call f(41); send $r;",
        )
        .unwrap();
        assert_eq!(sent, vec![0, 42]);
        // A constant that isn't a value of the type is a parse error
        for (script, message) in [
            ("$c: /SC/CountType = 101;", "isn't one of /SC/CountType"),
            // One outside what the type is held as overflows it, found now
            // for a name declared with the type and for a parameter of it
            (
                "$c: /SC/CountType = 70000;",
                "70000 doesn't fit in a u16be; this overflow was found",
            ),
            ("${/SC/Count} = 70000;", "70000 doesn't fit in a u16be"),
            ("$m: /SC/ModeType = 3;", "isn't one of /SC/ModeType"),
            ("$x: /SC/AttType = 1;", "aggregate type isn't a value"),
            ("$x: /SC/NoSuchType = 1;", "neither an XTCE container"),
            ("$x = 1 as /SC/NoSuchType;", "/SC/NoSuchType"),
            ("$x = 1 as /SC/ArrType;", "as gives a number or bytes"),
            // One outside what the type is held as isn't wrapped into it:
            // 65636 would wrap to 100, which is one of it
            (
                "$x = 65636 as /SC/CountType;",
                "65636 doesn't fit in a u16be",
            ),
            ("$x = -1 as /SC/CountType;", "-1 doesn't fit in a u16be"),
            ("$c: /SC/CountType = \"a\";", "can't be given the type"),
        ] {
            let e = run_typed(script).expect_err(script);
            assert!(e.contains(message), "{}: {}", script, e);
        }
        // One worked out as the script runs is checked then, whether it is
        // given the type or assigned to a name declared with it
        for (script, message) in [
            ("$c: /SC/CountType = 100; $c = $c + 1;", "isn't a value of"),
            (
                "$x = 101; $c: /SC/CountType = $x as u16be;",
                "isn't a value of",
            ),
            (
                "$a: /SC/ArrType = [1, 2, 3]; $a = [1, 200, 3];",
                "isn't a value of",
            ),
            ("$n: /SC/NameType = \"abcd\" \"e\";", "isn't a value of"),
            ("$x = 200; $y = $x as /SC/CountType;", "isn't one of it"),
            (
                "$x = 65636; $y = $x as /SC/CountType;",
                "65636 doesn't fit in a u16be",
            ),
            (
                "$x = 65636.5; $y = $x as /SC/CountType;",
                "doesn't fit in a u16be",
            ),
            (
                "fn f($c: /SC/CountType) { send $c; } call f(101);",
                "isn't a value of",
            ),
        ] {
            let e = run_typed(script).expect_err(script);
            assert!(e.contains(message), "{}: {}", script, e);
        }
    }

    #[test]
    fn test_arrays_of_aggregates() {
        // An array of aggregates is set and read by element and member,
        // and an element whole by its members
        let sent = run_typed(
            "${/SC/Atts[0]} = { x = 1; y = 2; }; \
             ${/SC/Atts[1].x} = 3; ${/SC/Atts[1].y} = 4; \
             send ${/SC/Atts[0].y} ${/SC/Atts[1].x};",
        )
        .unwrap();
        assert_eq!(sent, vec![0, 2, 0, 3]);
    }

    /// Wrap the inside of a SpaceSystem in a whole XTCE document.
    ///
    /// # Arguments
    ///
    /// * `inside` - What the SpaceSystem holds
    ///
    /// # Returns
    ///
    /// The document.
    fn space_system(inside: &str) -> String {
        format!(
            "<SpaceSystem xmlns=\"http://www.omg.org/spec/XTCE/20250214\" \
             name=\"SC\">\n{}</SpaceSystem>\n",
            inside
        )
    }

    #[test]
    fn test_boolean_values_are_true_or_false() {
        // A boolean's value as text isn't taken, however it is asked for
        for readings in [
            &["boolean-value:string"][..],
            &["unlisted-enum:runtime-error,boolean-value:string"][..],
            &["boolean-value:boolean", "boolean-value:string"][..],
        ] {
            let error = XtceReadOptions::new(readings, &[])
                .err()
                .unwrap_or_else(|| panic!("{:?} taken", readings));
            assert!(
                error.starts_with("--resolve-open: boolean-value:string "),
                "{}",
                error
            );
            assert!(error.contains("give boolean-value:boolean"), "{}", error);
        }
        // The reading as true or false is taken, and so is tcs-xtce 0's,
        // which is it, and a later reading replaces an earlier one
        for readings in [
            &["boolean-value:boolean"][..],
            &["all:tcsxtce-0"][..],
            &["boolean-value:string", "boolean-value:boolean"][..],
        ] {
            assert!(
                XtceReadOptions::new(readings, &[]).is_ok(),
                "{:?}",
                readings
            );
        }
    }

    #[test]
    fn test_tcsxtce_refuses_active_parts_too() {
        // expectb uses tcs-xtce built without its behaviour feature, so
        // that tcs-xtce refuses active parts too, and evaluates none
        let text = space_system(
            "<TelemetryMetaData>\n<AlgorithmSet>\
             <CustomAlgorithm name=\"A\"/></AlgorithmSet>\
             </TelemetryMetaData>\n",
        );
        let error = Mission::read_from_with(
            [("test.xtce", text.as_bytes())],
            &Resolutions::default(),
        )
        .expect_err("tcs-xtce read an AlgorithmSet");
        assert!(matches!(error, MissionError::Unsupported(_)), "{}", error);
        let error = read_error(error);
        assert_eq!((error.line, error.column), (3, 1));
        assert!(error.message.contains("<AlgorithmSet>"), "{}", error);
    }

    #[test]
    fn test_active_parts_refused() {
        // Each active part is refused, named with where it starts
        let calibrated = "<TelemetryMetaData><ParameterTypeSet>\n\
             <FloatParameterType name=\"T\">\
             <IntegerDataEncoding sizeInBits=\"8\">\n  <DefaultCalibrator>\
             <PolynomialCalibrator><Term coefficient=\"2\" exponent=\"1\"/>\
             </PolynomialCalibrator></DefaultCalibrator>\
             </IntegerDataEncoding></FloatParameterType>\
             </ParameterTypeSet></TelemetryMetaData>\n";
        let alarmed = "<TelemetryMetaData><ParameterTypeSet>\n\
             <IntegerParameterType name=\"T\"><IntegerDataEncoding/>\
             <DefaultAlarm><StaticAlarmRanges>\
             <WarningRange maxInclusive=\"10\"/></StaticAlarmRanges>\
             </DefaultAlarm></IntegerParameterType>\
             </ParameterTypeSet></TelemetryMetaData>\n";
        let algorithm = "<TelemetryMetaData>\n<AlgorithmSet>\
             <CustomAlgorithm name=\"A\"/></AlgorithmSet>\
             </TelemetryMetaData>\n";
        let verified = "<CommandMetaData><MetaCommandSet>\n\
             <MetaCommand name=\"C\"><VerifierSet/></MetaCommand>\
             </MetaCommandSet></CommandMetaData>\n";
        for (inside, at) in [
            (
                calibrated,
                "test.xtce: 4:3: <DefaultCalibrator> holds calibrators",
            ),
            (alarmed, "test.xtce: 3:54: <DefaultAlarm> holds alarms"),
            (algorithm, "test.xtce: 3:1: <AlgorithmSet> holds algorithms"),
            (verified, "test.xtce: 3:23: <VerifierSet> holds verifiers"),
        ] {
            let error =
                XtceDoc::read("test.xtce", space_system(inside).as_bytes())
                    .err()
                    .expect(inside);
            assert_eq!(error.kind, XtceReadKind::Unsupported);
            assert_eq!(error.document, Some(0));
            let error = error.message;
            assert!(error.starts_with(at), "{}", error);
            assert!(
                error.contains("which expectb doesn't support"),
                "{}",
                error
            );
        }
        // Algorithms inside other elements are found by their names: a
        // stream's, and a Checksum's
        for tag in [
            "DecodingAlgorithm",
            "EncodingAlgorithm",
            "InputAlgorithm",
            "InvertAlgorithm",
        ] {
            let inside = format!(
                "<TelemetryMetaData>\n<{tag} name=\"A\"/>\
                 </TelemetryMetaData>\n"
            );
            let error =
                XtceDoc::read("test.xtce", space_system(&inside).as_bytes())
                    .err()
                    .expect(tag);
            assert_eq!(error.kind, XtceReadKind::Unsupported, "{}", tag);
            let at = format!("test.xtce: 3:1: <{tag}> holds algorithms");
            assert!(error.message.starts_with(&at), "{}", error.message);
        }
        // A byte order mark doesn't move the place given
        let mut text = vec![0xef, 0xbb, 0xbf];
        text.extend_from_slice(space_system(algorithm).as_bytes());
        let error = XtceDoc::read("test.xtce", &text).err().unwrap();
        assert_eq!((error.line, error.column), (3, 1));
        let error = error.message;
        assert!(
            error.starts_with("test.xtce: 3:1: <AlgorithmSet>"),
            "{}",
            error
        );
        // The document is named, and its place among several given
        let plain = space_system("");
        let active = space_system(verified);
        let error = XtceDoc::read_all(&[
            ("plain.xtce", plain.as_bytes()),
            ("active.xtce", active.as_bytes()),
        ])
        .err()
        .unwrap();
        assert_eq!(error.document, Some(1));
        let error = error.message;
        assert!(
            error.starts_with("active.xtce: 3:23: <VerifierSet>"),
            "{}",
            error
        );
        // One that stops being well-formed before its active parts is
        // refused as reading it refuses it
        let broken = space_system(&format!("<A></B>{}", algorithm));
        let error =
            XtceDoc::read("test.xtce", broken.as_bytes()).err().unwrap();
        assert_eq!(error.kind, XtceReadKind::Read);
        assert_eq!(error.document, Some(0));
        assert!(error.message.starts_with("test.xtce: "), "{}", error);
        assert!(!error.message.contains("<AlgorithmSet>"), "{}", error);
        // tcs-xtce's own errors give the document and the place, here in
        // the second of two documents
        let error = XtceDoc::read_all(&[
            ("plain.xtce", plain.as_bytes()),
            ("broken.xtce", broken.as_bytes()),
        ])
        .err()
        .unwrap();
        assert_eq!(error.kind, XtceReadKind::Read);
        assert_eq!(error.document, Some(1));
        assert_eq!((error.line, error.column), (2, 1));
        assert!(error.message.starts_with("broken.xtce: 2:1: "), "{}", error);
        let unknown = space_system(
            "<TelemetryMetaData><ParameterSet>\n  \
             <Parameter name=\"P\" parameterTypeRef=\"Nope\"/>\
             </ParameterSet></TelemetryMetaData>\n",
        );
        let error = XtceDoc::read("unknown.xtce", unknown.as_bytes())
            .err()
            .unwrap();
        assert_eq!(error.kind, XtceReadKind::Invalid);
        assert_eq!(error.document, Some(0));
        assert_eq!((error.line, error.column), (3, 3));
        assert!(
            error.message.contains("unknown.xtce: 3:3: unresolved"),
            "{}",
            error
        );
    }

    #[test]
    fn test_setting_structures() {
        // config slow and config human have the members of the aggregate
        // types expectb.xtce defines, in the same order
        let xtce = std::fs::read(
            PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("xtce/expectb.xtce"),
        )
        .unwrap();
        let codec = test_doc(&xtce).unwrap().codec();
        for (path, names) in [
            ("/expectb/slow", crate::cmd::SLOW_MEMBERS),
            ("/expectb/human", crate::cmd::HUMAN_MEMBERS),
        ] {
            let (_, ty) = codec.parameter(None, path).unwrap();
            let XtceType::Aggregate(id) = ty else {
                panic!("{} isn't an aggregate", path);
            };
            let members = codec.members(id).unwrap();
            let got: Vec<&str> =
                members.iter().map(|(n, _)| n.as_str()).collect();
            assert_eq!(got, names, "{}", path);
            assert!(members.iter().all(|(_, t)| matches!(t, XtceType::Num(_))));
        }
    }

    #[test]
    fn test_script_with_xtce_on_threads() {
        // A script with XTCE is shared by several threads, whose runs take
        // turns, each seeing the parameter values the run before left:
        // each sends a count, starting at its initial value, and adds one
        // to it, so that the four runs send 0, 1, 2 and 3 between them
        let xtce = r#"<?xml version="1.0" encoding="UTF-8"?>
<SpaceSystem xmlns="http://www.omg.org/spec/XTCE/20250214" name="T">
  <TelemetryMetaData>
    <ParameterTypeSet>
      <IntegerParameterType name="U8" signed="false" initialValue="0">
        <IntegerDataEncoding sizeInBits="8"/>
      </IntegerParameterType>
    </ParameterTypeSet>
    <ParameterSet>
      <Parameter name="Count" parameterTypeRef="U8"/>
    </ParameterSet>
  </TelemetryMetaData>
</SpaceSystem>"#;
        let doc = test_doc(xtce.as_bytes()).unwrap();
        let script = std::sync::Arc::new(
            Script::compile(
                "send ${/T/Count}; ${/T/Count} = ${/T/Count} + 1;",
                &CompileOptions::default(),
                &Functions::builtin(),
                &[],
                Some(&doc),
            )
            .unwrap_or_else(|e| panic!("{}", e)),
        );
        let threads: Vec<_> = (0..4)
            .map(|k| {
                let script = script.clone();
                std::thread::spawn(move || {
                    let dir =
                        TestDir::new(format!("libexpectb-xtce-threads-{}", k));
                    let (i, o) = (dir.file("in"), dir.file("out"));
                    std::fs::write(&i, b"").unwrap();
                    let io = crate::io::open("file", &[&i, &o]).unwrap();
                    let options = RunOptions {
                        log_user: false,
                        check_allocation: false,
                        ..RunOptions::default()
                    };
                    let ending = script.run(io, &options, None, false);
                    assert!(ending.is_ok(), "{:?}", ending);
                    std::fs::read(&o).unwrap()
                })
            })
            .collect();
        let mut sent: Vec<Vec<u8>> =
            threads.into_iter().map(|t| t.join().unwrap()).collect();
        sent.sort();
        assert_eq!(sent, vec![vec![0], vec![1], vec![2], vec![3]]);
    }

    #[test]
    fn test_other_kinds() {
        // Enumerations, strings, and the members and elements of
        // aggregates and arrays, set, packed, matched and read back
        let xtce = std::fs::read(
            PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("xtce/types.xtce"),
        )
        .unwrap();
        let codec = test_doc(&xtce).unwrap().codec();
        let script = "${/T/Mode} = 2; ${/T/Name} = \"abcd\"; \
            ${/T/Att.x} = 1; ${/T/Att.y} = 2; \
            ${/T/Arr[0]} = 3; ${/T/Arr[1]} = 4; ${/T/Arr[2]} = 5; \
            $r = pack ${/T/Rec}; send $r; \
            space_system ${/T} { \
                $v: Rec = expect; \
                send $v.Mode $v.Name $v.Att.y $v.Arr[2]; \
                if ${Mode} == 2 { send \"e\"; } \
            }";
        let compiled = compile_with_xtce(
            script,
            &CompileOptions::default(),
            &Functions::builtin(),
            &[],
            Some(&codec),
        )
        .unwrap_or_else(|e| panic!("{}", e));
        let dir = TestDir::new(format!(
            "expectb-ping-xtce-kinds-{}",
            std::process::id()
        ));
        let (input, output) = (dir.join("in"), dir.join("out"));
        std::fs::write(
            &input,
            b"\x01wxyz\x00\x07\x00\x08\x00\x09\x00\x0a\x00\x0b",
        )
        .unwrap();
        let (i, o) = (input.to_str().unwrap(), output.to_str().unwrap());
        let io = crate::io::open("file", &[i, o]).unwrap();
        // The test binary has no counting allocator, so the run can't be
        // checked
        let options = RunOptions {
            check_allocation: false,
            ..RunOptions::default()
        };
        let mut expectb = Expectb::new(io, compiled.cmds, &options).unwrap();
        expectb.set_xtce(Box::new(codec));
        let ending = expectb.execute();
        drop(expectb);
        let sent = std::fs::read(&output).unwrap();
        assert!(ending.is_ok(), "{:?}", ending);
        assert_eq!(
            sent,
            b"\x02abcd\x00\x01\x00\x02\x00\x03\x00\x04\x00\x05\
              \x01wxyz\x00\x08\x00\x0be"
        );
    }
}
