fn usage() -> ! {
    eprintln!("Usage: bgx-adapter-v2-worker --package <explicit-sdk-package-root> [--trusted-compilation-cache <directory>]");
    std::process::exit(2)
}

fn main() {
    let mut arguments = std::env::args_os().skip(1);
    let root = match (arguments.next(), arguments.next()) {
        (Some(flag), Some(path)) if flag == "--package" => std::path::PathBuf::from(path),
        _ => usage(),
    };
    let cache = match (arguments.next(), arguments.next(), arguments.next()) {
        (None, None, None) => None,
        (Some(flag), Some(path), None) if flag == "--trusted-compilation-cache" => {
            Some(std::path::PathBuf::from(path))
        }
        _ => usage(),
    };
    if let Err(error) = bgx_adapter_v2_runtime::server::run_stdio_with_trusted_compilation_cache(
        &root,
        cache.as_deref(),
    ) {
        eprintln!("SDK worker failed: {error}");
        std::process::exit(1);
    }
}
