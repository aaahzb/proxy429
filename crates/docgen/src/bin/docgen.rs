use std::path::PathBuf;
use std::process::ExitCode;

fn run() -> Result<String, String> {
    let mut check = false;
    let mut root_arg: Option<PathBuf> = None;
    let mut args = std::env::args_os().skip(1);
    while let Some(a) = args.next() {
        let s = a.to_string_lossy().to_string();
        match s.as_str() {
            "-check" | "--check" => check = true,
            "-root" | "--root" => {
                let v = args
                    .next()
                    .ok_or_else(|| format!("flag {s} needs a value"))?;
                root_arg = Some(PathBuf::from(v));
            }
            _ => {
                if let Some(rest) = s
                    .strip_prefix("--root=")
                    .or_else(|| s.strip_prefix("-root="))
                {
                    root_arg = Some(PathBuf::from(rest));
                } else {
                    return Err(format!("unexpected argument {s}"));
                }
            }
        }
    }

    let root = match root_arg {
        Some(r) => r,
        None => {
            let cwd = std::env::current_dir().map_err(|e| e.to_string())?;
            p429_docgen::workspace_root_from(&cwd).ok_or_else(|| {
                format!(
                    "Cargo.toml with [workspace] not found above {}",
                    cwd.display()
                )
            })?
        }
    };

    let (zh, en) =
        p429_docgen::load(&root.join("assets/console-doc")).map_err(|e| e.to_string())?;
    let want = p429_docgen::render_rust(&zh, &en);
    let out = root
        .join("crates")
        .join("logview")
        .join("src")
        .join("doc_generated.rs");

    if check {
        let got =
            std::fs::read_to_string(&out).map_err(|e| format!("read {}: {e}", out.display()))?;
        if got.replace("\r\n", "\n") != want {
            return Err(format!(
                "{} is stale; run cargo run -p p429-docgen --bin docgen",
                out.display()
            ));
        }
        return Ok("docgen: doc_generated.rs is in sync with assets/console-doc".to_string());
    }

    if let Some(parent) = out.parent() {
        std::fs::create_dir_all(parent).map_err(|e| format!("mkdir {}: {e}", parent.display()))?;
    }
    std::fs::write(&out, want.as_bytes()).map_err(|e| format!("write {}: {e}", out.display()))?;
    Ok(format!(
        "docgen: wrote {} ({} bytes)",
        out.display(),
        want.len()
    ))
}

fn main() -> ExitCode {
    match run() {
        Ok(msg) => {
            println!("{msg}");
            ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!("docgen: {e}");
            ExitCode::from(1)
        }
    }
}
