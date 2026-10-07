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

pub(super) fn expected(text: &str) -> String {
    let overrides: NativeOverrides =
        serde_json::from_str(include_str!("../fixtures/native-cli-overrides.json"))
            .expect("parse reviewed native CLI changes");
    overrides
        .replacements
        .iter()
        .fold(text.to_owned(), |text, change| {
            text.replace(&change.before, &change.after)
        })
        .replace("0.50.4", env!("CARGO_PKG_VERSION"))
}
