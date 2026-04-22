use std::io::{self, Write};

use db_client_rust::{Client, ClientTlsConfig};
use db_config::TlsMode;

use crate::cli::ShellConfig;
use crate::render::print_result_set;

pub(crate) async fn run_shell(config: ShellConfig) -> Result<(), Box<dyn std::error::Error>> {
    config.validate()?;
    let mut client = if config.tls_mode == TlsMode::Require {
        Client::connect_tls(
            &config.addr,
            &config.username,
            &config.password,
            &ClientTlsConfig {
                ca_cert_path: config.tls_ca_cert_path.clone().expect("validated tls ca path"),
                server_name: config.tls_server_name.clone(),
            },
        )
        .await?
    } else {
        Client::connect(&config.addr, &config.username, &config.password).await?
    };

    if let Some(sql) = config.execute {
        execute_and_print(&mut client, &sql).await?;
        return Ok(());
    }

    println!("Connected to {} as {}.", config.addr, config.username);
    println!("Enter SQL terminated by ';'. Use \\q to quit, \\help for help.");

    let stdin = io::stdin();
    let mut statement = String::new();

    loop {
        let prompt = if statement.trim().is_empty() { "db> " } else { "db* " };
        print!("{prompt}");
        io::stdout().flush()?;

        let mut line = String::new();
        let bytes_read = stdin.read_line(&mut line)?;
        if bytes_read == 0 {
            println!();
            break;
        }

        let trimmed = line.trim();
        if statement.trim().is_empty() {
            match trimmed {
                "" => continue,
                "\\q" | "quit" | "exit" => break,
                "\\help" => {
                    print_shell_help();
                    continue;
                }
                _ => {}
            }
        }

        statement.push_str(&line);
        if !trimmed.ends_with(';') {
            continue;
        }

        let sql = std::mem::take(&mut statement);
        if let Err(error) = execute_and_print(&mut client, sql.trim()).await {
            eprintln!("{error}");
        }
    }

    Ok(())
}

async fn execute_and_print(
    client: &mut Client,
    sql: &str,
) -> Result<(), Box<dyn std::error::Error>> {
    let results = client.execute_sql_batch(sql).await?;
    for (index, result) in results.iter().enumerate() {
        if results.len() > 1 {
            println!("Result {}:", index + 1);
        }
        print_result_set(result);
    }
    Ok(())
}

fn print_shell_help() {
    println!("Commands:");
    println!("  \\q            Quit the shell");
    println!("  \\help         Show this help");
    println!("  SQL ending ;   Execute a statement");
}
