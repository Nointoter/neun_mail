#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

fn main() {
    #[cfg(target_os = "windows")]
    if std::env::args().skip(1).any(|arg| arg == "--mcp") {
        std::process::exit(neun_mail_lib::run_mcp_stdio());
    }
    neun_mail_lib::run();
}
