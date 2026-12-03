fn main() {
    println!("cargo:rerun-if-changed=assets/rustcel.rc");
    println!("cargo:rerun-if-changed=assets/rustcel.ico");
    embed_resource::compile_for("assets/rustcel.rc", ["RUSTCEL"], embed_resource::NONE)
        .manifest_required()
        .expect("could not embed the RUSTCEL Windows icon");
}
