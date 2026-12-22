#![cfg_attr(windows_gui_subsystem, windows_subsystem = "windows")]

#[tokio::main(flavor = "multi_thread")]
async fn main() {
    if let Err(e) = p429_proxy::run_from_args(std::env::args().skip(1).collect()).await {
        let msg = e.to_string();
        let is_flag_err = msg.starts_with("flag provided but not defined:")
            || msg.starts_with("bad flag syntax:")
            || msg.starts_with("flag needs an argument:")
            || msg.starts_with("invalid boolean value");
        eprintln!("{msg}");
        std::process::exit(if is_flag_err { 2 } else { 1 });
    }
}
