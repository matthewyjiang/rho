//! Prints the watch adapter format's JSON Schema;
//! `schema/watch-adapter.json` is its output.

fn main() {
    print!("{}", rho_protocol::watch_adapter::schema::document_text());
}
