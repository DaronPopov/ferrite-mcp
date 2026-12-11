use anyhow::{bail, Result};
use ferrite_projections::{request, Operation};

pub fn run(args: &[String]) -> Result<()> {
    let args: Vec<_> = args.iter().map(String::as_str).collect();
    let (operation, start) = match args.as_slice() {
        ["runtime", "start"] => (Operation::Status { id: None }, true),
        ["runtime", "status"] => (Operation::Status { id: None }, false),
        ["runtime", "stop"] => (Operation::Stop, false),
        ["canvas"] => (Operation::Show { id: None }, true),
        ["projections", "list"] => (Operation::List, true),
        ["projections", "register", root, tail @ ..] => {
            let (manifest, authorize) = match tail {
                [] => (None, false),
                ["--authorize"] => (None, true),
                [name] => (Some((*name).to_owned()), false),
                [name, "--authorize"] => (Some((*name).to_owned()), true),
                _ => bail!("Usage: ferrite projections register ROOT [MANIFEST] [--authorize]"),
            };
            (Operation::Register { root: std::env::current_dir()?.join(root), manifest, authorize }, true)
        }
        ["projections", command, id] => {
            let id = (*id).to_owned();
            let operation = match *command {
                "get" => Operation::Get { id },
                "refresh" => Operation::Refresh { id },
                "show" => Operation::Show { id: Some(id) },
                "status" => Operation::Status { id: Some(id) },
                "remove" => Operation::Remove { id },
                _ => bail!("Unknown projections command: {command}"),
            };
            (operation, true)
        }
        _ => bail!("Usage: ferrite runtime start|status|stop, ferrite canvas, or ferrite projections register|list|get|refresh|show|status|remove"),
    };
    let response = request(operation, start)?;
    println!("{}", serde_json::to_string(&response)?);
    Ok(())
}
