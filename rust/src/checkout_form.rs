use std::error::Error;
use std::fmt;

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum CheckoutFormPolicy {
    Preserve,
    Lf,
    Crlf,
    UnsupportedFilter { filter: String },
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
            Self::UnsupportedFilter { filter } => Err(CheckoutFormError::UnsupportedFilter {
                filter: filter.clone(),
            }),
        }
    }

    pub fn clean(&self, bytes: &[u8]) -> Result<Vec<u8>, CheckoutFormError> {
        match self {
            Self::Preserve => Ok(bytes.to_vec()),
            Self::Lf | Self::Crlf => Ok(to_lf(bytes)),
            Self::UnsupportedFilter { filter } => Err(CheckoutFormError::UnsupportedFilter {
                filter: filter.clone(),
            }),
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum CheckoutFormError {
    UnsupportedFilter { filter: String },
    UnsupportedAttribute { attribute: String, value: String },
    MalformedAttribute { attribute: String, value: String },
    MalformedConfig { key: String, value: String },
}

impl fmt::Display for CheckoutFormError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::UnsupportedFilter { filter } => {
                write!(formatter, "unsupported checkout filter: {filter}")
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
    use super::{convert_checkout_form, CheckoutFormError, CheckoutFormPolicy};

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
}
