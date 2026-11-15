use serde::Deserialize;

#[derive(Deserialize)]
struct Payload {
    name: String,
}

fn accept_typed_payload(value: Payload) -> String {
    value.name
}
