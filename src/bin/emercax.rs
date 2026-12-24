#![forbid(unsafe_code)]
#[path = "../runner.rs"]
mod runner;

fn main() {
    let args = std::env::args_os().skip(1).collect::<Vec<_>>();
    if args.first().is_some_and(|a| a == "--help" || a == "-h") {
        println!(
            "emercax PROGRAM [ARGS...]\nRun a local command or fetch a verified npm CLI. Use --no-install to require a local command."
        );
        return;
    }
    if args.first().is_some_and(|a| a == "--version" || a == "-V") {
        println!("{}", env!("CARGO_PKG_VERSION"));
        return;
    }
    match runner::launch(&args) {
        Ok(status) => std::process::exit(status.code().unwrap_or(1)),
        Err(e) => {
            eprintln!("emercax: {e:#}");
            std::process::exit(1)
        }
    }
}
