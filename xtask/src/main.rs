mod generate_docs;

use clap::{Parser, Subcommand};

#[derive(Parser)]
struct Xtask {
    #[clap(subcommand)]
    cmd: Command,
}

#[derive(Subcommand)]
enum Command {
    GenerateDocs,
}

fn main() {
    match Xtask::parse().cmd {
        Command::GenerateDocs => generate_docs::run(),
    }
}
