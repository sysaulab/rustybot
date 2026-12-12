pub mod fake;
pub mod protocol;
pub mod server;

pub fn version() -> &'static str {
    env!("CARGO_PKG_VERSION")
}
