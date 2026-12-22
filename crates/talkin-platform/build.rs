fn main() {
    println!("cargo:rerun-if-changed=../../native");
    let mut build = cc::Build::new();
    build.cpp(true);
    match std::env::var("CARGO_CFG_TARGET_OS").unwrap().as_str() {
        "macos" => {
            build
                .file("../../native/macos/media.mm")
                .flag("-fobjc-arc")
                .flag("-std=c++17")
                .flag("-mmacosx-version-min=14.0");
            for framework in [
                "AppKit",
                "SystemConfiguration",
                "CoreGraphics",
                "AVFoundation",
                "ScreenCaptureKit",
                "CoreMedia",
                "CoreVideo",
                "CoreImage",
                "VideoToolbox",
                "QuartzCore",
                "Metal",
            ] {
                println!("cargo:rustc-link-lib=framework={framework}");
            }
        }
        "windows" => {
            build
                .file("../../native/windows/media.cpp")
                .flag("/std:c++20")
                .flag("/EHsc")
                .flag("/permissive-");
            for lib in [
                "windowsapp",
                "d3d11",
                "dxgi",
                "d3dcompiler",
                "mfplat",
                "mfuuid",
                "ole32",
                "user32",
                "wtsapi32",
                "comctl32",
                "winmm",
                "oleaut32",
                "uuid",
                "iphlpapi",
            ] {
                println!("cargo:rustc-link-lib={lib}");
            }
        }
        _ => panic!("talkin requires macOS or Windows"),
    }
    build.compile("talkin_media");
}
