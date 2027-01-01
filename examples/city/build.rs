fn main() {
    let readers = ["iv_resource", "iv_text", "iv_model", "iv_texture", "iv_collision"];
    let mut build = cc::Build::new();
    build.opt_level(2).warnings(false);
    for reader in readers {
        build.file(format!("readers/{reader}.c"));
        println!("cargo:rerun-if-changed=readers/{reader}.c");
    }
    build.compile("iv_readers");
    println!("cargo:rustc-link-lib=z");
}
