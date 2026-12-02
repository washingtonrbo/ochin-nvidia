fn main() {
    println!("cargo:rustc-link-arg-cdylib=/DELAYLOAD:darner-probe-delayed.dll");
    println!("cargo:rustc-link-lib=delayimp");
}
