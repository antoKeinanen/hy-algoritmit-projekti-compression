use std::collections::HashMap;

use bitvec::field::BitField;
use shared::{BitBuf, Bits, Traced, read_bits, write_bits};

pub use shared::{Compress, Decompress, Span};

const ALPHABET_SIZE: usize = 256;

/// LZW with a 256-entry alphabet for UTF-8 and other byte data.
/// The encoder and decoder must use the same maximum code width.
pub struct LZW {
    max_code_bits: usize,
}

impl LZW {
    pub fn new(max_code_bits: usize) -> Self {
        assert!(
            (9..=31).contains(&max_code_bits),
            "max_code_bits must be between 9 and 31"
        );
        Self { max_code_bits }
    }
}

/// Number of bits needed to address every entry in the dictionary.
fn code_width(size: usize) -> usize {
    (usize::BITS - (size - 1).leading_zeros()) as usize
}

/// Each phrase uses just enough bits to address the current dictionary.
impl Compress for LZW {
    fn compress_traced(&self, input: &Bits) -> Traced {
        let max_size = 1 << self.max_code_bits;
        assert!(
            input.len().is_multiple_of(8),
            "Input must contain whole bytes"
        );
        let mut traced = Traced::new();
        if input.is_empty() {
            return traced;
        }

        // Dictionary as a trie: (prefix code, next symbol) -> code
        let mut dict: HashMap<(usize, u8), usize> = HashMap::new();
        let mut dict_size = ALPHABET_SIZE;
        let mut current = read_bits(input, 0, 8);
        let mut phrase_start = 0;

        for pos in (8..input.len()).step_by(8) {
            let byte = input[pos..pos + 8].load_be::<u8>();
            if let Some(&code) = dict.get(&(current, byte)) {
                current = code;
                continue;
            }

            let output_start = traced.output.len();
            write_bits(&mut traced.output, current, code_width(dict_size));
            traced.record(phrase_start..pos, output_start);

            if dict_size < max_size {
                dict.insert((current, byte), dict_size);
                dict_size += 1;
            }

            current = byte as usize;
            phrase_start = pos;
        }

        let output_start = traced.output.len();
        write_bits(&mut traced.output, current, code_width(dict_size));
        traced.record(phrase_start..input.len(), output_start);

        traced
    }
}

/// Follow a phrase's prefixes back to its first byte, then put the bytes in order.
fn write_phrase(dict: &[(usize, u8)], mut code: usize, output: &mut Vec<u8>) -> u8 {
    let start = output.len();
    while code >= ALPHABET_SIZE {
        let (prefix, byte) = dict[code - ALPHABET_SIZE];
        output.push(byte);
        code = prefix;
    }
    let first = code as u8;
    output.push(first);
    output[start..].reverse();
    first
}

impl Decompress for LZW {
    fn decompress_traced(&self, input: &Bits) -> Traced {
        let max_size = 1 << self.max_code_bits;
        if input.is_empty() {
            return Traced::new();
        }

        // Literal byte codes are implicit; each later code stores a prefix and last byte.
        let mut dict = Vec::new();
        assert!(input.len() >= 8, "Invalid compressed data");
        let mut prev = read_bits(input, 0, 8);
        let mut pos = 8;
        let mut output = vec![prev as u8];
        let mut spans = vec![Span {
            input: 0..8,
            output: 0..8,
        }];

        while pos < input.len() {
            let code_start = pos;
            let output_start = output.len() * 8;
            let dict_size = ALPHABET_SIZE + dict.len();

            // The decoder learns each new entry after reading the next phrase's code.
            let width = code_width((dict_size + 1).min(max_size));
            assert!(pos + width <= input.len(), "Invalid compressed data");
            let code = read_bits(input, pos, width);
            pos += width;

            let full = dict_size == max_size;

            let first = if code < dict_size {
                write_phrase(&dict, code, &mut output)
            } else if code == dict_size && !full {
                // A reference to the entry being created: the previous phrase
                // followed by its own first symbol.
                let first = write_phrase(&dict, prev, &mut output);
                output.push(first);
                first
            } else {
                panic!("Invalid LZW code");
            };

            if !full {
                dict.push((prev, first));
            }

            spans.push(Span {
                input: code_start..pos,
                output: output_start..output.len() * 8,
            });
            prev = code;
        }

        Traced {
            output: BitBuf::from_vec(output),
            spans,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lzw_grows_codes_and_roundtrips_with_a_full_dictionary() {
        let mut state = 1u32;
        let bytes = (0..4096)
            .map(|_| {
                state ^= state << 13;
                state ^= state >> 17;
                state ^= state << 5;
                state as u8
            })
            .collect();
        let input = BitBuf::from_vec(bytes);
        for max_code_bits in [9, 12] {
            let lzw = LZW::new(max_code_bits);
            let encoded = lzw.compress_traced(&input);
            assert!(encoded.spans_cover(input.len()));
            assert_eq!(
                encoded.spans.iter().map(|span| span.output.len()).max(),
                Some(max_code_bits)
            );
            let decoded = lzw.decompress_traced(&encoded.output);
            assert_eq!(decoded.output, input);
            assert!(decoded.spans_cover(encoded.output.len()));
        }
    }

    fn roundtrip(lzw: &LZW, input: &Bits) {
        let compressed = lzw.compress(input);
        let decompressed = lzw.decompress(&compressed);
        assert_eq!(input, decompressed.as_bitslice());
    }

    #[test]
    fn test_lzw_roundtrip() {
        let lzw = LZW::new(12);

        let input = BitBuf::from_vec("säätiedotus säätiedotus".as_bytes().to_vec());
        roundtrip(&lzw, &input);
    }

    #[test]
    fn test_lzw_empty() {
        let lzw = LZW::new(12);
        let input = BitBuf::new();

        assert!(lzw.compress(&input).is_empty());
        roundtrip(&lzw, &input);
    }

    #[test]
    fn test_lzw_single_byte() {
        let lzw = LZW::new(12);
        roundtrip(&lzw, &BitBuf::from_vec(vec![0]));
        roundtrip(&lzw, &BitBuf::from_vec(vec![255]));
    }

    #[test]
    fn test_lzw_repeated_bytes() {
        // Exercises the special case where a code refers to the entry being created
        let lzw = LZW::new(12);
        let input = BitBuf::from_vec(vec![b'A'; 1000]);
        roundtrip(&lzw, &input);
    }

    #[test]
    fn test_lzw_compresses_repetitive_input() {
        let lzw = LZW::new(16);
        let input = BitBuf::from_vec(b"abcabcabc".repeat(100));
        let compressed = lzw.compress(&input);

        assert!(compressed.len() < input.len());
        assert_eq!(lzw.decompress(&compressed), input);
    }

    /// Check that compression and decompression spans cover everything and mirror each other
    fn assert_spans_mirror(lzw: &LZW, input: &Bits) {
        let compressed = lzw.compress_traced(input);
        assert!(compressed.spans_cover(input.len()));

        let decompressed = lzw.decompress_traced(&compressed.output);
        assert_eq!(decompressed.output, input);
        assert!(decompressed.spans_cover(compressed.output.len()));

        assert_eq!(compressed.spans.len(), decompressed.spans.len());
        for (c, d) in compressed.spans.iter().zip(&decompressed.spans) {
            assert_eq!(c.input, d.output);
            assert_eq!(c.output, d.input);
        }
    }

    #[test]
    fn test_lzw_spans() {
        let lzw = LZW::new(12);
        let input = BitBuf::from_vec(vec![0; 4]);

        // Codes: a literal byte, the new two-byte phrase, and a literal byte.
        let compressed = lzw.compress_traced(&input);
        assert_eq!(read_bits(&compressed.output, 0, 8), 0);
        assert_eq!(read_bits(&compressed.output, 8, 9), ALPHABET_SIZE);
        assert_eq!(read_bits(&compressed.output, 17, 9), 0);
        assert_eq!(
            compressed.spans,
            vec![
                Span {
                    input: 0..8,
                    output: 0..8
                },
                Span {
                    input: 8..24,
                    output: 8..17
                },
                Span {
                    input: 24..32,
                    output: 17..26
                },
            ]
        );

        // The second code takes the special case path when decompressing
        assert_spans_mirror(&lzw, &input);
    }

    #[test]
    fn test_lzw_spans_mirror() {
        let lzw = LZW::new(12);
        for bytes in [vec![255], vec![b'A'; 1000], b"abcabcabc".repeat(20)] {
            assert_spans_mirror(&lzw, &BitBuf::from_vec(bytes));
        }
    }

    #[test]
    fn test_lzw_empty_spans() {
        let traced = LZW::new(12).compress_traced(&BitBuf::new());
        assert!(traced.output.is_empty());
        assert!(traced.spans.is_empty());
    }

    #[test]
    fn test_code_width() {
        assert_eq!(code_width(ALPHABET_SIZE), 8);
        assert_eq!(code_width(ALPHABET_SIZE + 1), 9);
        assert_eq!(code_width(512), 9);
        assert_eq!(code_width(513), 10);
        assert_eq!(code_width(1 << 12), 12);
    }

    #[test]
    #[should_panic(expected = "Invalid LZW code")]
    fn test_lzw_invalid_code() {
        let lzw = LZW::new(12);
        let mut encoded = BitBuf::from_vec(vec![0]);
        // The next code can refer to entry 256 as it is created, but not 257.
        write_bits(&mut encoded, 257, 9);
        lzw.decompress(&encoded);
    }

    #[test]
    #[should_panic(expected = "Invalid compressed data")]
    fn test_lzw_truncated_input() {
        let lzw = LZW::new(12);
        let encoded = BitBuf::from_vec(vec![0, 0]);
        // Eight bits remain after the first code, but the next code needs nine.
        lzw.decompress(&encoded);
    }
}
