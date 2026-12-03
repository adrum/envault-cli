// Bakes the target triple into the binary so self-update downloads the
// matching release asset (envault-<target>).
fn main() {
    println!(
        "cargo:rustc-env=ENVAULT_TARGET={}",
        std::env::var("TARGET").expect("cargo sets TARGET for build scripts")
    );
}
