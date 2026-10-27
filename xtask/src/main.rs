use std::env;
use std::process::Command;

fn main() {
    let args: Vec<String> = env::args().collect();

    if args.len() < 2 {
        eprintln!("Usage: xtask <command>");
        std::process::exit(1);
    }

    let task = &args[1];

    match task.as_str() {
        "build" => {
            println!("Running cargo build -p vectra-ui");
            let status = Command::new("cargo")
                .args(["build", "-p", "vectra-ui"])
                .status()
                .expect("Failed to execute cargo build");

            if !status.success() {
                std::process::exit(status.code().unwrap_or(1));
            }
        }
        _ => {
            eprintln!("Unknown task: {}", task);
            std::process::exit(1);
        }
    }
}
