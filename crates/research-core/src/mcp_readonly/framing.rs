//! Bounded in-memory JSON lines; no stream, filesystem or transport access.

use serde::de::{self, DeserializeSeed, MapAccess, SeqAccess, Visitor};
use serde_json::{Map, Number, Value};
use std::cell::Cell;
use std::fmt;

pub const MAX_LINE_BYTES: usize = 64 * 1024;
const MAX_DEPTH: usize = 16;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FrameError {
    Parse,
    TooLong,
    TooDeep,
}

/// Decode one bounded UTF-8 JSON value. The protocol layer rejects non-objects.
/// Container nesting counts the root object or array as depth one.
pub fn decode(line: &[u8]) -> Result<Value, FrameError> {
    if line.len() > MAX_LINE_BYTES {
        return Err(FrameError::TooLong);
    }
    let text = std::str::from_utf8(line).map_err(|_| FrameError::Parse)?;
    let too_deep = Cell::new(false);
    let mut deserializer = serde_json::Deserializer::from_str(text);
    let value = ValueSeed {
        depth: 0,
        too_deep: &too_deep,
    }
    .deserialize(&mut deserializer)
    .map_err(|_| {
        if too_deep.get() {
            FrameError::TooDeep
        } else {
            FrameError::Parse
        }
    })?;
    deserializer.end().map_err(|_| FrameError::Parse)?;
    Ok(value)
}

struct ValueSeed<'a> {
    depth: usize,
    too_deep: &'a Cell<bool>,
}

impl<'de> DeserializeSeed<'de> for ValueSeed<'_> {
    type Value = Value;

    fn deserialize<D>(self, deserializer: D) -> Result<Value, D::Error>
    where
        D: de::Deserializer<'de>,
    {
        deserializer.deserialize_any(ValueVisitor {
            depth: self.depth,
            too_deep: self.too_deep,
        })
    }
}

struct ValueVisitor<'a> {
    depth: usize,
    too_deep: &'a Cell<bool>,
}

impl ValueVisitor<'_> {
    fn child_depth<E: de::Error>(&self) -> Result<usize, E> {
        let depth = self.depth + 1;
        if depth > MAX_DEPTH {
            self.too_deep.set(true);
            return Err(E::custom("JSON nesting limit exceeded"));
        }
        Ok(depth)
    }
}

impl<'de> Visitor<'de> for ValueVisitor<'_> {
    type Value = Value;

    fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("a bounded JSON value without duplicate object keys")
    }

    fn visit_unit<E: de::Error>(self) -> Result<Value, E> {
        Ok(Value::Null)
    }

    fn visit_bool<E: de::Error>(self, value: bool) -> Result<Value, E> {
        Ok(Value::Bool(value))
    }

    fn visit_i64<E: de::Error>(self, value: i64) -> Result<Value, E> {
        Ok(Value::Number(Number::from(value)))
    }

    fn visit_u64<E: de::Error>(self, value: u64) -> Result<Value, E> {
        Ok(Value::Number(Number::from(value)))
    }

    fn visit_f64<E: de::Error>(self, value: f64) -> Result<Value, E> {
        Number::from_f64(value)
            .map(Value::Number)
            .ok_or_else(|| E::custom("non-finite JSON number"))
    }

    fn visit_str<E: de::Error>(self, value: &str) -> Result<Value, E> {
        Ok(Value::String(value.to_owned()))
    }

    fn visit_string<E: de::Error>(self, value: String) -> Result<Value, E> {
        Ok(Value::String(value))
    }

    fn visit_seq<A: SeqAccess<'de>>(self, mut sequence: A) -> Result<Value, A::Error> {
        let depth = self.child_depth()?;
        let mut values = Vec::new();
        while let Some(value) = sequence.next_element_seed(ValueSeed {
            depth,
            too_deep: self.too_deep,
        })? {
            values.push(value);
        }
        Ok(Value::Array(values))
    }

    fn visit_map<A: MapAccess<'de>>(self, mut object: A) -> Result<Value, A::Error> {
        let depth = self.child_depth()?;
        let mut values = Map::new();
        while let Some(key) = object.next_key::<String>()? {
            if values.contains_key(&key) {
                return Err(de::Error::custom("duplicate JSON object key"));
            }
            let value = object.next_value_seed(ValueSeed {
                depth,
                too_deep: self.too_deep,
            })?;
            values.insert(key, value);
        }
        Ok(Value::Object(values))
    }
}

/// One frame per call. `consumed` includes its newline; the caller retains the
/// unconsumed suffix. Large chunks are inspected without copying that suffix.
#[derive(Default)]
pub struct BoundedLines {
    pending: Vec<u8>,
    closed: Option<FrameError>,
}

impl BoundedLines {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn feed(&mut self, chunk: &[u8]) -> Result<(usize, Option<Vec<u8>>), FrameError> {
        if let Some(error) = self.closed {
            return Err(error);
        }
        // Inspect at most the remaining line allowance plus its delimiter.
        let remaining = MAX_LINE_BYTES - self.pending.len();
        let examined = chunk.len().min(remaining + 1);
        let newline = chunk[..examined].iter().position(|byte| *byte == b'\n');
        let data_len = newline.unwrap_or(examined);
        if data_len > remaining {
            self.pending.clear();
            self.closed = Some(FrameError::TooLong);
            return Err(FrameError::TooLong);
        }
        self.pending.extend_from_slice(&chunk[..data_len]);
        if let Some(index) = newline {
            return Ok((index + 1, Some(std::mem::take(&mut self.pending))));
        }
        Ok((data_len, None))
    }

    /// EOF discards an unterminated frame and closes the in-memory reader.
    pub fn eof(&mut self) {
        self.pending.clear();
        self.closed = Some(FrameError::Parse);
    }

    pub fn is_closed(&self) -> bool {
        self.closed.is_some()
    }
}
