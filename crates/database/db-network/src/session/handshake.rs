fn validate_client_hello(hello: &ClientHello) -> Result<()> {
    if hello.protocol_major != PROTOCOL_VERSION_MAJOR
        || hello.protocol_minor != PROTOCOL_VERSION_MINOR
    {
        return Err(DbError::protocol(format!(
            "client requested unsupported protocol version {}.{}",
            hello.protocol_major, hello.protocol_minor
        )));
    }
    Ok(())
}
