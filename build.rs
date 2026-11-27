fn main() {
    println!("cargo:rerun-if-changed=assets/icons/btopi.rc");
    println!("cargo:rerun-if-changed=assets/icons/btopi.ico");
    println!("cargo:rerun-if-changed=LICENSE");
    println!("cargo:rerun-if-changed=THIRD-PARTY-LICENSES.txt");
    embed_resource::compile(
        "assets/icons/btopi.rc",
        embed_resource::ParamsIncludeDirs(["assets/icons", "."]),
    )
    .manifest_optional()
    .expect("could not compile the btopi icon resource");
}
