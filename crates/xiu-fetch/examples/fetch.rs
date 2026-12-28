//! Fetches one address and says what came, for a look at a real server, which no test does:
//! `cargo run -p xiu-fetch --example fetch -- https://example.org/`

use xiu_fetch::{Request, Stop, fetch};

fn main() {
    let address = std::env::args().nth(1).unwrap_or_default();
    let request = Request {
        address: &address,
        ..Request::default()
    };
    match fetch(&request, &Stop::new(), &mut ()) {
        Ok(page) => {
            let media_type = page.media_type.as_deref().unwrap_or("no media type");
            println!(
                "{} from {}: {media_type}, {} bytes",
                page.status,
                page.address,
                page.bytes.len()
            );
        }
        Err(error) => {
            eprintln!("{error}");
            std::process::exit(1);
        }
    }
}
