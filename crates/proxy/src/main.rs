#![cfg_attr(windows_gui_subsystem, windows_subsystem = "windows")]

use std::time::Duration;

fn main() {
    let rt = match tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
    {
        Ok(rt) => rt,
        Err(e) => {
            eprintln!("failed to start async runtime: {e}");
            std::process::exit(1);
        }
    };
    let res = rt.block_on(p429_proxy::run_from_args(
        std::env::args().skip(1).collect(),
    ));
    match res {
        Ok(()) => {
            rt.shutdown_timeout(Duration::from_millis(300));
        }
        Err(e) => {
            let msg = e.to_string();
            let is_flag_err = msg.starts_with("flag provided but not defined:")
                || msg.starts_with("bad flag syntax:")
                || msg.starts_with("flag needs an argument:")
                || msg.starts_with("invalid boolean value");
            eprintln!("{msg}");
            rt.shutdown_timeout(Duration::from_millis(300));
            std::process::exit(if is_flag_err { 2 } else { 1 });
        }
    }
}
