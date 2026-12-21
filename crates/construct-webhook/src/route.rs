//! One webhook route with its resolved secret, shared by verification and
//! the HTTP server without making those modules depend on each other.

/// One route and its resolved secret.
#[derive(Clone)]
pub struct Route {
    pub name: String,
    pub auth: String,
    pub secret: String,
    pub signature_header: String,
    pub max_body: usize,
    pub rate: u64,
}
