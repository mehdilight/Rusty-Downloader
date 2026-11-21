//! Rusty Downloader: a cross-platform download manager, ported from Xtreme Download Manager.

mod cli;
#[cfg(feature = "gui")]
mod gui;

use clap::{Parser, Subcommand};

#[derive(Parser)]
#[command(
    name = "rusty-downloader",
    version,
    about = "A fast, cross-platform download manager",
    args_conflicts_with_subcommands = true
)]
struct Args {
    #[command(subcommand)]
    command: Option<Command>,
    /// Links to add (opens the app, or hands them to the running one).
    urls: Vec<String>,
}

#[derive(Subcommand)]
enum Command {
    /// Download one link in the terminal, with a progress bar.
    Get(cli::GetArgs),
    /// Run without a window: the queue and the browser integration only.
    Daemon {
        /// Links to add.
        urls: Vec<String>,
    },
    /// Open the window (the default).
    Gui {
        /// Links to add.
        urls: Vec<String>,
    },
}

fn main() -> anyhow::Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| "info,hyper=warn,reqwest=warn".into()),
        )
        .with_writer(std::io::stderr)
        .init();
    let args = Args::parse();
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()?;
    match args.command {
        Some(Command::Get(get)) => runtime.block_on(cli::get(get)),
        Some(Command::Daemon { urls }) => runtime.block_on(cli::daemon(urls)),
        Some(Command::Gui { urls }) => run_gui(runtime, urls),
        None => run_gui(runtime, args.urls),
    }
}

fn run_gui(runtime: tokio::runtime::Runtime, urls: Vec<String>) -> anyhow::Result<()> {
    #[cfg(feature = "gui")]
    return gui::run(runtime, urls);
    #[cfg(not(feature = "gui"))]
    return runtime.block_on(cli::daemon(urls));
}
