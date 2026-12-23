use a2a_protocol_server::auth::BearerTokenAuthInterceptor;

/// Build the bearer-token interceptor for the given token.
///
/// The crate compares tokens in constant time, answers `401` with a
/// `WWW-Authenticate` challenge, and leaves the public agent card reachable.
pub fn bearer_interceptor(token: &str) -> BearerTokenAuthInterceptor {
    BearerTokenAuthInterceptor::new([token.to_owned()])
}
