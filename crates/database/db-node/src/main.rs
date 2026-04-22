mod cli;
mod render;
mod server;
mod shell;

#[cfg(test)]
mod tests;

use cli::{Command, parse_cli_args};

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    match parse_cli_args(std::env::args().skip(1))? {
        Command::Serve => server::run_server().await?,
        Command::Shell(config) => shell::run_shell(config).await?,
    }
    Ok(())
}
