use anyhow::{ensure, Context, Result};
use std::{env, fs, io, path::Path, process::Command};

const REVISION: &str = "53dbc50462ca8a62bae929ca22c6091a79541e0d";

pub fn run(args: Vec<String>) -> Result<()> {
    let [source, destination, options @ ..] = args.as_slice() else {
        anyhow::bail!(
            "Usage: cargo run -p xtask -- package-projections UPSTREAM DEST [--prepared-viewer]"
        );
    };
    let prepared = match options {
        [] => false,
        [option] if option == "--prepared-viewer" => true,
        _ => anyhow::bail!("Unknown package-projections option"),
    };
    ensure!(
        cfg!(target_os = "linux"),
        "Projection packaging requires Linux"
    );
    let source = Path::new(source).canonicalize()?;
    let destination = Path::new(destination);
    ensure!(!destination.exists(), "Use a new package directory");
    let head = output(
        Command::new("git")
            .current_dir(&source)
            .args(["rev-parse", "HEAD"]),
    )?;
    ensure!(
        std::str::from_utf8(&head)?.trim() == REVISION,
        "Expected upstream revision {REVISION}"
    );
    let dirty = output(
        Command::new("git")
            .current_dir(&source)
            .args(["status", "--porcelain"]),
    )?;
    ensure!(
        dirty.is_empty(),
        "Upstream checkout must have a clean source tree"
    );
    ensure!(source.join("packages/host/inspector/dist/client/mount.js").is_file(),
        "Build the pinned Projections browser assets with npm ci and npm run tools -- build packages/host/inspector before packaging");
    let upstream_target = source.join("target");
    let ferrite_target = env::current_dir()?.join("target");
    if !prepared {
        build(&source, &upstream_target, "projections-cli")?;
    }
    build(Path::new("."), &ferrite_target, "shell-bin")?;
    let upstream = upstream_target.join("release/projections");
    let version = output(Command::new(&upstream).arg("--version"))?;
    ensure!(
        std::str::from_utf8(&version)?
            .trim()
            .ends_with(&format!("-dev.{}", &REVISION[..7])),
        "Companion executable does not report the pinned source revision"
    );
    let notices = output(Command::new(&upstream).arg("licenses"))?;
    ensure!(!notices.is_empty(), "Missing bundled license notices");
    let mut digest = blake3::Hasher::new();
    io::copy(&mut fs::File::open(&upstream)?, &mut digest)?;
    let parent = destination
        .parent()
        .filter(|path| !path.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    fs::create_dir_all(parent)?;
    let staging = tempfile::Builder::new()
        .prefix(".ferrite-distribution-")
        .tempdir_in(parent)?;
    let files = staging.path();
    fs::copy(
        ferrite_target.join("release/ferrite"),
        files.join("ferrite"),
    )?;
    fs::copy(
        ferrite_target.join("release/ferrite-up"),
        files.join("ferrite-up"),
    )?;
    fs::copy(upstream, files.join("ferrite-projections"))?;
    fs::write(
        files.join("ferrite-projections.blake3"),
        format!("{}\n", digest.finalize().to_hex()),
    )?;
    fs::write(files.join("PROJECTIONS-LICENSES.txt"), notices)?;
    fs::write(files.join("PROJECTIONS-REVISION"), format!("{REVISION}\n"))?;
    fs::rename(staging.path(), destination)?;
    Ok(())
}

fn build(root: &Path, target: &Path, package: &str) -> Result<()> {
    let status = Command::new("cargo")
        .current_dir(root)
        .env("CARGO_TARGET_DIR", target)
        .args(["build", "--release", "--locked", "-p", package])
        .status()?;
    ensure!(status.success(), "{package} build failed ({status})");
    Ok(())
}

fn output(command: &mut Command) -> Result<Vec<u8>> {
    let result = command
        .output()
        .with_context(|| format!("Run {command:?}"))?;
    ensure!(
        result.status.success(),
        "{command:?}: {}",
        String::from_utf8_lossy(&result.stderr)
    );
    Ok(result.stdout)
}
