//! Rusty Downloader: a cross-platform download manager, ported from Xtreme Download Manager.

// Release builds of the GUI open no console window on Windows; the terminal commands attach to the
// console they were started from instead (see `attach_console`).
#![cfg_attr(
    all(windows, not(debug_assertions), feature = "gui"),
    windows_subsystem = "windows"
)]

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

/// On Windows a GUI-subsystem program has no console; reuse the parent's, when there is one, so
/// `get` and `daemon` print to the terminal that started them.
#[cfg(windows)]
fn attach_console() {
    use windows_sys::Win32::System::Console::{AttachConsole, ATTACH_PARENT_PROCESS};
    // SAFETY: plain Win32 call; fails harmlessly when there is no parent console.
    unsafe {
        AttachConsole(ATTACH_PARENT_PROCESS);
    }
}

fn main() -> anyhow::Result<()> {
    #[cfg(windows)]
    attach_console();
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
