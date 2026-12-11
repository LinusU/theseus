mod generated;

/// Run the game in a window, or with `serve --stdio`, driven over stdio by
/// another program (see `winapi::serve`).
pub fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.iter().any(|a| a == "serve") {
        winapi::serve::stdio(&generated::EXEDATA);
    }
    winapi::run(&generated::EXEDATA);
}
