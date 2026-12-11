use std::env;
use std::path::Path;
use std::process::{Command, Stdio};

mod package;

fn main() {
    let mut args = env::args().skip(1);
    let cmd = args.next().unwrap_or_else(|| "check-all".to_owned());
    let result = match cmd.as_str() {
        "check-all" => check_all(),
        "check-main" => check_main(),
        "check-macos" => check_macos(),
        "package-projections" => {
            package::run(args.collect()).map_err(|error| eprintln!("{error:#}"))
        }
        _ => {
            eprintln!("unknown xtask command: {cmd}");
            eprintln!("usage: cargo run -p xtask -- [check-all|check-main|check-macos|package-projections UPSTREAM DEST]");
            Err(())
        }
    };

    if result.is_err() {
        std::process::exit(1);
    }
}

fn check_all() -> Result<(), ()> {
    check_main()?;
    check_macos()?;
    Ok(())
}

fn check_main() -> Result<(), ()> {
    run(Path::new("."), "scripts/check-boundaries.sh", &[])?;
    run(Path::new("."), "cargo", &["check", "--workspace"])?;
    run(Path::new("."), "cargo", &["test", "-p", "shell-mcp"])?;
    Ok(())
}

fn check_macos() -> Result<(), ()> {
    for target in ["x86_64-apple-darwin", "aarch64-apple-darwin"] {
        if !target_installed(target) {
            println!("skip: Rust target {target} is not installed");
            continue;
        }
        run_without_host_rustflags(
            Path::new("."),
            "cargo",
            &["check", "--workspace", "--target", target],
        )?;
    }

    Ok(())
}

fn run(cwd: &Path, program: &str, args: &[&str]) -> Result<(), ()> {
    println!("$ {} {}", program, args.join(" "));
    let status = Command::new(program)
        .args(args)
        .current_dir(cwd)
        .stdin(Stdio::null())
        .status()
        .map_err(|e| {
            eprintln!("failed to run {program}: {e}");
        })?;
    if status.success() {
        Ok(())
    } else {
        eprintln!("{program} exited with {status}");
        Err(())
    }
}

fn run_without_host_rustflags(cwd: &Path, program: &str, args: &[&str]) -> Result<(), ()> {
    println!("$ {} {}", program, args.join(" "));
    let status = Command::new(program)
        .args(args)
        .current_dir(cwd)
        .stdin(Stdio::null())
        .env_remove("RUSTFLAGS")
        .env_remove("CARGO_ENCODED_RUSTFLAGS")
        .status()
        .map_err(|e| {
            eprintln!("failed to run {program}: {e}");
        })?;
    if status.success() {
        Ok(())
    } else {
        eprintln!("{program} exited with {status}");
        Err(())
    }
}

fn target_installed(target: &str) -> bool {
    installed_targets().iter().any(|t| t == target)
}

fn installed_targets() -> Vec<String> {
    let output = Command::new("rustup")
        .args(["target", "list", "--installed"])
        .output();
    match output {
        Ok(output) if output.status.success() => String::from_utf8_lossy(&output.stdout)
            .lines()
            .map(str::trim)
            .filter(|line| !line.is_empty())
            .map(str::to_owned)
            .collect(),
        _ => Vec::new(),
    }
}
