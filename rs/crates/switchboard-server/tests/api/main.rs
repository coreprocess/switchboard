//! The API with a real PostgreSQL, a scripted model and a stand-in for Microsoft Entra ID.

mod access;
mod common;
mod definitions;
mod entra;
mod mcp;
mod mcp_sign_in;
mod sessions;

#[test]
fn the_checked_in_description_is_current() {
    let path = concat!(env!("CARGO_MANIFEST_DIR"), "/../../../spec/openapi.json");
    let checked_in = std::fs::read_to_string(path).expect("spec/openapi.json");
    assert!(
        checked_in == switchboard_server::openapi_json(),
        "run `cargo run -p switchboard-server -- openapi > ../spec/openapi.json`"
    );
}
