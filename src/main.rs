fn main() {
    match whychanged::cli::dispatch(whychanged::cli::parse()) {
        Ok(code) => std::process::exit(code),
        Err(error) => {
            eprintln!("whychanged: {error}");
            std::process::exit(2);
        }
    }
}
