//! Prints the forge adapter format's JSON Schema;
//! `schema/forge-adapter.json` is its output.

fn main() {
    print!("{}", rho_protocol::forge_adapter::schema::document_text());
}
