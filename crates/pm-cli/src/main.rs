//! Local CLI: the only trusted administrative surface. M1: status/doctor
//! stubs; init/unlock/register/grant land with the SEC-01 spike.
fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.first().map(String::as_str) {
        Some("status") => println!("memhush: M1 skeleton (no store yet)"),
        Some("doctor") => println!("memhush: M1 skeleton (no checks yet)"),
        _ => {
            eprintln!("usage: memhush <status|doctor>");
            std::process::exit(2);
        }
    }
}
