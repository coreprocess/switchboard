//! The API with a real PostgreSQL and stand-ins for everything around it.

mod access;
mod agents;
mod common;
mod definitions;
mod entra;
mod mcp;
mod mcp_configurations;
mod mcp_sign_in;
mod pod;
mod teams;

#[test]
fn the_checked_in_description_is_current() {
    let path = concat!(env!("CARGO_MANIFEST_DIR"), "/../../../spec/openapi.json");
    let checked_in = std::fs::read_to_string(path).expect("spec/openapi.json");
    assert!(
        checked_in == switchboard_server::openapi_json(),
        "run `cargo run -p switchboard-server -- openapi > ../spec/openapi.json`"
    );
}
