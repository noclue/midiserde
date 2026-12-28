// Adapted from miniserde (`src/json/ser.rs` and `src/careful.rs`) by David Tolnay,
// licensed under Apache-2.0 OR MIT. The resumable sink is original.

use miniserde::ser::{Fragment, Map, Seq, Serialize};
use std::borrow::Cow;
use std::mem;

// Cast away lifetimes. This is required because without recursion all state
// needs to be held on the heap and that heap data structure ends up being self
// referential. The serialization logic manipulates frames on the heap in a way
// that ensures all internal references are live at the right times.
macro_rules! extend_lifetime {
    ($($cast:tt)*) => {
        extend_lifetime_impl!(() $($cast)*)
    };
}

macro_rules! extend_lifetime_impl {
    (($($expr:tt)*) as $t:ty) => {{
        let expr = $($expr)*;
        core::mem::transmute::<$t, $t>(expr)
    }};
    (($($expr:tt)*) $next:tt $($rest:tt)*) => {
        extend_lifetime_impl!(($($expr)* $next) $($rest)*)
    };
}

/// Serialize `value` to a JSON string.
///
/// Used by unit tests. Streaming bodies do not build this string.
#[cfg(test)]
pub(crate) fn to_string<T>(value: &T) -> String
where
    T: ?Sized + Serialize,
{
    // `&value` is `&&T`, which is sized and coerces to `&dyn Serialize`.
    let mut state = SerializerState::new(&value);
    let mut sink = StringSink(String::new());
    state.core.drive(&mut sink);
    sink.0
}

/// Exact UTF-8 length of the JSON `value` serializes to, with no output buffer.
pub(crate) fn serialized_len<T>(value: &T) -> u64
where
    T: ?Sized + Serialize,
{
    let mut state = SerializerState::new(&value);
    let mut sink = CountingSink(0);
    state.core.drive(&mut sink);
    sink.0
}

enum Layer<'a> {
    Seq { seq: Box<dyn Seq + 'a>, first: bool },
    Map { map: Box<dyn Map + 'a>, first: bool },
}

enum Phase<'a> {
    Init(&'a dyn Serialize),
    Fragment(Fragment<'a>),
    Str {
        s: Cow<'a, str>,
        /// Byte offset into `s`. The opening `"` has already been emitted.
        pos: usize,
        after: AfterStr<'a>,
    },
    StepStack,
    Done,
}

enum AfterStr<'a> {
    Value,
    MapKey(&'a dyn Serialize),
}

struct Spill {
    buf: [u8; 32],
    pos: u8,
    len: u8,
}

impl Spill {
    fn empty() -> Self {
        Self {
            buf: [0; 32],
            pos: 0,
            len: 0,
        }
    }

    fn is_empty(&self) -> bool {
        self.pos == self.len
    }
}

pub(crate) struct SerializerCore<'a> {
    stack: Vec<Layer<'a>>,
    phase: Phase<'a>,
}

pub(crate) struct SerializerState<'a> {
    core: SerializerCore<'a>,
    spill: Spill,
}

// After a panic in `Serialize`, this state must not be reused. `drive` takes
// `phase` with `mem::replace(..., Phase::Done)`, so a panic can leave `Done`
// with a non-empty stack. `JsonReader` poisons itself before filling, and the
// stream worker drops the state when the producer unwinds.

impl<'a> SerializerState<'a> {
    pub(crate) fn new(value: &'a dyn Serialize) -> Self {
        Self {
            core: SerializerCore {
                stack: Vec::new(),
                phase: Phase::Init(value),
            },
            spill: Spill::empty(),
        }
    }

    /// `true` once the final byte has been emitted. The final data frame
    /// itself satisfies this; callers do not need an extra empty poll.
    pub(crate) fn is_finished(&self) -> bool {
        matches!(self.core.phase, Phase::Done) && self.spill.is_empty()
    }

    /// Drain the spill, drive, then the `StepStack`-with-empty-stack → `Done`
    /// step. That final step is what makes the last byte of a value finish it
    /// on the same fill, including a fill that only drained the spill.
    fn fill<O: Out>(&mut self, mut out: O) -> O {
        if !self.spill.is_empty() {
            let available = (self.spill.len - self.spill.pos) as usize;
            let n = available.min(out.room());
            if n > 0 {
                let start = self.spill.pos as usize;
                out.put(&self.spill.buf[start..start + n]);
                self.spill.pos += u8::try_from(n).expect("spill chunk fits in u8");
            }
        }
        if out.room() > 0 {
            let mut sink = ChunkSink {
                out,
                spill: &mut self.spill,
            };
            self.core.drive(&mut sink);
            out = sink.out;
        }
        if self.spill.is_empty()
            && matches!(self.core.phase, Phase::StepStack)
            && self.core.stack.is_empty()
        {
            self.core.phase = Phase::Done;
        }
        out
    }

    /// Append at most `limit - out.len()` bytes of JSON into `out`.
    ///
    /// `out.capacity()` must be at least `limit`, and `out.len()` must be
    /// `<= limit`. The `Vec` is never reallocated.
    #[cfg(any(feature = "stream", test))]
    pub(crate) fn fill_chunk(&mut self, out: &mut Vec<u8>, limit: usize) {
        debug_assert!(out.len() <= limit && limit <= out.capacity());
        self.fill(VecOut { out, limit });
    }

    /// Write JSON into `buf`. Returns how many bytes were written.
    ///
    /// Returns `0` for a non-empty `buf` only when the value is finished. An
    /// unfinished state always has at least one more byte to produce.
    #[cfg(any(feature = "blocking", test))]
    pub(crate) fn fill_slice(&mut self, buf: &mut [u8]) -> usize {
        self.fill(SliceOut { buf, len: 0 }).len
    }
}

impl Drop for SerializerCore<'_> {
    fn drop(&mut self) {
        struct LifoDrop<'s, 'a>(&'s mut Vec<Layer<'a>>);
        impl Drop for LifoDrop<'_, '_> {
            fn drop(&mut self) {
                while self.0.pop().is_some() {}
            }
        }
        // Arm the guard before replacing `phase`: dropping a `Fragment::Seq`
        // or `Fragment::Map` held there can panic, and the stack must still
        // unwind LIFO.
        let SerializerCore { stack, phase } = self;
        let guard = LifoDrop(stack);
        *phase = Phase::Done;
        while guard.0.pop().is_some() {}
    }
}

trait Sink {
    fn is_full(&self) -> bool;
    fn remaining(&self) -> usize;
    fn write_small(&mut self, bytes: &[u8]);
    fn write_unescaped(&mut self, bytes: &[u8]);
}

/// Where [`ChunkSink`] puts bytes.
trait Out {
    fn room(&self) -> usize;
    /// `bytes.len()` must be `<= room()`.
    fn put(&mut self, bytes: &[u8]);
}

#[cfg(any(feature = "stream", test))]
struct VecOut<'a> {
    out: &'a mut Vec<u8>,
    limit: usize,
}

#[cfg(any(feature = "stream", test))]
impl Out for VecOut<'_> {
    fn room(&self) -> usize {
        self.limit - self.out.len()
    }

    fn put(&mut self, bytes: &[u8]) {
        debug_assert!(
            self.out.len() + bytes.len() <= self.limit && self.limit <= self.out.capacity()
        );
        self.out.extend_from_slice(bytes);
    }
}

#[cfg(any(feature = "blocking", test))]
struct SliceOut<'a> {
    buf: &'a mut [u8],
    len: usize,
}

#[cfg(any(feature = "blocking", test))]
impl Out for SliceOut<'_> {
    fn room(&self) -> usize {
        self.buf.len() - self.len
    }

    fn put(&mut self, bytes: &[u8]) {
        let end = self.len + bytes.len();
        self.buf[self.len..end].copy_from_slice(bytes);
        self.len = end;
    }
}

struct ChunkSink<'a, O: Out> {
    out: O,
    spill: &'a mut Spill,
}

impl<O: Out> Sink for ChunkSink<'_, O> {
    fn is_full(&self) -> bool {
        self.out.room() == 0
    }

    fn remaining(&self) -> usize {
        self.out.room()
    }

    fn write_small(&mut self, bytes: &[u8]) {
        debug_assert!(bytes.len() <= 24);
        debug_assert!(self.spill.is_empty());
        let n = bytes.len().min(self.out.room());
        if n > 0 {
            self.out.put(&bytes[..n]);
        }
        let rem = bytes.len() - n;
        if rem > 0 {
            debug_assert_eq!(self.out.room(), 0);
            self.spill.buf[..rem].copy_from_slice(&bytes[n..]);
            self.spill.pos = 0;
            self.spill.len = u8::try_from(rem).expect("spill fits in 32 bytes");
        }
    }

    fn write_unescaped(&mut self, bytes: &[u8]) {
        debug_assert!(bytes.len() <= self.out.room());
        self.out.put(bytes);
    }
}

struct CountingSink(u64);

impl Sink for CountingSink {
    fn is_full(&self) -> bool {
        false
    }

    fn remaining(&self) -> usize {
        usize::MAX
    }

    fn write_small(&mut self, bytes: &[u8]) {
        self.0 += bytes.len() as u64;
    }

    fn write_unescaped(&mut self, bytes: &[u8]) {
        self.0 += bytes.len() as u64;
    }
}

#[cfg(test)]
struct StringSink(String);

#[cfg(test)]
impl Sink for StringSink {
    fn is_full(&self) -> bool {
        false
    }

    fn remaining(&self) -> usize {
        usize::MAX
    }

    fn write_small(&mut self, bytes: &[u8]) {
        push_utf8(&mut self.0, bytes);
    }

    fn write_unescaped(&mut self, bytes: &[u8]) {
        push_utf8(&mut self.0, bytes);
    }
}

#[cfg(test)]
fn push_utf8(out: &mut String, bytes: &[u8]) {
    // `write_small` emits ASCII. `write_unescaped` emits a slice of a `str`
    // cut only on ASCII escapes, which is a UTF-8 boundary.
    out.push_str(std::str::from_utf8(bytes).expect("json sink bytes are utf-8"));
}

enum Step<'a> {
    Finished,
    /// `comma` is false for the first element.
    Value {
        comma: bool,
        frag: Fragment<'a>,
    },
    CloseSeq,
    Key {
        first: bool,
        key: Cow<'a, str>,
        value: &'a dyn Serialize,
    },
    CloseMap,
}

impl<'a> SerializerCore<'a> {
    fn drive<S: Sink>(&mut self, sink: &mut S) {
        while !sink.is_full() {
            match mem::replace(&mut self.phase, Phase::Done) {
                Phase::Init(root) => {
                    self.phase = Phase::Fragment(root.begin());
                }
                Phase::Fragment(fragment) => self.emit_fragment(sink, fragment),
                Phase::Str { s, pos, after } => self.emit_str(sink, s, pos, after),
                Phase::StepStack => {
                    if !self.step_stack(sink) {
                        break;
                    }
                }
                Phase::Done => {
                    self.phase = Phase::Done;
                    break;
                }
            }
        }
    }

    fn emit_fragment<S: Sink>(&mut self, sink: &mut S, fragment: Fragment<'a>) {
        match fragment {
            Fragment::Null => {
                sink.write_small(b"null");
                self.phase = Phase::StepStack;
            }
            Fragment::Bool(b) => {
                sink.write_small(if b { b"true" } else { b"false" });
                self.phase = Phase::StepStack;
            }
            Fragment::U64(n) => {
                let mut buf = itoa::Buffer::new();
                sink.write_small(buf.format(n).as_bytes());
                self.phase = Phase::StepStack;
            }
            Fragment::I64(n) => {
                let mut buf = itoa::Buffer::new();
                sink.write_small(buf.format(n).as_bytes());
                self.phase = Phase::StepStack;
            }
            Fragment::F64(n) => {
                if n.is_finite() {
                    let mut buf = zmij::Buffer::new();
                    sink.write_small(buf.format_finite(n).as_bytes());
                } else {
                    sink.write_small(b"null");
                }
                self.phase = Phase::StepStack;
            }
            Fragment::Str(s) => {
                sink.write_small(b"\"");
                self.phase = Phase::Str {
                    s,
                    pos: 0,
                    after: AfterStr::Value,
                };
            }
            Fragment::Seq(seq) => {
                sink.write_small(b"[");
                self.stack.push(Layer::Seq { seq, first: true });
                self.phase = Phase::StepStack;
            }
            Fragment::Map(map) => {
                sink.write_small(b"{");
                self.stack.push(Layer::Map { map, first: true });
                self.phase = Phase::StepStack;
            }
        }
    }

    fn emit_str<S: Sink>(
        &mut self,
        sink: &mut S,
        s: Cow<'a, str>,
        pos: usize,
        after: AfterStr<'a>,
    ) {
        if pos == s.len() {
            match after {
                AfterStr::Value => {
                    sink.write_small(b"\"");
                    self.phase = Phase::StepStack;
                }
                AfterStr::MapKey(value) => {
                    sink.write_small(b"\":");
                    self.phase = Phase::Fragment(value.begin());
                }
            }
            return;
        }

        let max_scan = (s.len() - pos).min(sink.remaining());
        let window = &s.as_bytes()[pos..pos + max_scan];
        let run = window
            .iter()
            .position(|&b| ESCAPE[b as usize] != 0)
            .unwrap_or(window.len());
        if run > 0 {
            sink.write_unescaped(&window[..run]);
            self.phase = Phase::Str {
                s,
                pos: pos + run,
                after,
            };
            return;
        }

        let byte = s.as_bytes()[pos];
        let (esc, n) = escape_of(byte);
        sink.write_small(&esc[..n]);
        self.phase = Phase::Str {
            s,
            pos: pos + 1,
            after,
        };
    }

    /// Returns `false` when the value is fully serialized and the drive loop
    /// should stop.
    #[allow(unsafe_code)]
    fn step_stack<S: Sink>(&mut self, sink: &mut S) -> bool {
        let step = match self.stack.last_mut() {
            None => Step::Finished,
            Some(Layer::Seq { seq, first }) => {
                // SAFETY invariant: `seq` remains on `self.stack` and is neither
                // mutated nor dropped until `next` (and all fragments derived
                // from it) finishes.
                let next = unsafe { extend_lifetime!(seq.next() as Option<&dyn Serialize>) };
                match next {
                    Some(next) => {
                        let comma = !*first;
                        *first = false;
                        Step::Value {
                            comma,
                            frag: next.begin(),
                        }
                    }
                    None => Step::CloseSeq,
                }
            }
            Some(Layer::Map { map, first }) => {
                // SAFETY invariant: `map` remains on `self.stack` and is neither
                // mutated nor dropped until `key` and `next` finish serializing.
                let entry =
                    unsafe { extend_lifetime!(map.next() as Option<(Cow<str>, &dyn Serialize)>) };
                match entry {
                    Some((key, next)) => {
                        let was_first = *first;
                        *first = false;
                        Step::Key {
                            first: was_first,
                            key,
                            value: next,
                        }
                    }
                    None => Step::CloseMap,
                }
            }
        };

        match step {
            Step::Finished => {
                self.phase = Phase::Done;
                false
            }
            Step::Value { comma, frag } => {
                if comma {
                    sink.write_small(b",");
                }
                self.phase = Phase::Fragment(frag);
                true
            }
            Step::CloseSeq => {
                self.stack.pop();
                sink.write_small(b"]");
                self.phase = Phase::StepStack;
                true
            }
            Step::Key { first, key, value } => {
                if first {
                    sink.write_small(b"\"");
                } else {
                    sink.write_small(b",\"");
                }
                self.phase = Phase::Str {
                    s: key,
                    pos: 0,
                    after: AfterStr::MapKey(value),
                };
                true
            }
            Step::CloseMap => {
                self.stack.pop();
                sink.write_small(b"}");
                self.phase = Phase::StepStack;
                true
            }
        }
    }
}

fn escape_of(byte: u8) -> ([u8; 6], usize) {
    match ESCAPE[byte as usize] {
        self::BB => (*b"\\b\0\0\0\0", 2),
        self::TT => (*b"\\t\0\0\0\0", 2),
        self::NN => (*b"\\n\0\0\0\0", 2),
        self::FF => (*b"\\f\0\0\0\0", 2),
        self::RR => (*b"\\r\0\0\0\0", 2),
        self::QU => (*b"\\\"\0\0\0\0", 2),
        self::BS => (*b"\\\\\0\0\0\0", 2),
        self::U => {
            let mut buf = *b"\\u00xx";
            buf[4] = HEX_DIGITS[(byte >> 4) as usize];
            buf[5] = HEX_DIGITS[(byte & 0xF) as usize];
            (buf, 6)
        }
        _ => unreachable!("caller checks ESCAPE"),
    }
}

const BB: u8 = b'b'; // \x08
const TT: u8 = b't'; // \x09
const NN: u8 = b'n'; // \x0A
const FF: u8 = b'f'; // \x0C
const RR: u8 = b'r'; // \x0D
const QU: u8 = b'"'; // \x22
const BS: u8 = b'\\'; // \x5C
const U: u8 = b'u'; // \x00...\x1F except the ones above

const HEX_DIGITS: &[u8; 16] = b"0123456789abcdef";

// Lookup table of escape sequences. A value of b'x' at index i means that byte
// i is escaped as "\x" in JSON. A value of 0 means that byte i is not escaped.
#[rustfmt::skip]
static ESCAPE: [u8; 256] = [
    //  1   2   3   4   5   6   7   8   9   A   B   C   D   E   F
    U,  U,  U,  U,  U,  U,  U,  U, BB, TT, NN,  U, FF, RR,  U,  U, // 0
    U,  U,  U,  U,  U,  U,  U,  U,  U,  U,  U,  U,  U,  U,  U,  U, // 1
    0,  0, QU,  0,  0,  0,  0,  0,  0,  0,  0,  0,  0,  0,  0,  0, // 2
    0,  0,  0,  0,  0,  0,  0,  0,  0,  0,  0,  0,  0,  0,  0,  0, // 3
    0,  0,  0,  0,  0,  0,  0,  0,  0,  0,  0,  0,  0,  0,  0,  0, // 4
    0,  0,  0,  0,  0,  0,  0,  0,  0,  0,  0,  0, BS,  0,  0,  0, // 5
    0,  0,  0,  0,  0,  0,  0,  0,  0,  0,  0,  0,  0,  0,  0,  0, // 6
    0,  0,  0,  0,  0,  0,  0,  0,  0,  0,  0,  0,  0,  0,  0,  0, // 7
    0,  0,  0,  0,  0,  0,  0,  0,  0,  0,  0,  0,  0,  0,  0,  0, // 8
    0,  0,  0,  0,  0,  0,  0,  0,  0,  0,  0,  0,  0,  0,  0,  0, // 9
    0,  0,  0,  0,  0,  0,  0,  0,  0,  0,  0,  0,  0,  0,  0,  0, // A
    0,  0,  0,  0,  0,  0,  0,  0,  0,  0,  0,  0,  0,  0,  0,  0, // B
    0,  0,  0,  0,  0,  0,  0,  0,  0,  0,  0,  0,  0,  0,  0,  0, // C
    0,  0,  0,  0,  0,  0,  0,  0,  0,  0,  0,  0,  0,  0,  0,  0, // D
    0,  0,  0,  0,  0,  0,  0,  0,  0,  0,  0,  0,  0,  0,  0,  0, // E
    0,  0,  0,  0,  0,  0,  0,  0,  0,  0,  0,  0,  0,  0,  0,  0, // F
];

#[cfg(test)]
mod tests {
    use super::{serialized_len, to_string, SerializerState};
    use miniserde::json::Value;
    use miniserde::ser::{Fragment, Map, Seq, Serialize};
    use std::borrow::Cow;

    fn collect_chunks(value: &dyn Serialize, limit: usize) -> Vec<u8> {
        let mut state = SerializerState::new(value);
        let mut all = Vec::new();
        let mut buf = Vec::with_capacity(limit);
        let mut frames = 0usize;
        while !state.is_finished() {
            buf.clear();
            state.fill_chunk(&mut buf, limit);
            assert!(
                !buf.is_empty(),
                "frame {frames} at limit {limit} was empty before finish"
            );
            if !state.is_finished() {
                assert_eq!(buf.len(), limit, "non-final frame at limit {limit}");
            }
            assert!(
                state.is_finished() || buf.len() == limit,
                "unfinished body yielded a short frame"
            );
            all.extend_from_slice(&buf);
            frames += 1;
            assert!(frames < 1_000_000, "serializer did not finish");
        }
        all
    }

    fn assert_equiv(value: &dyn Serialize) {
        let expected = miniserde::json::to_string(value);
        assert_eq!(to_string(value), expected);
        assert_eq!(serialized_len(value), expected.len() as u64);
        for limit in 1..=64 {
            let got = collect_chunks(value, limit);
            assert_eq!(
                got,
                expected.as_bytes(),
                "limit {limit} diverged from miniserde\nexpected: {expected}\ngot: {}",
                String::from_utf8_lossy(&got)
            );
        }
    }

    #[test]
    fn primitives_match_miniserde() {
        assert_equiv(&0u64);
        assert_equiv(&0i64);
        assert_equiv(&u64::MAX);
        assert_equiv(&i64::MIN);
        assert_equiv(&true);
        assert_equiv(&false);
        assert_equiv(&());
        assert_equiv(&"");
        assert_equiv(&"hello");
        assert_equiv(&1.25f64);
        assert_equiv(&(-0.0f64));
        assert_equiv(&1e20f64);
        assert_equiv(&f64::MIN_POSITIVE);
        assert_equiv(&f64::NAN);
        assert_equiv(&f64::INFINITY);
        assert_equiv(&f64::NEG_INFINITY);
    }

    #[test]
    fn escapes_and_unicode_match_miniserde() {
        let mut chars = String::new();
        for b in 0u8..=0x7f {
            chars.push(b as char);
        }
        chars.push('€');
        chars.push('🦀');
        chars.push('\u{2028}');
        assert_equiv(&chars);

        let value: Value =
            miniserde::json::from_str(r#"{"b":1,"a":[true,null,"hi\n\"\\",{"z":[]}],"empty":{}}"#)
                .unwrap();
        assert_equiv(&value);
    }

    #[test]
    fn map_key_order_and_empty_containers() {
        struct Ordered;
        impl Serialize for Ordered {
            fn begin(&self) -> Fragment<'_> {
                struct M {
                    i: u8,
                }
                impl Map for M {
                    fn next(&mut self) -> Option<(Cow<'_, str>, &dyn Serialize)> {
                        let i = self.i;
                        self.i += 1;
                        match i {
                            0 => Some((Cow::Borrowed("z\"k"), &N1)),
                            1 => Some((Cow::Borrowed("a"), &N2)),
                            _ => None,
                        }
                    }
                }
                Fragment::Map(Box::new(M { i: 0 }))
            }
        }
        static N1: u64 = 1;
        static N2: u64 = 2;
        assert_equiv(&Ordered);

        struct EmptySeq;
        impl Serialize for EmptySeq {
            fn begin(&self) -> Fragment<'_> {
                struct S;
                impl Seq for S {
                    fn next(&mut self) -> Option<&dyn Serialize> {
                        None
                    }
                }
                Fragment::Seq(Box::new(S))
            }
        }
        assert_equiv(&EmptySeq);
    }

    #[test]
    fn deep_nesting_at_one_byte_chunks() {
        let mut value = Value::Null;
        for _ in 0..64 {
            let mut array = miniserde::json::Array::new();
            array.push(value);
            value = Value::Array(array);
        }
        assert_equiv(&value);

        let mut text = String::new();
        for _ in 0..10_000 {
            text.push('x');
        }
        text.push('\n');
        text.push('🦀');
        assert_equiv(&text);
    }
}
