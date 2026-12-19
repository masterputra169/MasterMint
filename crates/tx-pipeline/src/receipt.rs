use alloy_primitives::U256;

/// `Transfer(address,address,uint256)` topic0 (ERC-721 & ERC-20)
const ERC721_TRANSFER_TOPIC: &str =
    "0xddf252ad1be2c89b69c2b068fc378daa952ba7f163c4a11628f55a4df523b3ef";

/// `TransferSingle(address,address,address,uint256,uint256)` topic0 (ERC-1155)
const ERC1155_TRANSFER_SINGLE_TOPIC: &str =
    "0xc3d58168c5ae7397731d063d5bbf3d657854427343f4c083240f7aacaa2d0f62";

/// Extract minted NFT Token IDs (ERC-721 `Transfer` with 4 topics, or ERC-1155 `TransferSingle`)
/// from an Ethereum JSON-RPC transaction receipt.
pub fn parse_minted_token_ids(
    receipt: &serde_json::Value,
    recipient_filter: Option<&str>,
) -> Vec<String> {
    let mut token_ids = Vec::new();
    let target_recipient =
        recipient_filter.map(|a| a.trim().trim_start_matches("0x").to_ascii_lowercase());

    let Some(logs) = receipt.get("logs").and_then(|v| v.as_array()) else {
        return token_ids;
    };

    for log in logs {
        let Some(topics) = log.get("topics").and_then(|v| v.as_array()) else {
            continue;
        };
        let Some(topic0) = topics.first().and_then(|t| t.as_str()) else {
            continue;
        };

        // ERC-721 Transfer has 4 topics: [topic0, from, to, tokenId]
        if topic0.eq_ignore_ascii_case(ERC721_TRANSFER_TOPIC) && topics.len() == 4 {
            let from_topic = topics[1].as_str().unwrap_or("");
            let to_topic = topics[2].as_str().unwrap_or("");
            if is_zero_address_topic(from_topic)
                && matches_recipient(to_topic, target_recipient.as_deref())
                && let Some(id_hex) = topics[3].as_str()
                && let Some(id_dec) = hex_word_to_decimal(id_hex)
            {
                token_ids.push(id_dec);
            }
        }

        // ERC-1155 TransferSingle has 4 topics: [topic0, operator, from, to], data = abi.encode(id, value)
        if topic0.eq_ignore_ascii_case(ERC1155_TRANSFER_SINGLE_TOPIC) && topics.len() == 4 {
            let from_topic = topics[2].as_str().unwrap_or("");
            let to_topic = topics[3].as_str().unwrap_or("");
            if is_zero_address_topic(from_topic)
                && matches_recipient(to_topic, target_recipient.as_deref())
                && let Some(data) = log.get("data").and_then(|d| d.as_str())
            {
                let clean = data.trim().trim_start_matches("0x");
                if clean.is_ascii()
                    && clean.len() >= 64
                    && let Some(id_dec) = hex_word_to_decimal(&clean[..64])
                {
                    token_ids.push(id_dec);
                }
            }
        }
    }

    token_ids
}

fn is_zero_address_topic(topic_hex: &str) -> bool {
    let clean = topic_hex.trim().trim_start_matches("0x");
    clean.len() == 64 && clean.bytes().all(|b| b == b'0')
}

fn matches_recipient(topic_hex: &str, expected_addr_no_0x: Option<&str>) -> bool {
    match expected_addr_no_0x {
        None => true,
        Some(expected) => {
            if expected.len() != 40 || !expected.bytes().all(|b| b.is_ascii_hexdigit()) {
                return false;
            }
            let topic_clean = topic_hex.trim().trim_start_matches("0x");
            if topic_clean.len() != 64 || !topic_clean.bytes().all(|b| b.is_ascii_hexdigit()) {
                return false;
            }
            topic_clean[24..].eq_ignore_ascii_case(expected)
        }
    }
}

fn hex_word_to_decimal(hex_str: &str) -> Option<String> {
    let clean = hex_str.trim().trim_start_matches("0x");
    U256::from_str_radix(clean, 16).ok().map(|v| v.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_erc721_and_erc1155_minted_token_ids() {
        let receipt = serde_json::json!({
            "status": "0x1",
            "logs": [
                {
                    "topics": [
                        ERC721_TRANSFER_TOPIC,
                        "0x0000000000000000000000000000000000000000000000000000000000000000",
                        "0x000000000000000000000000f39fd6e51aad88f6f4ce6ab8827279cfffb92266",
                        "0x0000000000000000000000000000000000000000000000000000000000000309"
                    ],
                    "data": "0x"
                },
                {
                    "topics": [
                        ERC1155_TRANSFER_SINGLE_TOPIC,
                        "0x000000000000000000000000f39fd6e51aad88f6f4ce6ab8827279cfffb92266",
                        "0x0000000000000000000000000000000000000000000000000000000000000000",
                        "0x000000000000000000000000f39fd6e51aad88f6f4ce6ab8827279cfffb92266"
                    ],
                    "data": "0x000000000000000000000000000000000000000000000000000000000000002a0000000000000000000000000000000000000000000000000000000000000001"
                }
            ]
        });

        let ids =
            parse_minted_token_ids(&receipt, Some("0xf39fd6e51aad88f6f4ce6ab8827279cfffb92266"));
        assert_eq!(ids, vec!["777".to_string(), "42".to_string()]);
    }

    #[test]
    fn receipt_parser_rejects_bad_recipient_non_mint_and_non_ascii_data() {
        let receipt = serde_json::json!({
            "logs": [
                {
                    "topics": [
                        ERC721_TRANSFER_TOPIC,
                        "0x0000000000000000000000001111111111111111111111111111111111111111",
                        "0x000000000000000000000000f39fd6e51aad88f6f4ce6ab8827279cfffb92266",
                        "0x0000000000000000000000000000000000000000000000000000000000000009"
                    ],
                    "data": "0x"
                },
                {
                    "topics": [
                        ERC1155_TRANSFER_SINGLE_TOPIC,
                        "0x000000000000000000000000f39fd6e51aad88f6f4ce6ab8827279cfffb92266",
                        "0x0000000000000000000000000000000000000000000000000000000000000000",
                        "0x000000000000000000000000f39fd6e51aad88f6f4ce6ab8827279cfffb92266"
                    ],
                    "data": "0x🔥🔥🔥🔥🔥🔥🔥🔥🔥🔥🔥🔥🔥🔥🔥🔥🔥🔥🔥🔥🔥🔥🔥🔥"
                }
            ]
        });

        // Empty / invalid recipient filter must NOT match all logs
        assert!(parse_minted_token_ids(&receipt, Some("")).is_empty());
        assert!(parse_minted_token_ids(&receipt, Some("0x")).is_empty());
        // Non-mint Transfer (from != 0x0) and non-ASCII data must not panic or match
        assert!(
            parse_minted_token_ids(&receipt, Some("0xf39fd6e51aad88f6f4ce6ab8827279cfffb92266"))
                .is_empty()
        );
    }
}
