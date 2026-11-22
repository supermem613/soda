use serde_json::{json, Value};
use soda_rs::config::{ConfigFile, CONFIG_VERSION};

#[test]
fn canonicalizes_nullable_sidequest_config() {
    let expected = json!({
        "version": CONFIG_VERSION,
        "sidequest": {
            "enabled": "false"
        }
    });
    let inputs = [
        json!({
            "version": CONFIG_VERSION,
            "sidequest": {
                "enabled": "false",
                "root": null,
                "setup": null,
                "sparse": null,
                "finishCheck": null
            }
        }),
        json!({
            "version": CONFIG_VERSION,
            "sidequest": {
                "enabled": "false"
            }
        }),
    ];

    for input in inputs {
        let config: ConfigFile = serde_json::from_value(input).expect("deserialize config");
        let actual: Value = serde_json::to_value(config).expect("serialize config");
        assert_eq!(actual, expected, "SIDEQUEST_CANONICAL_WRITE");
    }
}

#[test]
fn preserves_populated_sidequest_config() {
    let input = json!({
        "version": CONFIG_VERSION,
        "sidequest": {
            "enabled": "false",
            "root": "C:\\sidequests",
            "setup": "off",
            "sparse": "src,docs",
            "finishCheck": "off"
        }
    });
    let config: ConfigFile = serde_json::from_value(input.clone()).expect("deserialize config");
    let actual: Value = serde_json::to_value(config).expect("serialize config");

    assert_eq!(actual, input);
}
