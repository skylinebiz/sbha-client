fn main() {
    std::process::exit(sbha::cli::main(std::env::args().skip(1).collect()));
}
