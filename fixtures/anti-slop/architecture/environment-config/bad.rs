fn configured_value() -> Result<String, std::env::VarError> {
    std::env::var("SODA_MODE")
}
