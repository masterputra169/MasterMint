// SPDX-License-Identifier: MIT
pragma solidity ^0.8.24;

interface IERC721 {
    function safeTransferFrom(address from, address to, uint256 tokenId) external;
}

interface IERC1155 {
    function safeBatchTransferFrom(
        address from,
        address to,
        uint256[] calldata ids,
        uint256[] calldata amounts,
        bytes calldata data
    ) external;
}

/// @title MasterMint Disperse & Sweep Helper
/// @notice Single-transaction ETH fan-out to mint wallets and batch NFT consolidation.
contract Disperse {
    error LengthMismatch();
    error InsufficientEth();
    error TransferFailed(address recipient);

    /// @notice Send ETH to multiple recipients in a single transaction. Refunds any excess ETH.
    function disperseEther(address[] calldata recipients, uint256[] calldata values) external payable {
        uint256 len = recipients.length;
        if (len != values.length) revert LengthMismatch();

        uint256 total = 0;
        for (uint256 i = 0; i < len; ) {
            total += values[i];
            unchecked { ++i; }
        }
        if (msg.value < total) revert InsufficientEth();

        for (uint256 i = 0; i < len; ) {
            (bool ok, ) = recipients[i].call{value: values[i]}("");
            if (!ok) revert TransferFailed(recipients[i]);
            unchecked { ++i; }
        }

        uint256 refund = msg.value - total;
        if (refund > 0) {
            (bool ok, ) = msg.sender.call{value: refund}("");
            if (!ok) revert TransferFailed(msg.sender);
        }
    }

    /// @notice Sweep multiple ERC-721 tokenIds from msg.sender to a destination vault (requires setApprovalForAll).
    function sweepERC721(
        address collection,
        address recipient,
        uint256[] calldata tokenIds
    ) external {
        IERC721 nft = IERC721(collection);
        uint256 len = tokenIds.length;
        for (uint256 i = 0; i < len; ) {
            nft.safeTransferFrom(msg.sender, recipient, tokenIds[i]);
            unchecked { ++i; }
        }
    }

    /// @notice Sweep ERC-1155 balances from msg.sender to a destination vault (requires setApprovalForAll).
    function sweepERC1155(
        address collection,
        address recipient,
        uint256[] calldata ids,
        uint256[] calldata amounts
    ) external {
        IERC1155(collection).safeBatchTransferFrom(msg.sender, recipient, ids, amounts, "");
    }
}
