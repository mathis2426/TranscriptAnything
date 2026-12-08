//! Minimal SentencePiece *decoder* (id → text), pure Rust.
//!
//! Kyutai's text tokenizer is a SentencePiece `.model` file (a protobuf
//! `ModelProto`). Speech-to-text only needs to turn the predicted ids back
//! into text, so instead of the C++ `sentencepiece` library (cmake build) we
//! read the piece table from the protobuf and concatenate pieces.

use ta_core::{Error, Result};

/// SentencePiece piece types (`sentencepiece_model.proto`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PieceType {
    Normal,
    Unknown,
    Control,
    UserDefined,
    Unused,
    Byte,
}

impl PieceType {
    fn from_proto(v: u64) -> Self {
        match v {
            2 => PieceType::Unknown,
            3 => PieceType::Control,
            4 => PieceType::UserDefined,
            5 => PieceType::Unused,
            6 => PieceType::Byte,
            _ => PieceType::Normal,
        }
    }
}

/// Piece table of a SentencePiece model.
#[derive(Debug, Clone, PartialEq)]
pub struct SentencePieceDecoder {
    pieces: Vec<(String, PieceType)>,
}

fn bad(msg: &str) -> Error {
    Error::ModelUnavailable(format!("invalid SentencePiece model: {msg}"))
}

/// Protobuf wire reader over a byte slice.
struct Reader<'a> {
    buf: &'a [u8],
    pos: usize,
}

impl<'a> Reader<'a> {
    fn varint(&mut self) -> Result<u64> {
        let mut v = 0u64;
        for shift in (0..64).step_by(7) {
            let b = *self
                .buf
                .get(self.pos)
                .ok_or_else(|| bad("truncated varint"))?;
            self.pos += 1;
            v |= u64::from(b & 0x7f) << shift;
            if b & 0x80 == 0 {
                return Ok(v);
            }
        }
        Err(bad("varint too long"))
    }

    fn bytes(&mut self, n: usize) -> Result<&'a [u8]> {
        let end = self
            .pos
            .checked_add(n)
            .ok_or_else(|| bad("length overflow"))?;
        let s = self
            .buf
            .get(self.pos..end)
            .ok_or_else(|| bad("truncated field"))?;
        self.pos = end;
        Ok(s)
    }

    fn done(&self) -> bool {
        self.pos >= self.buf.len()
    }

    /// Reads a key, returns `(field, wire_type)`.
    fn key(&mut self) -> Result<(u64, u8)> {
        let k = self.varint()?;
        Ok((k >> 3, (k & 7) as u8))
    }

    /// Skips a value, or returns the payload of a length-delimited one.
    fn value(&mut self, wire: u8) -> Result<Value<'a>> {
        match wire {
            0 => Ok(Value::Varint(self.varint()?)),
            1 => self.bytes(8).map(|_| Value::Other),
            2 => {
                let n = usize::try_from(self.varint()?).map_err(|_| bad("length"))?;
                Ok(Value::Bytes(self.bytes(n)?))
            }
            5 => self.bytes(4).map(|_| Value::Other),
            w => Err(bad(&format!("unsupported wire type {w}"))),
        }
    }
}

enum Value<'a> {
    Varint(u64),
    Bytes(&'a [u8]),
    Other,
}

impl SentencePieceDecoder {
    /// Parses a serialized `ModelProto`.
    pub fn from_bytes(data: &[u8]) -> Result<Self> {
        let mut r = Reader { buf: data, pos: 0 };
        let mut pieces = Vec::new();
        while !r.done() {
            let (field, wire) = r.key()?;
            // Other fields (trainer/normalizer specs) are not needed to decode.
            if let (1, Value::Bytes(msg)) = (field, r.value(wire)?) {
                pieces.push(parse_piece(msg)?);
            }
        }
        if pieces.is_empty() {
            return Err(bad("no pieces"));
        }
        Ok(Self { pieces })
    }

    pub fn from_file(path: &std::path::Path) -> Result<Self> {
        Self::from_bytes(&std::fs::read(path)?)
    }

    pub fn len(&self) -> usize {
        self.pieces.len()
    }

    pub fn is_empty(&self) -> bool {
        self.pieces.is_empty()
    }

    /// Decodes ids to text: control/unknown/unused pieces are dropped, byte
    /// pieces (`<0xNN>`) become raw bytes, `▁` becomes a space; leading and
    /// trailing spaces are trimmed. Out-of-range ids are ignored.
    pub fn decode(&self, ids: &[u32]) -> String {
        let mut bytes = Vec::new();
        for &id in ids {
            let Some((piece, ty)) = self.pieces.get(id as usize) else {
                continue;
            };
            match ty {
                PieceType::Control | PieceType::Unknown | PieceType::Unused => {}
                PieceType::Byte => {
                    if let Some(b) = piece
                        .strip_prefix("<0x")
                        .and_then(|s| s.strip_suffix('>'))
                        .and_then(|h| u8::from_str_radix(h, 16).ok())
                    {
                        bytes.push(b);
                    }
                }
                PieceType::Normal | PieceType::UserDefined => {
                    bytes.extend_from_slice(piece.as_bytes())
                }
            }
        }
        String::from_utf8_lossy(&bytes)
            .replace('\u{2581}', " ")
            .trim()
            .to_string()
    }
}

fn parse_piece(msg: &[u8]) -> Result<(String, PieceType)> {
    let mut r = Reader { buf: msg, pos: 0 };
    let mut piece = String::new();
    let mut ty = PieceType::Normal;
    while !r.done() {
        let (field, wire) = r.key()?;
        match (field, r.value(wire)?) {
            (1, Value::Bytes(b)) => piece = String::from_utf8_lossy(b).into_owned(),
            (3, Value::Varint(v)) => ty = PieceType::from_proto(v),
            _ => {}
        }
    }
    Ok((piece, ty))
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    fn varint(mut v: u64, out: &mut Vec<u8>) {
        loop {
            let b = (v & 0x7f) as u8;
            v >>= 7;
            if v == 0 {
                out.push(b);
                return;
            }
            out.push(b | 0x80);
        }
    }

    /// Serializes a tiny `ModelProto` (pieces + a trainer spec to skip).
    pub(crate) fn model_bytes(pieces: &[(&str, u64)]) -> Vec<u8> {
        let mut out = Vec::new();
        for (p, ty) in pieces {
            let mut m = Vec::new();
            m.push(0x0a); // field 1, bytes
            varint(p.len() as u64, &mut m);
            m.extend_from_slice(p.as_bytes());
            m.push(0x15); // field 2, fixed32 score
            m.extend_from_slice(&(-1.5f32).to_le_bytes());
            if *ty != 1 {
                m.push(0x18); // field 3, varint type
                varint(*ty, &mut m);
            }
            out.push(0x0a);
            varint(m.len() as u64, &mut out);
            out.extend_from_slice(&m);
        }
        // field 2 (trainer_spec) with a nested varint, must be skipped.
        out.extend_from_slice(&[0x12, 0x03, 0x08, 0x96, 0x01]);
        out
    }

    #[test]
    fn decodes_pieces_bytes_and_controls() {
        let data = model_bytes(&[
            ("<unk>", 2),
            ("<s>", 3),
            ("▁on", 1),
            ("▁doit", 1),
            ("▁pu", 1),
            ("sh", 1),
            ("<0xC3>", 6),
            ("<0xA9>", 6),
            ("▁caf", 1),
        ]);
        let sp = SentencePieceDecoder::from_bytes(&data).unwrap();
        assert_eq!(sp.len(), 9);
        assert_eq!(sp.decode(&[1, 2, 3, 4, 5]), "on doit push");
        assert_eq!(sp.decode(&[8, 6, 7]), "café");
        assert_eq!(sp.decode(&[0, 99, 4, 5]), "push");
    }

    #[test]
    fn rejects_garbage() {
        assert!(SentencePieceDecoder::from_bytes(&[]).is_err());
        assert!(SentencePieceDecoder::from_bytes(&[0x0a, 0x10, 0x01]).is_err());
        assert!(SentencePieceDecoder::from_bytes(&[0x0b]).is_err());
    }
}
