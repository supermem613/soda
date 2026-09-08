fn required_value(value: Option<String>) -> Result<String, &'static str> {
    value.ok_or("value is required")
}
