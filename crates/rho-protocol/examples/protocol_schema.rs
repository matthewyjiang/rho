//! Prints the protocol's JSON Schema; `schema/protocol.json` is its output.

fn main() {
    print!("{}", rho_protocol::schema::document_text());
}
