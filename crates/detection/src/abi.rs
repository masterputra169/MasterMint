pub fn pad_address_arg(address: &str) -> String {
    format!("{:0>64}", address.trim_start_matches("0x"))
}
