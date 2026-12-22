//! Puts the icon, version details and Windows manifest into Rewind.exe.

fn main() {
    println!("cargo:rerun-if-changed=assets/icon.ico");
    println!("cargo:rerun-if-changed=packaging/rewind.manifest");
    // A curly apostrophe: the straight one would show up as \' in Windows.
    let mut r = winresource::WindowsResource::new();
    r.set_icon("assets/icon.ico")
        .set_manifest_file("packaging/rewind.manifest")
        .set("ProductName", "Aybarsatak’s Rewind")
        .set("FileDescription", "Aybarsatak’s Rewind")
        .set("CompanyName", "Aybarsatak")
        .set("LegalCopyright", "Copyright (c) 2026 Aybarsatak. MIT License.")
        .set("OriginalFilename", "Rewind.exe");
    r.compile().expect("couldn't embed the icon and version details");
}
