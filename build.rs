fn main() {
    // nng-sys 1.4.0-rc.0 builds NNG as a static library, but its build
    // script does not propagate NNG's Windows system-library dependencies to
    // the final linker invocation. Keep this list aligned with NNG's
    // src/platform/windows/CMakeLists.txt until the dependency fixes it.
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        println!("cargo:rustc-link-lib=advapi32");
        println!("cargo:rustc-link-lib=mswsock");
        println!("cargo:rustc-link-lib=ws2_32");
    }
}
