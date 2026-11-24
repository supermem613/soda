use serde::Deserialize;

#[derive(Deserialize)]
struct NativeOverrides {
    replacements: Vec<Replacement>,
}

#[derive(Deserialize)]
struct Replacement {
    before: String,
    after: String,
}

pub(crate) fn expected(text: &str) -> String {
    let overrides: NativeOverrides =
        serde_json::from_str(include_str!("../fixtures/native-cli-overrides.json"))
            .expect("parse reviewed native CLI changes");
    let text = overrides
        .replacements
        .iter()
        .fold(text.to_owned(), |text, change| {
            text.replace(&change.before, &change.after)
        });
    normalize_version_banners(&text)
}

pub(crate) fn normalize_version_banners(text: &str) -> String {
    fn valid_numeric_identifier(identifier: &str) -> bool {
        !identifier.is_empty() && identifier.bytes().all(|byte| byte.is_ascii_digit())
    }

    fn valid_semver(version: &str) -> bool {
        let (version, build) = match version.split_once('+') {
            Some((version, build)) => (version, Some(build)),
            None => (version, None),
        };
        let (core, prerelease) = match version.split_once('-') {
            Some((core, prerelease)) => (core, Some(prerelease)),
            None => (version, None),
        };

        let mut core_parts = core.split('.');
        let mut core_numbers = Vec::with_capacity(3);
        for _ in 0..3 {
            let Some(part) = core_parts.next() else {
                return false;
            };
            if !valid_numeric_identifier(part) || (part.len() > 1 && part.starts_with('0')) {
                return false;
            }
            core_numbers.push(part);
        }
        if core_numbers.len() != 3 || core_parts.next().is_some() {
            return false;
        }

        if let Some(prerelease) = prerelease {
            for identifier in prerelease.split('.') {
                if identifier.is_empty()
                    || !identifier
                        .bytes()
                        .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
                {
                    return false;
                }
                if identifier.bytes().all(|byte| byte.is_ascii_digit())
                    && identifier.len() > 1
                    && identifier.starts_with('0')
                {
                    return false;
                }
            }
        }

        if let Some(build) = build {
            for identifier in build.split('.') {
                if identifier.is_empty()
                    || !identifier
                        .bytes()
                        .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
                {
                    return false;
                }
            }
        }

        true
    }

    fn normalize_line(line: &str) -> String {
        if let Some(version) = line
            .strip_prefix("sd v")
            .and_then(|rest| rest.strip_suffix(" (soda)"))
        {
            if valid_semver(version) {
                return "sd v<version> (soda)".to_owned();
            }
        }
        if let Some(version) = line.strip_prefix("sd v") {
            if valid_semver(version) {
                return "sd v<version>".to_owned();
            }
        }
        line.to_owned()
    }

    let mut normalized = String::with_capacity(text.len());
    let bytes = text.as_bytes();
    let mut line_start = 0;
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] == b'\n' || bytes[index] == b'\r' {
            normalized.push_str(&normalize_line(&text[line_start..index]));
            if bytes[index] == b'\r' && index + 1 < bytes.len() && bytes[index + 1] == b'\n' {
                normalized.push_str("\r\n");
                index += 2;
            } else {
                normalized.push(bytes[index] as char);
                index += 1;
            }
            line_start = index;
        } else {
            index += 1;
        }
    }
    if line_start < bytes.len() {
        normalized.push_str(&normalize_line(&text[line_start..]));
    }
    normalized
}
