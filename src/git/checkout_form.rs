use std::error::Error;
use std::fmt;

pub(crate) fn automatic_checkout_preserves_bytes(bytes: &[u8]) -> bool {
    let bytes = bytes.strip_suffix(b"\x1a").unwrap_or(bytes);
    if bytes.iter().any(|byte| matches!(byte, b'\0' | b'\r')) {
        return true;
    }
    let (printable, nonprintable) =
        bytes
            .iter()
            .fold((0usize, 0usize), |counts, byte| match byte {
                b'\n' => counts,
                b'\t' | b'\x0c' | b'\x0b' | b'\x08' | b'\x1b' => (counts.0 + 1, counts.1),
                _ if byte.is_ascii_control() => (counts.0, counts.1 + 1),
                _ => (counts.0 + 1, counts.1),
            });
    // This is libgit2's full-buffer CRLF-filter classification, not a file-size cap.
    // Its 1:128 boundary is checked against native checkout in the sidequest guards.
    nonprintable > printable / 128
}

/// Expands the first `$Id...$` marker to `$Id: <oid> $`, matching libgit2's
/// `ident` smudge filter (`ident_insert_id` in `libgit2/src/libgit2/ident.c`).
pub(crate) fn expand_checkout_ident(bytes: &[u8], oid_hex: &str) -> Vec<u8> {
    if is_binary_for_ident(bytes) {
        return bytes.to_vec();
    }
    let Some((id_start, id_end)) = find_ident_span(bytes) else {
        return bytes.to_vec();
    };
    let mut out = Vec::with_capacity(bytes.len() - (id_end - id_start) + 7 + oid_hex.len());
    out.extend_from_slice(&bytes[..id_start]);
    out.extend_from_slice(b"$Id: ");
    out.extend_from_slice(oid_hex.as_bytes());
    out.extend_from_slice(b" $");
    out.extend_from_slice(&bytes[id_end..]);
    out
}

fn is_binary_for_ident(bytes: &[u8]) -> bool {
    // WHY: libgit2's git_str_is_binary inspects the first 8000 bytes (GIT_FILTER_BYTES_TO_CHECK_NUL).
    let sample = &bytes[..bytes.len().min(8000)];
    if sample.contains(&0) {
        return true;
    }
    let (printable, nonprintable) =
        sample
            .iter()
            .fold((0usize, 0usize), |counts, byte| match byte {
                b'\n' | b'\r' | b'\t' | b'\x0c' | b'\x0b' | b'\x08' | b'\x1b' => {
                    (counts.0 + 1, counts.1)
                }
                _ if byte.is_ascii_control() => (counts.0, counts.1 + 1),
                _ => (counts.0 + 1, counts.1),
            });
    nonprintable > printable / 128
}

fn find_ident_span(bytes: &[u8]) -> Option<(usize, usize)> {
    let mut cursor = 0usize;
    while bytes.len().saturating_sub(cursor) > 3 {
        let rel_dollar = bytes[cursor..].iter().position(|&b| b == b'$')?;
        let dollar = cursor + rel_dollar;
        let after = dollar + 1;
        if bytes.len().saturating_sub(after) < 3 {
            return None;
        }
        if bytes[after] == b'I' && bytes[after + 1] == b'd' {
            let search_start = after + 2;
            let close_rel = bytes[search_start..].iter().position(|&b| b == b'$')?;
            return Some((dollar, search_start + close_rel + 1));
        }
        cursor = after;
    }
    None
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum CheckoutTextAttr {
    Unspecified,
    Set,
    Unset,
    Auto,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum CheckoutEolAttr {
    Unspecified,
    Unset,
    Lf,
    Crlf,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum AutoCrlfPolicy {
    Disabled,
    Enabled,
    Input,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum CoreEolPolicy {
    Native,
    Lf,
    Crlf,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum WorktreeEolMode {
    Preserve,
    CrlfExact,
    CrlfAuto,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct CheckoutEolInputs {
    pub text: CheckoutTextAttr,
    pub eol: CheckoutEolAttr,
    pub autocrlf: AutoCrlfPolicy,
    pub core_eol: Option<CoreEolPolicy>,
}

impl CheckoutTextAttr {
    pub fn parse_value(value: &str) -> Result<Self, CheckoutFormError> {
        if value.eq_ignore_ascii_case("true") {
            Ok(Self::Set)
        } else if value.eq_ignore_ascii_case("false") {
            Ok(Self::Unset)
        } else if value.eq_ignore_ascii_case("auto") {
            Ok(Self::Auto)
        } else {
            Err(CheckoutFormError::MalformedAttribute {
                attribute: "text".to_owned(),
                value: value.to_owned(),
            })
        }
    }
}

impl CheckoutEolAttr {
    pub fn parse_value(value: &str) -> Result<Self, CheckoutFormError> {
        if value.eq_ignore_ascii_case("lf") {
            Ok(Self::Lf)
        } else if value.eq_ignore_ascii_case("crlf") {
            Ok(Self::Crlf)
        } else {
            Err(CheckoutFormError::MalformedAttribute {
                attribute: "eol".to_owned(),
                value: value.to_owned(),
            })
        }
    }
}

impl AutoCrlfPolicy {
    pub fn parse_config(value: Option<&str>) -> Result<Self, CheckoutFormError> {
        match value {
            None => Ok(Self::Disabled),
            Some(raw) if raw.eq_ignore_ascii_case("true") => Ok(Self::Enabled),
            Some(raw) if raw.eq_ignore_ascii_case("input") => Ok(Self::Input),
            Some(raw) if raw.eq_ignore_ascii_case("false") => Ok(Self::Disabled),
            Some(raw) => Err(CheckoutFormError::MalformedConfig {
                key: "core.autocrlf".to_owned(),
                value: raw.to_owned(),
            }),
        }
    }
}

impl CoreEolPolicy {
    pub fn parse_config(value: Option<&str>) -> Result<Option<Self>, CheckoutFormError> {
        match value {
            None => Ok(None),
            Some(raw) if raw.eq_ignore_ascii_case("lf") => Ok(Some(Self::Lf)),
            Some(raw) if raw.eq_ignore_ascii_case("crlf") => Ok(Some(Self::Crlf)),
            Some(raw) if raw.eq_ignore_ascii_case("native") => Ok(Some(Self::Native)),
            Some(raw) => Err(CheckoutFormError::MalformedConfig {
                key: "core.eol".to_owned(),
                value: raw.to_owned(),
            }),
        }
    }
}

impl CheckoutEolInputs {
    pub fn resolve_checkout_form_policy(
        self,
        encoding: Option<CheckoutEncoding>,
    ) -> CheckoutFormPolicy {
        let base = if matches!(self.text, CheckoutTextAttr::Unset)
            || matches!(self.eol, CheckoutEolAttr::Unset)
        {
            CheckoutFormPolicy::Preserve
        } else {
            match self.eol {
                CheckoutEolAttr::Lf => CheckoutFormPolicy::Lf,
                CheckoutEolAttr::Crlf => CheckoutFormPolicy::Crlf,
                CheckoutEolAttr::Unset => CheckoutFormPolicy::Preserve,
                CheckoutEolAttr::Unspecified => match self.autocrlf {
                    AutoCrlfPolicy::Enabled => CheckoutFormPolicy::Crlf,
                    AutoCrlfPolicy::Input => CheckoutFormPolicy::Lf,
                    AutoCrlfPolicy::Disabled => match self.core_eol {
                        None => CheckoutFormPolicy::Preserve,
                        Some(CoreEolPolicy::Lf) => CheckoutFormPolicy::Lf,
                        Some(CoreEolPolicy::Crlf) => CheckoutFormPolicy::Crlf,
                        Some(CoreEolPolicy::Native) => {
                            if cfg!(windows) {
                                CheckoutFormPolicy::Crlf
                            } else {
                                CheckoutFormPolicy::Lf
                            }
                        }
                    },
                },
            }
        };
        CheckoutFormPolicy::with_encoding(encoding, base)
    }

    pub fn resolve_gix_eol(
        self,
    ) -> (
        gix_filter::eol::AttributesDigest,
        gix_filter::eol::Configuration,
    ) {
        use gix_filter::eol::{AttributesDigest, AutoCrlf, Configuration, Mode};

        let auto_crlf = match self.autocrlf {
            AutoCrlfPolicy::Enabled => AutoCrlf::Enabled,
            AutoCrlfPolicy::Input => AutoCrlf::Input,
            AutoCrlfPolicy::Disabled => AutoCrlf::Disabled,
        };
        let eol_mode = match self.core_eol {
            Some(CoreEolPolicy::Lf) => Some(Mode::Lf),
            Some(CoreEolPolicy::Crlf) => Some(Mode::CrLf),
            None | Some(CoreEolPolicy::Native) => None,
        };
        let config = Configuration {
            auto_crlf,
            eol: eol_mode,
        };
        let digest = if matches!(self.text, CheckoutTextAttr::Unset)
            || matches!(self.eol, CheckoutEolAttr::Unset)
        {
            AttributesDigest::Binary
        } else {
            let automatic = matches!(self.text, CheckoutTextAttr::Auto);
            match self.eol {
                CheckoutEolAttr::Crlf => {
                    if automatic {
                        AttributesDigest::TextAutoCrlf
                    } else {
                        AttributesDigest::TextCrlf
                    }
                }
                CheckoutEolAttr::Lf => {
                    if automatic {
                        AttributesDigest::TextAutoInput
                    } else {
                        AttributesDigest::TextInput
                    }
                }
                CheckoutEolAttr::Unset => AttributesDigest::Binary,
                CheckoutEolAttr::Unspecified => match self.text {
                    CheckoutTextAttr::Auto => AttributesDigest::TextAuto,
                    CheckoutTextAttr::Set => AttributesDigest::Text,
                    CheckoutTextAttr::Unset => AttributesDigest::Binary,
                    CheckoutTextAttr::Unspecified => auto_crlf.into(),
                },
            }
        };
        (digest, config)
    }

    pub fn resolve_worktree_eol_mode(self) -> WorktreeEolMode {
        use gix_filter::eol::{AttributesDigest, AutoCrlf, Mode};

        let (digest, config) = self.resolve_gix_eol();
        let config_wants_crlf = match config.auto_crlf {
            AutoCrlf::Enabled => true,
            AutoCrlf::Input => false,
            AutoCrlf::Disabled => match config.eol {
                Some(Mode::CrLf) => true,
                Some(Mode::Lf) => false,
                None => cfg!(windows),
            },
        };
        match digest {
            AttributesDigest::Binary
            | AttributesDigest::TextInput
            | AttributesDigest::TextAutoInput => WorktreeEolMode::Preserve,
            AttributesDigest::TextCrlf => WorktreeEolMode::CrlfExact,
            AttributesDigest::TextAutoCrlf => WorktreeEolMode::CrlfAuto,
            AttributesDigest::Text => {
                if config_wants_crlf {
                    WorktreeEolMode::CrlfExact
                } else {
                    WorktreeEolMode::Preserve
                }
            }
            AttributesDigest::TextAuto => {
                if config_wants_crlf {
                    WorktreeEolMode::CrlfAuto
                } else {
                    WorktreeEolMode::Preserve
                }
            }
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum CheckoutFormPolicy {
    Preserve,
    Lf,
    Crlf,
    Encoded {
        encoding: CheckoutEncoding,
        eol: CheckoutFormEol,
    },
    UnsupportedFilter {
        filter: String,
    },
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum CheckoutEncoding {
    Utf16Le,
    Utf16Be,
    Utf16Bom,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum CheckoutFormEol {
    Preserve,
    Lf,
    Crlf,
}

impl CheckoutEncoding {
    pub fn from_label(label: &str) -> Option<Self> {
        if label.eq_ignore_ascii_case("UTF-16LE") {
            Some(Self::Utf16Le)
        } else if label.eq_ignore_ascii_case("UTF-16BE") {
            Some(Self::Utf16Be)
        } else if label.eq_ignore_ascii_case("UTF-16") {
            Some(Self::Utf16Bom)
        } else {
            None
        }
    }

    fn label(self) -> &'static str {
        match self {
            Self::Utf16Le => "UTF-16LE",
            Self::Utf16Be => "UTF-16BE",
            Self::Utf16Bom => "UTF-16",
        }
    }
}

impl CheckoutFormPolicy {
    pub fn unsupported_filter(filter: impl Into<String>) -> Self {
        Self::UnsupportedFilter {
            filter: filter.into(),
        }
    }

    pub fn convert(&self, bytes: &[u8]) -> Result<Vec<u8>, CheckoutFormError> {
        match self {
            Self::Preserve => Ok(bytes.to_vec()),
            Self::Lf => Ok(to_lf(bytes)),
            Self::Crlf => Ok(to_crlf(bytes)),
            Self::Encoded { encoding, eol } => {
                let text = std::str::from_utf8(bytes).map_err(|error| {
                    malformed_encoding(*encoding, format!("blob is not valid UTF-8: {error}"))
                })?;
                let normalized = apply_eol(text.as_bytes(), *eol, false);
                encode_utf16(normalized.as_slice(), *encoding)
            }
            Self::UnsupportedFilter { filter } => Err(CheckoutFormError::UnsupportedFilter {
                filter: filter.clone(),
            }),
        }
    }

    pub fn clean(&self, bytes: &[u8]) -> Result<Vec<u8>, CheckoutFormError> {
        match self {
            Self::Preserve => Ok(bytes.to_vec()),
            Self::Lf | Self::Crlf => Ok(to_lf(bytes)),
            Self::Encoded { encoding, eol } => {
                let utf8 = decode_utf16(bytes, *encoding)?;
                Ok(apply_eol(&utf8, *eol, true))
            }
            Self::UnsupportedFilter { filter } => Err(CheckoutFormError::UnsupportedFilter {
                filter: filter.clone(),
            }),
        }
    }

    pub fn with_encoding(encoding: Option<CheckoutEncoding>, eol: Self) -> Self {
        let Some(encoding) = encoding else {
            return eol;
        };
        let eol = match eol {
            Self::Preserve => CheckoutFormEol::Preserve,
            Self::Lf => CheckoutFormEol::Lf,
            Self::Crlf => CheckoutFormEol::Crlf,
            Self::Encoded { eol, .. } => eol,
            policy @ Self::UnsupportedFilter { .. } => return policy,
        };
        Self::Encoded { encoding, eol }
    }

    pub fn has_encoding(&self) -> bool {
        matches!(self, Self::Encoded { .. })
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum CheckoutFormError {
    UnsupportedFilter {
        filter: String,
    },
    FilterFailed {
        filter: String,
        operation: String,
        reason: String,
    },
    UnsupportedAttribute {
        attribute: String,
        value: String,
    },
    MalformedAttribute {
        attribute: String,
        value: String,
    },
    MalformedConfig {
        key: String,
        value: String,
    },
    MalformedWorkingTreeEncoding {
        encoding: String,
        reason: String,
    },
}

impl fmt::Display for CheckoutFormError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::UnsupportedFilter { filter } => {
                write!(formatter, "unsupported checkout filter: {filter}")
            }
            Self::FilterFailed {
                filter,
                operation,
                reason,
            } => {
                write!(formatter, "filter '{filter}' {operation} failed: {reason}")
            }
            Self::UnsupportedAttribute { attribute, value } => {
                write!(
                    formatter,
                    "unsupported checkout attribute {attribute}={value}"
                )
            }
            Self::MalformedAttribute { attribute, value } => {
                write!(
                    formatter,
                    "malformed checkout attribute {attribute}={value}"
                )
            }
            Self::MalformedConfig { key, value } => {
                write!(formatter, "malformed checkout config {key}={value}")
            }
            Self::MalformedWorkingTreeEncoding { encoding, reason } => write!(
                formatter,
                "malformed working-tree-encoding={encoding}: {reason}"
            ),
        }
    }
}

impl Error for CheckoutFormError {}

pub fn convert_checkout_form(
    bytes: &[u8],
    policy: &CheckoutFormPolicy,
) -> Result<Vec<u8>, CheckoutFormError> {
    policy.convert(bytes)
}

fn malformed_encoding(encoding: CheckoutEncoding, reason: String) -> CheckoutFormError {
    CheckoutFormError::MalformedWorkingTreeEncoding {
        encoding: encoding.label().to_owned(),
        reason,
    }
}

fn decode_utf16(bytes: &[u8], encoding: CheckoutEncoding) -> Result<Vec<u8>, CheckoutFormError> {
    if bytes.is_empty() {
        return Ok(Vec::new());
    }
    let (label, content) = match encoding {
        CheckoutEncoding::Utf16Le => {
            if starts_with_utf16_bom(bytes) {
                return Err(malformed_encoding(
                    encoding,
                    "a byte order mark is prohibited for an explicit-endian label".to_owned(),
                ));
            }
            ("UTF-16LE", bytes)
        }
        CheckoutEncoding::Utf16Be => {
            if starts_with_utf16_bom(bytes) {
                return Err(malformed_encoding(
                    encoding,
                    "a byte order mark is prohibited for an explicit-endian label".to_owned(),
                ));
            }
            ("UTF-16BE", bytes)
        }
        CheckoutEncoding::Utf16Bom => {
            if let Some(content) = bytes.strip_prefix(&[0xfe, 0xff]) {
                ("UTF-16BE", content)
            } else if let Some(content) = bytes.strip_prefix(&[0xff, 0xfe]) {
                ("UTF-16LE", content)
            } else {
                return Err(malformed_encoding(
                    encoding,
                    "a byte order mark is required".to_owned(),
                ));
            }
        }
    };
    let sdk_encoding = gix_filter::worktree::encoding::for_label(label).map_err(|error| {
        malformed_encoding(
            encoding,
            format!("unsupported SDK decoder {label}: {error}"),
        )
    })?;
    let mut utf8 = Vec::new();
    gix_filter::worktree::encode_to_git(
        content,
        sdk_encoding,
        &mut utf8,
        gix_filter::worktree::encode_to_git::RoundTripCheck::Skip,
    )
    .map_err(|error| malformed_encoding(encoding, error.to_string()))?;
    std::str::from_utf8(&utf8).map_err(|error| {
        malformed_encoding(encoding, format!("decoded bytes are not UTF-8: {error}"))
    })?;
    Ok(utf8)
}

fn starts_with_utf16_bom(bytes: &[u8]) -> bool {
    bytes.starts_with(&[0xfe, 0xff]) || bytes.starts_with(&[0xff, 0xfe])
}

fn encode_utf16(bytes: &[u8], encoding: CheckoutEncoding) -> Result<Vec<u8>, CheckoutFormError> {
    if bytes.is_empty() {
        return Ok(Vec::new());
    }
    let text = std::str::from_utf8(bytes).map_err(|error| {
        malformed_encoding(
            encoding,
            format!("UTF-16 input is not valid UTF-8: {error}"),
        )
    })?;
    let mut encoded = Vec::with_capacity(bytes.len().saturating_mul(2));
    match encoding {
        CheckoutEncoding::Utf16Le => {}
        CheckoutEncoding::Utf16Be => {}
        CheckoutEncoding::Utf16Bom => encoded.extend_from_slice(&[0xfe, 0xff]),
    }
    for unit in text.encode_utf16() {
        match encoding {
            CheckoutEncoding::Utf16Le => encoded.extend_from_slice(&unit.to_le_bytes()),
            CheckoutEncoding::Utf16Be | CheckoutEncoding::Utf16Bom => {
                encoded.extend_from_slice(&unit.to_be_bytes())
            }
        }
    }
    Ok(encoded)
}

fn apply_eol(bytes: &[u8], eol: CheckoutFormEol, clean: bool) -> Vec<u8> {
    match (eol, clean) {
        (CheckoutFormEol::Preserve, _) => bytes.to_vec(),
        (CheckoutFormEol::Lf, true) | (CheckoutFormEol::Crlf, true) => to_lf(bytes),
        (CheckoutFormEol::Lf, false) => to_lf(bytes),
        (CheckoutFormEol::Crlf, false) => to_crlf(bytes),
    }
}

fn to_lf(bytes: &[u8]) -> Vec<u8> {
    let mut converted = Vec::with_capacity(bytes.len());
    let mut index = 0;

    while index < bytes.len() {
        if bytes[index] == b'\r' && bytes.get(index + 1) == Some(&b'\n') {
            converted.push(b'\n');
            index += 2;
        } else {
            converted.push(bytes[index]);
            index += 1;
        }
    }

    converted
}

fn to_crlf(bytes: &[u8]) -> Vec<u8> {
    let mut converted = Vec::with_capacity(bytes.len());

    for (index, byte) in bytes.iter().copied().enumerate() {
        if byte == b'\n' && (index == 0 || bytes[index - 1] != b'\r') {
            converted.push(b'\r');
        }
        converted.push(byte);
    }

    converted
}

#[cfg(test)]
mod tests {
    use super::{
        convert_checkout_form, CheckoutEncoding, CheckoutFormEol, CheckoutFormError,
        CheckoutFormPolicy,
    };

    #[test]
    fn preserve_returns_the_input_bytes_unchanged() {
        let input = b"first\r\nsecond\nthird\r";

        assert_eq!(
            convert_checkout_form(input, &CheckoutFormPolicy::Preserve),
            Ok(input.to_vec())
        );
    }

    #[test]
    fn lf_normalizes_crlf_without_mutating_other_bytes() {
        let input = b"first\r\nsecond\nthird\r\0";

        assert_eq!(
            convert_checkout_form(input, &CheckoutFormPolicy::Lf),
            Ok(b"first\nsecond\nthird\r\0".to_vec())
        );
    }

    #[test]
    fn crlf_normalizes_lf_without_duplicating_existing_crlf() {
        let input = b"first\r\nsecond\nthird\r\0";

        assert_eq!(
            convert_checkout_form(input, &CheckoutFormPolicy::Crlf),
            Ok(b"first\r\nsecond\r\nthird\r\0".to_vec())
        );
    }

    #[test]
    fn clean_preserves_binary_bytes_and_normalizes_text_line_endings() {
        let binary = [0, b'\r', b'\n', 255];
        assert_eq!(
            CheckoutFormPolicy::Preserve.clean(&binary),
            Ok(binary.to_vec())
        );
        assert_eq!(
            CheckoutFormPolicy::Crlf.clean(b"one\r\ntwo\r\n"),
            Ok(b"one\ntwo\n".to_vec())
        );
    }

    #[test]
    fn unsupported_filter_returns_a_typed_error_before_conversion() {
        let input = b"first\nsecond";
        let policy = CheckoutFormPolicy::unsupported_filter("lfs");

        assert_eq!(
            convert_checkout_form(input, &policy),
            Err(CheckoutFormError::UnsupportedFilter {
                filter: "lfs".to_owned(),
            })
        );
    }

    #[test]
    fn encoding_composition_preserves_unsupported_filter_errors() {
        let policy = CheckoutFormPolicy::with_encoding(
            Some(CheckoutEncoding::Utf16Le),
            CheckoutFormPolicy::unsupported_filter("owned"),
        );
        let expected = CheckoutFormError::UnsupportedFilter {
            filter: "owned".to_owned(),
        };
        assert_eq!(policy.clean(b""), Err(expected.clone()));
        assert_eq!(policy.convert(b""), Err(expected));
    }

    #[test]
    fn explicit_utf16_endian_roundtrips_with_eol_conversion() {
        let policy = CheckoutFormPolicy::Encoded {
            encoding: CheckoutEncoding::Utf16Le,
            eol: CheckoutFormEol::Crlf,
        };
        let worktree = [
            b'h', 0, b'i', 0, b' ', 0, 0x3c, 0xd8, 0x0d, 0xdf, 0x0d, 0, 0x0a, 0,
        ];

        assert_eq!(policy.clean(&worktree), Ok("hi 🌍\n".as_bytes().to_vec()));
        assert_eq!(policy.convert("hi 🌍\n".as_bytes()), Ok(worktree.to_vec()));
    }

    #[test]
    fn generic_utf16_requires_and_emits_the_frozen_bom_form() {
        let policy = CheckoutFormPolicy::Encoded {
            encoding: CheckoutEncoding::Utf16Bom,
            eol: CheckoutFormEol::Lf,
        };

        assert_eq!(
            policy.clean(&[0xfe, 0xff, 0x00, b'h', 0x00, b'i', 0x00, 0x0d, 0x00, 0x0a]),
            Ok(b"hi\n".to_vec())
        );
        assert_eq!(
            policy.convert(b"hi\n"),
            Ok(vec![0xfe, 0xff, 0x00, b'h', 0x00, b'i', 0x00, 0x0a])
        );
    }

    #[test]
    fn empty_utf16_forms_preserve_empty_bytes() {
        for encoding in [
            CheckoutEncoding::Utf16Le,
            CheckoutEncoding::Utf16Be,
            CheckoutEncoding::Utf16Bom,
        ] {
            let policy = CheckoutFormPolicy::Encoded {
                encoding,
                eol: CheckoutFormEol::Lf,
            };
            assert_eq!(policy.clean(b""), Ok(Vec::new()));
            assert_eq!(policy.convert(b""), Ok(Vec::new()));
        }
    }

    #[test]
    fn malformed_utf16_inputs_return_typed_encoding_errors() {
        let explicit = CheckoutFormPolicy::Encoded {
            encoding: CheckoutEncoding::Utf16Le,
            eol: CheckoutFormEol::Lf,
        };
        let generic = CheckoutFormPolicy::Encoded {
            encoding: CheckoutEncoding::Utf16Bom,
            eol: CheckoutFormEol::Lf,
        };

        for malformed in [&[0x61][..], &[0x00, 0xd8], &[0xff, 0xfe, 0x61, 0x00]] {
            assert!(matches!(
                explicit.clean(malformed),
                Err(CheckoutFormError::MalformedWorkingTreeEncoding { .. })
            ));
        }
        assert!(matches!(
            generic.clean(&[0x61, 0x00]),
            Err(CheckoutFormError::MalformedWorkingTreeEncoding { .. })
        ));
        assert!(matches!(
            explicit.convert(&[0xff]),
            Err(CheckoutFormError::MalformedWorkingTreeEncoding { .. })
        ));
    }

    #[test]
    fn shared_worktree_eol_mode_matches_gix_filter_across_policy_matrix() {
        use super::{
            AutoCrlfPolicy, CheckoutEolAttr, CheckoutEolInputs, CheckoutTextAttr, CoreEolPolicy,
            WorktreeEolMode,
        };

        let texts = [
            CheckoutTextAttr::Unspecified,
            CheckoutTextAttr::Set,
            CheckoutTextAttr::Unset,
            CheckoutTextAttr::Auto,
        ];
        let eols = [
            CheckoutEolAttr::Unspecified,
            CheckoutEolAttr::Unset,
            CheckoutEolAttr::Lf,
            CheckoutEolAttr::Crlf,
        ];
        let autocrlfs = [
            AutoCrlfPolicy::Disabled,
            AutoCrlfPolicy::Enabled,
            AutoCrlfPolicy::Input,
        ];
        let core_eols = [
            None,
            Some(CoreEolPolicy::Native),
            Some(CoreEolPolicy::Lf),
            Some(CoreEolPolicy::Crlf),
        ];

        for text in texts {
            for eol in eols {
                for autocrlf in autocrlfs {
                    for core_eol in core_eols {
                        let inputs = CheckoutEolInputs {
                            text,
                            eol,
                            autocrlf,
                            core_eol,
                        };
                        let (digest, config) = inputs.resolve_gix_eol();
                        let mode = inputs.resolve_worktree_eol_mode();

                        let plain_lf = b"alpha\nbeta\n";
                        let mut gix_plain = Vec::new();
                        let gix_plain_changed = gix_filter::eol::convert_to_worktree(
                            plain_lf,
                            digest,
                            &mut gix_plain,
                            config,
                        )
                        .is_ok_and(|changed| changed);
                        let expected_plain: &[u8] = if gix_plain_changed {
                            gix_plain.as_slice()
                        } else {
                            plain_lf
                        };
                        let mode_plain = match mode {
                            WorktreeEolMode::Preserve => plain_lf.to_vec(),
                            WorktreeEolMode::CrlfExact | WorktreeEolMode::CrlfAuto => {
                                b"alpha\r\nbeta\r\n".to_vec()
                            }
                        };
                        assert_eq!(
                            mode_plain, expected_plain,
                            "plain LF parity failed for {inputs:?} (digest={digest:?}, mode={mode:?})"
                        );

                        let binary_like = b"alpha\0beta\n";
                        let mut gix_bin = Vec::new();
                        let gix_bin_changed = gix_filter::eol::convert_to_worktree(
                            binary_like,
                            digest,
                            &mut gix_bin,
                            config,
                        )
                        .is_ok_and(|changed| changed);
                        let expected_bin: &[u8] = if gix_bin_changed {
                            gix_bin.as_slice()
                        } else {
                            binary_like
                        };
                        let mode_bin = match mode {
                            WorktreeEolMode::Preserve | WorktreeEolMode::CrlfAuto => {
                                binary_like.to_vec()
                            }
                            WorktreeEolMode::CrlfExact => b"alpha\0beta\r\n".to_vec(),
                        };
                        assert_eq!(
                            mode_bin, expected_bin,
                            "binary-like parity failed for {inputs:?} (digest={digest:?}, mode={mode:?})"
                        );
                    }
                }
            }
        }
    }
}
