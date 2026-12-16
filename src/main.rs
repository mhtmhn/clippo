mod store;
mod transfer;
mod ui;

use anyhow::{bail, Context, Result};

fn run() -> Result<()> {
    let mut args = std::env::args().skip(1);
    match args.next().as_deref() {
        None => ui::run(),
        Some("capture") => {
            let mime = args.next().context("capture requires a MIME type")?;
            let seen = args
                .next()
                .map(|s| s.parse())
                .transpose()?
                .unwrap_or_else(store::now);
            store::ingest(&mime, std::io::stdin().lock(), seen)
        }
        Some("forget-current") => {
            let at = args
                .next()
                .context("missing selection timestamp")?
                .parse()?;
            store::Store::open(store::data_dir()?)?.select(None, at)
        }
        Some("clear") => store::Store::open(store::data_dir()?)?.clear(),
        Some("stats") => {
            let (count, bytes) = store::Store::open(store::data_dir()?)?.stats()?;
            println!("{count} items, {bytes} payload bytes");
            Ok(())
        }
        Some("--version" | "-V") => {
            println!("clippo {}", env!("CARGO_PKG_VERSION"));
            Ok(())
        }
        Some("--help" | "-h") => {
            println!("Clippo — local clipboard history\n\nclippo                 Toggle history\nclippo stats           Show history size\nclippo clear           Delete all saved history\nclippo capture MIME    Read one item from stdin");
            Ok(())
        }
        Some(arg) => bail!("Unknown argument {arg}. Use clippo --help."),
    }
}

fn main() -> std::process::ExitCode {
    match run() {
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err(err) => {
            eprintln!("Clippo: {err:#}");
            std::process::ExitCode::FAILURE
        }
    }
}
