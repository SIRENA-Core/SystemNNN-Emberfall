//! `sjis_ext.bin` tunnel decoding plus CP932 ordinary runs.
//!
//! Port of the Android host decoder (`SjisTunnelDecoder.java` /
//! `GameTextDecoder.java`, which in turn derive the tunnel numbering from
//! arcusmaximus/VNTranslationTools, MIT). Behaviour kept identical:
//!
//! - canonical profile: 59 lead bytes x 58 trail bytes, `avoid = {9,10,13,
//!   32,44}` (`rowWidth = 0x3f - 5 = 58`, `MAX_MAPPINGS = 0x3b * 0x3a`);
//! - legacy configuration profile: 59 x 59, `avoid = {9,10,13,32}`;
//! - bytes `0x00..0x7f` map one-to-one, `0xa1..0xdf` map to U+FF61..U+FF9F,
//!   `0x80 -> U+0080`, `0xa0 -> U+F8F0`, `0xfd..0xff -> U+F8F1..U+F8F3`;
//! - a lead byte (`0x81..0x9f`, `0xe0..0xfc`) followed by a trail byte below
//!   `0x40` is a tunnel pair: NUL and reserved trails are errors, otherwise
//!   the adjusted row/column selects a UTF-16LE mapping entry;
//! - any other lead/trail pair stays in the "ordinary" run and is decoded by
//!   a CP932 codec (strict, malformed input is an error).
//!
//! Unlike Java, the ordinary run is decoded with `encoding_rs::SHIFT_JIS`
//! (WHATWG shift_jis). The legacy single bytes on which Java's provider and
//! WHATWG disagree (`0x80`, `0xa0`, `0xfd..0xff`) are intercepted before the
//! codec sees them, so both produce the same mapping for this game.

use std::collections::HashMap;
use std::fmt;
use std::fs;
use std::io;
use std::path::Path;

use encoding_rs::SHIFT_JIS;

/// Maximum mappings of the canonical 58 profile (0x3b rows * 0x3a columns).
pub const MAX_MAPPINGS: usize = 0x3b * 0x3a;
/// Maximum mappings of the legacy 59 configuration profile.
pub const MAX_LEGACY_CONFIGURATION_MAPPINGS: usize = 0x3b * 0x3b;
/// Largest accepted text input (4 MiB, same bound as the Java host).
pub const MAX_INPUT_BYTES: usize = 4 * 1024 * 1024;
/// Upper bound for `uif_config.json`.
pub const MAX_CONFIG_BYTES: usize = 1024 * 1024;

const AVOID: [u8; 5] = [9, 10, 13, 32, 44];
const LEGACY_CONFIGURATION_AVOID: [u8; 4] = [9, 10, 13, 32];

/// Error returned by the text decoding API. Never panics on malformed input.
#[derive(Debug)]
pub enum DecodeError {
    /// Filesystem failure while loading `sjis_ext.bin` / `uif_config.json`.
    Io(io::Error),
    /// Structurally invalid input (bad mapping table, truncated pair, ...).
    Invalid(String),
}

impl DecodeError {
    fn invalid(message: impl Into<String>) -> Self {
        Self::Invalid(message.into())
    }
}

impl fmt::Display for DecodeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(error) => write!(f, "text io error: {error}"),
            Self::Invalid(message) => write!(f, "invalid game text: {message}"),
        }
    }
}

impl std::error::Error for DecodeError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Io(error) => Some(error),
            Self::Invalid(_) => None,
        }
    }
}

impl From<io::Error> for DecodeError {
    fn from(error: io::Error) -> Self {
        Self::Io(error)
    }
}

/// Tunnel numbering profile. The canonical profile is used for story text;
/// the legacy profile is an explicit caller contract for accepted local
/// translations that contain legacy59 configuration text (see
/// `GameTextDecoder::decode_configuration`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TunnelProfile {
    /// 58 trail columns, comma reserved (`AVOID = {9,10,13,32,44}`).
    Canonical58,
    /// 59 trail columns, comma allowed (`AVOID = {9,10,13,32}`).
    Legacy59,
}

impl TunnelProfile {
    fn avoid(self) -> &'static [u8] {
        match self {
            Self::Canonical58 => &AVOID,
            Self::Legacy59 => &LEGACY_CONFIGURATION_AVOID,
        }
    }

    fn max_mappings(self) -> usize {
        match self {
            Self::Canonical58 => MAX_MAPPINGS,
            Self::Legacy59 => MAX_LEGACY_CONFIGURATION_MAPPINGS,
        }
    }

    fn row_width(self) -> usize {
        0x3f - self.avoid().len()
    }
}

/// CP932 + tunnel decoder over a UTF-16LE mapping table.
#[derive(Debug, Clone)]
pub struct SjisTunnelDecoder {
    mapping: Vec<char>,
    profile: TunnelProfile,
}

impl SjisTunnelDecoder {
    /// Builds the canonical 58-profile decoder from `sjis_ext.bin` bytes.
    pub fn new(utf16le_mapping: &[u8]) -> Result<Self, DecodeError> {
        Self::with_profile(utf16le_mapping, TunnelProfile::Canonical58)
    }

    /// Builds the legacy 59 configuration decoder (comma usable as trail).
    pub fn legacy_configuration(utf16le_mapping: &[u8]) -> Result<Self, DecodeError> {
        Self::with_profile(utf16le_mapping, TunnelProfile::Legacy59)
    }

    /// Builds a decoder for an explicit profile.
    pub fn with_profile(
        utf16le_mapping: &[u8],
        profile: TunnelProfile,
    ) -> Result<Self, DecodeError> {
        if utf16le_mapping.len() % 2 != 0 || utf16le_mapping.len() > profile.max_mappings() * 2 {
            return Err(DecodeError::invalid("Invalid sjis_ext.bin byte length"));
        }
        let mut mapping = Vec::with_capacity(utf16le_mapping.len() / 2);
        for chunk in utf16le_mapping.chunks_exact(2) {
            let value = u16::from_le_bytes([chunk[0], chunk[1]]);
            // Java: `value == 0 || Character.isSurrogate(value)`.
            if value == 0 {
                return Err(DecodeError::invalid("NUL/surrogate mapping is unsupported"));
            }
            let Some(character) = char::from_u32(value as u32) else {
                return Err(DecodeError::invalid("NUL/surrogate mapping is unsupported"));
            };
            mapping.push(character);
        }
        Ok(Self { mapping, profile })
    }

    /// Number of loaded mapping entries.
    pub fn mapping_len(&self) -> usize {
        self.mapping.len()
    }

    /// Decodes original game bytes into a UTF-8 string.
    pub fn decode(&self, input: &[u8]) -> Result<String, DecodeError> {
        if input.len() > MAX_INPUT_BYTES {
            return Err(DecodeError::invalid("Text input exceeds limit"));
        }
        let mut output = String::with_capacity(input.len());
        let mut ordinary_start = 0usize;
        let mut index = 0usize;
        while index < input.len() {
            let high = input[index];
            // CP932 ASCII is byte-for-codepoint and half-width katakana lives
            // contiguously at U+FF61.
            if high < 0x80 || (0xa1..=0xdf).contains(&high) {
                self.flush_ordinary(input, ordinary_start, index, &mut output)?;
                let value = if high < 0x80 {
                    high as u32
                } else {
                    0xff61 + high as u32 - 0xa1
                };
                output.push(char::from_u32(value).expect("ASCII/kana code point"));
                index += 1;
                ordinary_start = index;
                continue;
            }
            // Windows CP932 legacy single bytes that WHATWG shift_jis rejects.
            if high == 0x80 || high == 0xa0 || high >= 0xfd {
                self.flush_ordinary(input, ordinary_start, index, &mut output)?;
                let value = match high {
                    0x80 => 0x80,
                    0xa0 => 0xf8f0,
                    _ => 0xf8f1 + high as u32 - 0xfd,
                };
                output.push(char::from_u32(value).expect("legacy CP932 code point"));
                index += 1;
                ordinary_start = index;
                continue;
            }
            let lead = (0x81..0xa0).contains(&high) || (0xe0..0xfd).contains(&high);
            if !lead {
                // Unreachable for every possible byte value; mirrors Java.
                index += 1;
                continue;
            }
            let Some(&low) = input.get(index + 1) else {
                return Err(DecodeError::invalid("Truncated CP932 character"));
            };
            if low < 0x40 {
                if low == 0 {
                    return Err(DecodeError::invalid("NUL inside tunnel pair"));
                }
                if self.profile.avoid().contains(&low) {
                    return Err(DecodeError::invalid("Reserved low byte in tunnel pair"));
                }
                self.flush_ordinary(input, ordinary_start, index, &mut output)?;
                let high_index = if high < 0xa0 {
                    high as usize - 0x81
                } else {
                    0x1f + high as usize - 0xe0
                };
                let mut low_index = low as usize;
                for &excluded in self.profile.avoid().iter().rev() {
                    if low_index > excluded as usize {
                        low_index -= 1;
                    }
                }
                let mapping_index = high_index * self.profile.row_width() + low_index - 1;
                let Some(&mapped) = self.mapping.get(mapping_index) else {
                    return Err(DecodeError::invalid("Tunnel pair has no mapping entry"));
                };
                output.push(mapped);
                index += 2;
                ordinary_start = index;
            } else {
                index += 2;
            }
        }
        self.flush_ordinary(input, ordinary_start, input.len(), &mut output)?;
        Ok(output)
    }

    fn flush_ordinary(
        &self,
        input: &[u8],
        start: usize,
        end: usize,
        output: &mut String,
    ) -> Result<(), DecodeError> {
        if start >= end {
            return Ok(());
        }
        let (text, had_errors) = SHIFT_JIS.decode_without_bom_handling(&input[start..end]);
        if had_errors {
            return Err(DecodeError::invalid("Malformed CP932 byte sequence"));
        }
        output.push_str(&text);
        Ok(())
    }
}

/// CP932/sjis_ext text decoder with the optional UIF substitution table.
#[derive(Debug, Clone)]
pub struct GameTextDecoder {
    sjis: SjisTunnelDecoder,
    configuration: SjisTunnelDecoder,
    substitutions: HashMap<char, char>,
}

impl GameTextDecoder {
    /// Loads `sjis_ext.bin` and (when present) `uif_config.json` from `root`.
    pub fn load(root: &Path) -> Result<Self, DecodeError> {
        let tunnel = read_optional(root.join("sjis_ext.bin"), MAX_MAPPINGS * 2)?;
        let uif = read_optional(root.join("uif_config.json"), MAX_CONFIG_BYTES)?;
        Self::from_bytes(&tunnel.unwrap_or_default(), uif.as_deref())
    }

    /// Builds a decoder from raw configuration bytes.
    pub fn from_bytes(tunnel: &[u8], uif_json: Option<&[u8]>) -> Result<Self, DecodeError> {
        let sjis = SjisTunnelDecoder::new(tunnel)?;
        let configuration = SjisTunnelDecoder::legacy_configuration(tunnel)?;
        let substitutions = parse_uif_substitutions(uif_json)?;
        Ok(Self {
            sjis,
            configuration,
            substitutions,
        })
    }

    /// Decodes story text.
    pub fn decode(&self, input: &[u8]) -> Result<String, DecodeError> {
        Ok(self.substitute(self.sjis.decode(input)?))
    }

    /// Decodes configuration text (legacy 59 tunnel profile).
    pub fn decode_configuration(&self, input: &[u8]) -> Result<String, DecodeError> {
        Ok(self.substitute(self.configuration.decode(input)?))
    }

    /// Number of active UIF character substitutions.
    pub fn substitution_len(&self) -> usize {
        self.substitutions.len()
    }

    fn substitute(&self, text: String) -> String {
        if self.substitutions.is_empty() {
            return text;
        }
        text.chars()
            .map(|character| self.substitutions.get(&character).copied().unwrap_or(character))
            .collect()
    }
}

fn read_optional(path: impl AsRef<Path>, limit: usize) -> Result<Option<Vec<u8>>, DecodeError> {
    let path = path.as_ref();
    let metadata = match fs::metadata(path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(DecodeError::Io(error)),
    };
    if metadata.len() > limit as u64 {
        return Err(DecodeError::invalid(format!(
            "Text configuration exceeds limit: {}",
            path.display()
        )));
    }
    let bytes = fs::read(path)?;
    if bytes.len() > limit {
        return Err(DecodeError::invalid(format!(
            "Text configuration exceeds limit: {}",
            path.display()
        )));
    }
    Ok(Some(bytes))
}

fn parse_uif_substitutions(uif_json: Option<&[u8]>) -> Result<HashMap<char, char>, DecodeError> {
    let Some(bytes) = uif_json else {
        return Ok(HashMap::new());
    };
    if bytes.len() > MAX_CONFIG_BYTES {
        return Err(DecodeError::invalid("UIF text configuration exceeds limit"));
    }
    let value: serde_json::Value = serde_json::from_slice(bytes)
        .map_err(|error| DecodeError::invalid(format!("Invalid UIF JSON: {error}")))?;
    let object = value
        .as_object()
        .ok_or_else(|| DecodeError::invalid("UIF configuration must be a JSON object"))?;
    let Some(section) = object.get("character_substitution") else {
        return Ok(HashMap::new());
    };
    let fields = section
        .as_object()
        .ok_or_else(|| DecodeError::invalid("Invalid UIF character_substitution object"))?;
    let enabled = match fields.get("enable") {
        None => false,
        Some(serde_json::Value::Bool(flag)) => *flag,
        Some(_) => return Err(DecodeError::invalid("Invalid UIF substitution enable flag")),
    };
    if !enabled {
        return Ok(HashMap::new());
    }
    let source = fields
        .get("source_characters")
        .and_then(|value| value.as_str())
        .ok_or_else(|| DecodeError::invalid("Missing UIF character substitution strings"))?;
    let target = fields
        .get("target_characters")
        .and_then(|value| value.as_str())
        .ok_or_else(|| DecodeError::invalid("Missing UIF character substitution strings"))?;
    let from: Vec<char> = source.chars().collect();
    let to: Vec<char> = target.chars().collect();
    if from.len() != to.len() {
        return Err(DecodeError::invalid("UIF character substitution lengths differ"));
    }
    let mut table = HashMap::with_capacity(from.len());
    for (source, target) in from.into_iter().zip(to) {
        if source == '\0' || target == '\0' {
            return Err(DecodeError::invalid("Invalid UIF substitution character"));
        }
        if table.insert(source, target).is_some() {
            return Err(DecodeError::invalid("Duplicate UIF source character"));
        }
    }
    Ok(table)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn synthetic_mapping(entries: usize) -> Vec<u8> {
        let mut bytes = Vec::with_capacity(entries * 2);
        for index in 0..entries {
            let value = 0x4e00u32 + index as u32; // CJK block, never NUL/surrogate
            bytes.extend_from_slice(&(value as u16).to_le_bytes());
        }
        bytes
    }

    #[test]
    fn mapping_table_rejects_odd_and_oversized_input() {
        assert!(matches!(
            SjisTunnelDecoder::new(&[0x00]),
            Err(DecodeError::Invalid(_))
        ));
        let mut oversized = vec![0u8; (MAX_MAPPINGS + 1) * 2];
        for chunk in oversized.chunks_exact_mut(2) {
            chunk.copy_from_slice(&0x4e00u16.to_le_bytes());
        }
        assert!(matches!(
            SjisTunnelDecoder::new(&oversized),
            Err(DecodeError::Invalid(_))
        ));
        // Legacy profile accepts one extra column per row.
        assert!(SjisTunnelDecoder::legacy_configuration(&oversized)
            .expect("legacy profile accepts 59 columns")
            .mapping_len()
            == MAX_MAPPINGS + 1);
    }

    #[test]
    fn mapping_table_rejects_nul_and_surrogates() {
        assert!(matches!(
            SjisTunnelDecoder::new(&[0x00, 0x00]),
            Err(DecodeError::Invalid(_))
        ));
        assert!(matches!(
            SjisTunnelDecoder::new(&[0x00, 0xd8]), // U+D800
            Err(DecodeError::Invalid(_))
        ));
    }

    #[test]
    fn canonical_tunnel_indices_follow_java() {
        let decoder = SjisTunnelDecoder::new(&synthetic_mapping(MAX_MAPPINGS)).expect("decoder");
        // Lead 0x81 / trail 0x01 -> highIndex 0, lowIndex 1, mappingIndex 0.
        assert_eq!(
            decoder.decode(&[0x81, 0x01]).expect("decode"),
            char::from_u32(0x4e00).unwrap().to_string()
        );
        // Trail 0x2c (',') is 44 and reserved in the canonical profile.
        assert!(matches!(
            decoder.decode(&[0x81, 0x2c]),
            Err(DecodeError::Invalid(_))
        ));
        // Trail 0x2d (45) skips reserved 44,32,13,10,9 -> lowIndex 40,
        // mappingIndex 39.
        assert_eq!(
            decoder.decode(&[0x81, 0x2d]).expect("decode"),
            char::from_u32(0x4e00 + 39).unwrap().to_string()
        );
        // Last canonical pair: lead 0xfb (row 58), trail 0x3f (col 58).
        assert_eq!(
            decoder.decode(&[0xfb, 0x3f]).expect("decode"),
            char::from_u32(0x4e00 + MAX_MAPPINGS as u32 - 1)
                .unwrap()
                .to_string()
        );
        // 0xfc is a lead byte but row 59 exceeds the canonical table.
        assert!(matches!(
            decoder.decode(&[0xfc, 0x3f]),
            Err(DecodeError::Invalid(_))
        ));
    }

    #[test]
    fn short_mapping_table_reports_out_of_range_entry() {
        let decoder = SjisTunnelDecoder::new(&synthetic_mapping(4)).expect("decoder");
        let error = decoder.decode(&[0x81, 0x05]).expect_err("out of range");
        assert!(matches!(error, DecodeError::Invalid(_)));
    }

    #[test]
    fn special_single_bytes_match_windows_cp932() {
        let decoder = SjisTunnelDecoder::new(&[]).expect("decoder");
        let decoded = decoder
            .decode(&[0x80, 0xa0, 0xfd, 0xfe, 0xff])
            .expect("decode");
        assert_eq!(decoded, "\u{80}\u{f8f0}\u{f8f1}\u{f8f2}\u{f8f3}");
        let ascii = decoder.decode(b"abc").expect("ascii");
        assert_eq!(ascii, "abc");
        let kana = decoder.decode(&[0xb1, 0xa1, 0xdf]).expect("kana");
        assert_eq!(kana, "\u{ff71}\u{ff61}\u{ff9f}");
    }

    #[test]
    fn ordinary_runs_decode_with_cp932() {
        let decoder = SjisTunnelDecoder::new(&[]).expect("decoder");
        let (bytes, _, _) = SHIFT_JIS.encode("日本語");
        assert_eq!(decoder.decode(&bytes).expect("decode"), "日本語");
        // Mixed ordinary + single-byte ASCII stay in order.
        let mut mixed = Vec::from(b"a".as_slice());
        mixed.extend_from_slice(&bytes);
        mixed.push(b'z');
        assert_eq!(decoder.decode(&mixed).expect("decode"), "a日本語z");
    }

    #[test]
    fn malformed_and_truncated_inputs_are_errors() {
        let decoder = SjisTunnelDecoder::new(&synthetic_mapping(MAX_MAPPINGS)).expect("decoder");
        assert!(matches!(
            decoder.decode(&[0x81]),
            Err(DecodeError::Invalid(_))
        ));
        assert!(matches!(
            decoder.decode(&[0x81, 0x00]),
            Err(DecodeError::Invalid(_))
        ));
        assert!(matches!(
            decoder.decode(&[0x81, 0x09]), // reserved TAB trail
            Err(DecodeError::Invalid(_))
        ));
        // 0x81 0xad is an ordinary (non-tunnel) CP932 pair; the codec rejects it.
        let mut invalid = vec![0x81, 0xad];
        assert!(matches!(
            decoder.decode(&invalid),
            Err(DecodeError::Invalid(_))
        ));
        invalid.clear();
        // Lone lead inside an otherwise ordinary run at end of input.
        assert!(matches!(
            decoder.decode(&[0x41, 0x82]),
            Err(DecodeError::Invalid(_))
        ));
    }

    #[test]
    fn uif_substitutions_are_opt_in() {
        let uif = br#"{"character_substitution":{"enable":false,"source_characters":"\u4e00","target_characters":"\u4e8c"}}"#;
        let decoder = GameTextDecoder::from_bytes(&[], Some(uif)).expect("decoder");
        assert_eq!(decoder.substitution_len(), 0);

        let uif = br#"{"character_substitution":{"enable":true,"source_characters":"\u4e00","target_characters":"\u4e8c"}}"#;
        let decoder = GameTextDecoder::from_bytes(&[], Some(uif)).expect("decoder");
        assert_eq!(decoder.substitution_len(), 1);
        let (bytes, _, _) = SHIFT_JIS.encode("一");
        assert_eq!(decoder.decode(&bytes).expect("decode"), "二");

        let bad = br#"{"character_substitution":{"enable":true,"source_characters":"ab","target_characters":"c"}}"#;
        assert!(matches!(
            GameTextDecoder::from_bytes(&[], Some(bad)),
            Err(DecodeError::Invalid(_))
        ));
    }
}
