mod game;
mod screen;
mod server;
mod sheet;
mod speech;
mod video;

fn main() -> anyhow::Result<()> {
    // An argument need not be text; then it is none of ours.
    match std::env::args_os().nth(1).and_then(|a| a.into_string().ok()).as_deref() {
        Some("mcp") => server::serve(),
        Some("--version") => {
            println!("seyir {}", env!("CARGO_PKG_VERSION"));
            Ok(())
        }
        _ => {
            eprintln!(
                "Seyir lets Claude watch videos and play games.\n\nseyir mcp        speak MCP over standard input and output\nseyir --version"
            );
            std::process::exit(2)
        }
    }
}
