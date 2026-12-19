fn main() {
    #[cfg(target_os = "windows")]
    {
        let ico = std::path::Path::new("../../assets/mastermint.ico");
        if ico.exists() {
            let mut res = winresource::WindowsResource::new();
            res.set_icon(ico.to_string_lossy().as_ref());
            res.set("ProductName", "MasterMint CLI");
            res.set(
                "FileDescription",
                "MasterMint — Multi-Chain NFT Minting CLI & MCP Server",
            );
            res.set("OriginalFilename", "mastermint.exe");
            if let Err(err) = res.compile() {
                println!("cargo:warning=Could not embed Windows icon in CLI: {err}");
            }
        }
    }
}
