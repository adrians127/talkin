fn main() {
    println!("cargo:rerun-if-changed=../../native/windows");
    println!("cargo:rerun-if-changed=../../vendor/ffnvcodec");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        cc::Build::new()
            .cpp(true)
            .file("../../native/windows/decoder.cpp")
            .file("../../native/windows/probe.cpp")
            .flag("/std:c++20")
            .flag("/EHsc")
            .flag("/permissive-")
            .compile("talkin_codecs");
        for lib in ["d3d11", "dxgi", "d3dcompiler", "windowsapp"] {
            println!("cargo:rustc-link-lib={lib}");
        }
    }
}
