fn main() {
    #[cfg(windows)]
    {
        let mut res = winresource::WindowsResource::new();
        res.set_icon("assets/app.ico");
        res.set("ProductName", "SONAIRE by BenniX");
        res.set("FileDescription", "SONAIRE by BenniX — Studio Acoustic AI & Karaoke Soundcard");
        res.set("CompanyName", "BenniX Acoustic Labs");
        res.set("InternalName", "SONAIRE");
        res.set("OriginalFilename", "SONAIRE.exe");
        res.set("Comments", "Authentic Build · 100% BenniX Native Rust Core · Crafted & Signed by BenniX");
        res.set("LegalCopyright", "© 2026 BenniX Acoustic Labs. All Rights Reserved.");
        res.set("ProductVersion", "4.6.0.0");
        res.set("FileVersion", "4.6.0.0");
        if let Err(e) = res.compile() {
            println!("cargo:warning=winresource failed: {}", e);
        }
    }
}
