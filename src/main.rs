fn main() {
    match whychanged::cli::dispatch(whychanged::cli::parse()) {
        Ok(code) => std::process::exit(code),
        Err(error) => {
            eprintln!(
                "whychanged: {}",
                whychanged::diagnostics::sanitize_text(&error.to_string())
            );
            std::process::exit(2);
        }
    }
}
