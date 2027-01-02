//! Prints what an extension file can say, as JSON, or with `page` as the page
//! on the docs site.

fn main() {
    match std::env::args().nth(1).as_deref() {
        Some("page") => print!("{}", rho_script::reference::page()),
        _ => print!("{}", rho_script::reference::json()),
    }
}
