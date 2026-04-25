use std::io::{self, Write};

use db_client_rust::{Client, ClientTlsConfig};
use db_config::TlsMode;
use rustyline::{DefaultEditor, error::ReadlineError};

use crate::cli::ShellConfig;
use crate::render::print_result_set;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum ShellDirective {
    Quit,
    Help,
    Reset,
    ClearTerminal,
    Tables,
    Schema(String),
    Indexes(Option<String>),
    Timing,
}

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

    let mut editor = DefaultEditor::new()?;
    let mut statement = String::new();
    let mut timing_enabled = false;

    loop {
        let prompt = if statement.trim().is_empty() { "db> " } else { "db* " };
        let mut line = match editor.readline(prompt) {
            Ok(line) => line,
            Err(ReadlineError::Interrupted) => {
                if statement.trim().is_empty() {
                    println!("Use \\q to quit.");
                } else {
                    statement.clear();
                    println!("Statement cleared.");
                }
                continue;
            }
            Err(ReadlineError::Eof) => {
                println!();
                break;
            }
            Err(error) => return Err(Box::new(error)),
        };

        let trimmed = line.trim().to_string();
        if trimmed.is_empty() && statement.trim().is_empty() {
            continue;
        }
        if !trimmed.is_empty() {
            let _ = editor.add_history_entry(trimmed.as_str());
        }
        line.push('\n');

        if let Some(directive) = parse_shell_directive(&trimmed) {
            match directive {
                ShellDirective::Quit => break,
                ShellDirective::Help => {
                    print_shell_help();
                    continue;
                }
                ShellDirective::Reset => {
                    if !statement.trim().is_empty() {
                        statement.clear();
                        println!("Statement cleared.");
                    }
                    continue;
                }
                ShellDirective::ClearTerminal => {
                    clear_terminal()?;
                    continue;
                }
                ShellDirective::Tables => {
                    execute_and_print(&mut client, "SHOW TABLES;").await?;
                    continue;
                }
                ShellDirective::Schema(table) => {
                    execute_and_print(&mut client, &format!("SHOW SCHEMA {table};")).await?;
                    continue;
                }
                ShellDirective::Indexes(table) => {
                    let sql = table
                        .map(|table| format!("SHOW INDEXES {table};"))
                        .unwrap_or_else(|| "SHOW INDEXES;".to_string());
                    execute_and_print(&mut client, &sql).await?;
                    continue;
                }
                ShellDirective::Timing => {
                    timing_enabled = !timing_enabled;
                    println!("Timing is {}.", if timing_enabled { "on" } else { "off" });
                    continue;
                }
            }
        }

        let starts_new_statement = statement.trim().is_empty();
        if starts_new_statement && !starts_supported_sql_statement(&trimmed) {
            eprintln!(
                "Unrecognized input. SQL must start with SELECT, CREATE, INSERT, UPDATE, DELETE, DROP, ALTER, BEGIN, COMMIT, ROLLBACK, EXPLAIN, SHOW, CHECKPOINT, VACUUM, or BACKUP."
            );
            continue;
        }

        statement.push_str(&line);
        if !trimmed.ends_with(';') && !starts_new_statement {
            continue;
        }

        let sql = std::mem::take(&mut statement);
        let started = std::time::Instant::now();
        if let Err(error) = execute_and_print(&mut client, sql.trim()).await {
            eprintln!("{error}");
        } else if timing_enabled {
            println!("Time: {} ms", started.elapsed().as_millis());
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
    println!("  \\q, quit, exit       Quit the shell");
    println!("  \\help                Show this help");
    println!("  \\r, \\reset           Clear the current statement");
    println!("  clear, cls, \\clear   Clear the terminal");
    println!("  \\tables              List tables");
    println!("  \\schema TABLE        Show table columns");
    println!("  \\indexes [TABLE]     Show indexes");
    println!("  \\timing              Toggle query timing");
    println!("  SQL                  Execute a single-line statement; ';' is optional");
    println!("  SQL ending ;         Execute a continued or multi-statement input");
}

pub(crate) fn parse_shell_directive(input: &str) -> Option<ShellDirective> {
    match input.trim() {
        "\\q" | "quit" | "exit" => Some(ShellDirective::Quit),
        "\\help" => Some(ShellDirective::Help),
        "\\r" | "\\reset" => Some(ShellDirective::Reset),
        "\\clear" | "\\cls" | "clear" | "cls" => Some(ShellDirective::ClearTerminal),
        "\\tables" => Some(ShellDirective::Tables),
        "\\timing" => Some(ShellDirective::Timing),
        _ => {
            let parts = input.split_whitespace().collect::<Vec<_>>();
            match parts.as_slice() {
                ["\\schema", table] => Some(ShellDirective::Schema((*table).to_string())),
                ["\\indexes"] => Some(ShellDirective::Indexes(None)),
                ["\\indexes", table] => Some(ShellDirective::Indexes(Some((*table).to_string()))),
                _ => None,
            }
        }
    }
}

pub(crate) fn starts_supported_sql_statement(input: &str) -> bool {
    let Some(keyword) = input
        .trim_start()
        .split(|character: char| !character.is_ascii_alphabetic())
        .find(|part| !part.is_empty())
    else {
        return false;
    };

    matches!(
        keyword.to_ascii_uppercase().as_str(),
        "SELECT"
            | "CREATE"
            | "INSERT"
            | "UPDATE"
            | "DELETE"
            | "DROP"
            | "ALTER"
            | "BEGIN"
            | "COMMIT"
            | "ROLLBACK"
            | "EXPLAIN"
            | "SHOW"
            | "CHECKPOINT"
            | "VACUUM"
            | "BACKUP"
    )
}

fn clear_terminal() -> io::Result<()> {
    print!("\x1B[2J\x1B[H");
    io::stdout().flush()
}
