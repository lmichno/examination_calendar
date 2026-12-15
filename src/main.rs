use clap::{Parser, Subcommand};

/// Public exam calendar.
#[derive(Parser)]
#[command(name = "terminy", version, about)]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Run the web server and calendar sync
    Serve,
    /// Manage own data in the database
    Admin,
    /// Check that the server responds (for container healthcheck)
    Healthcheck,
}

fn main() {
    let cli = Cli::parse();
    match cli.command {
        Command::Serve => todo!("serve"),
        Command::Admin => todo!("admin"),
        Command::Healthcheck => todo!("healthcheck"),
    }
}
