fn main() -> Result<(), Box<dyn std::error::Error>> {
    // Кодогенерация Rust-кода из .proto при сборке крейта.
    tonic_build::configure()
        .build_server(true)
        .build_client(true)
        .compile_protos(
            &["../../proto/subbox.proto"],
            &["../../proto"],
        )?;
    println!("cargo:rerun-if-changed=../../proto/subbox.proto");
    Ok(())
}
