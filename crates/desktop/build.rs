fn main() {
    #[cfg(target_os = "windows")]
    {
        let ico = std::path::Path::new("../../assets/mastermint.ico");
        if ico.exists() {
            let mut res = winresource::WindowsResource::new();
            res.set_icon(ico.to_string_lossy().as_ref());
            res.set("ProductName", "MasterMint");
            res.set(
                "FileDescription",
                "MasterMint — Multi-Chain NFT Minting Suite (EVM · Solana · BTC)",
            );
            res.set("OriginalFilename", "mastermint-app.exe");
            // Keep build working gracefully even if a cross-compile env lacks rc.exe
            if let Err(err) = res.compile() {
                println!("cargo:warning=Could not embed Windows icon: {err}");
            }
        }
    }
}
