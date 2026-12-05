use std::collections::HashMap;

use bitvec::prelude::*;
use shared::{BitBuf, Bits, Traced, read_bits, write_bits};

pub use shared::{Compress, Decompress, Span};

const MIN_MATCH: usize = 3;
const MAX_MATCH: usize = MIN_MATCH + u8::MAX as usize;
const MAX_CANDIDATES: usize = 64;

/// LZ77 over bytes. A zero flag precedes a literal byte, and a one flag precedes
/// a distance and match length. The distance width depends on the window size,
/// so the decoder must use the same window as the encoder.
pub struct LZ77 {
    window_size: usize,
    distance_bits: usize,
}

impl LZ77 {
    pub const MAX_WINDOW_SIZE: usize = 1 << 16;

    pub fn new(window_size: usize) -> Self {
        assert!((1..=Self::MAX_WINDOW_SIZE).contains(&window_size));
        Self {
            window_size,
            distance_bits: (usize::BITS - (window_size - 1).leading_zeros()) as usize,
        }
    }
}

impl Compress for LZ77 {
    fn compress_traced(&self, input: &Bits) -> Traced {
        assert!(
            input.len().is_multiple_of(8),
            "Input must contain whole bytes"
        );
        let bytes: Vec<u8> = input.chunks_exact(8).map(|byte| byte.load_be()).collect();
        let mut traced = Traced::new();

        // Only positions with the same three-byte prefix can match.
        let mut positions: HashMap<&[u8], Vec<usize>> = HashMap::new();
        let mut pos = 0;
        while pos < bytes.len() {
            let mut distance = 0;
            let mut length = MIN_MATCH - 1;
            let limit = (bytes.len() - pos).min(MAX_MATCH);
            if let Some(candidates) = bytes
                .get(pos..pos + MIN_MATCH)
                .and_then(|prefix| positions.get(prefix))
            {
                for &start in candidates.iter().rev().take(MAX_CANDIDATES) {
                    if pos - start > self.window_size {
                        break;
                    }
                    let mut matched = MIN_MATCH;
                    while matched < limit && bytes[start + matched] == bytes[pos + matched] {
                        matched += 1;
                    }
                    if matched > length {
                        distance = pos - start;
                        length = matched;
                        if matched == limit {
                            break;
                        }
                    }
                }
            }

            let output_start = traced.output.len();
            let is_match = distance != 0;
            traced.output.push(is_match);
            let end = if is_match {
                write_bits(&mut traced.output, distance - 1, self.distance_bits);
                write_bits(&mut traced.output, length - MIN_MATCH, 8);
                pos + length
            } else {
                write_bits(&mut traced.output, bytes[pos].into(), 8);
                pos + 1
            };
            traced.record(pos * 8..end * 8, output_start);

            for index in pos..end {
                if let Some(prefix) = bytes.get(index..index + MIN_MATCH) {
                    positions.entry(prefix).or_default().push(index);
                }
            }
            pos = end;
        }
        traced
    }
}

impl Decompress for LZ77 {
    fn decompress_traced(&self, input: &Bits) -> Traced {
        let mut bytes = Vec::new();
        let mut spans = Vec::new();
        let mut pos = 0;
        while pos < input.len() {
            let output_start = bytes.len() * 8;
            let is_match = input[pos];
            let distance_bits = if is_match { self.distance_bits } else { 0 };
            let end = pos + 1 + distance_bits + 8;
            assert!(end <= input.len(), "Truncated LZ77 token");

            let value = read_bits(input, end - 8, 8);
            if is_match {
                let distance = read_bits(input, pos + 1, distance_bits) + 1;
                assert!(
                    distance <= self.window_size && distance <= bytes.len(),
                    "Invalid LZ77 distance"
                );
                // Reading from the growing output allows overlapping matches.
                for _ in 0..value + MIN_MATCH {
                    bytes.push(bytes[bytes.len() - distance]);
                }
            } else {
                bytes.push(value as u8);
            }
            spans.push(Span {
                input: pos..end,
                output: output_start..bytes.len() * 8,
            });
            pos = end;
        }
        Traced {
            output: BitBuf::from_vec(bytes),
            spans,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn empty_input() {
        let lz77 = LZ77::new(256);
        let encoded = lz77.compress_traced(&BitBuf::new());
        assert!(encoded.output.is_empty());
        assert!(encoded.spans.is_empty());
        assert!(lz77.decompress(&encoded.output).is_empty());
    }

    #[test]
    fn overlapping_matches_reach_the_end_and_respect_the_length_limit() {
        let lz77 = LZ77::new(1);
        let input = BitBuf::from_vec(vec![b'-'; 300]);
        let encoded = lz77.compress_traced(&input);
        assert_eq!(encoded.output.len(), 27); // One literal and two matches.
        assert!(encoded.spans_cover(input.len()));
        assert_eq!(encoded.spans[1].input, 8..259 * 8);

        let decoded = lz77.decompress_traced(&encoded.output);
        assert_eq!(decoded.output, input);
        assert!(decoded.spans_cover(encoded.output.len()));
        for (enc, dec) in encoded.spans.iter().zip(&decoded.spans) {
            assert_eq!(enc.input, dec.output);
            assert_eq!(enc.output, dec.input);
        }
    }

    #[test]
    fn match_at_the_window_boundary() {
        let input = BitBuf::from_vec(b"abcabc".to_vec());
        let lz77 = LZ77::new(3);
        let encoded = lz77.compress_traced(&input);
        assert_eq!(encoded.spans.len(), 4);
        assert_eq!(lz77.decompress(&encoded.output), input);
        assert_eq!(LZ77::new(2).compress_traced(&input).spans.len(), 6);
    }
}
