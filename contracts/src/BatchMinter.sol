// SPDX-License-Identifier: MIT
pragma solidity ^0.8.24;

interface IERC721Transfer {
    function safeTransferFrom(address from, address to, uint256 tokenId) external;
}

interface IERC1155Transfer {
    function safeTransferFrom(
        address from,
        address to,
        uint256 id,
        uint256 amount,
        bytes calldata data
    ) external;

    function safeBatchTransferFrom(
        address from,
        address to,
        uint256[] calldata ids,
        uint256[] calldata amounts,
        bytes calldata data
    ) external;
}

/// @title MasterMint BatchMinter Helper
/// @notice Executes `count` mint calls against a target NFT contract in one transaction
///         and forwards received ERC-721 / ERC-1155 tokens to `recipient` after minting completes.
/// @dev Compatible with contracts that do NOT enforce `tx.origin == msg.sender`.
///      Check `simulator::contains_origin_opcode` before using on a new contract.
contract BatchMinter {
    error InsufficientValue();
    error ZeroCount();
    error InvalidRecipient();
    error InvalidTarget();
    error ReentrancyGuard();
    error Unauthorized();
    error MintCallFailed(uint256 index, bytes reason);
    error RefundFailed();
    error LengthMismatch();

    bytes4 private constant ERC721_RECEIVED = 0x150b7a02;
    bytes4 private constant ERC1155_RECEIVED = 0xf23a6e61;
    bytes4 private constant ERC1155_BATCH_RECEIVED = 0xbc197c81;

    struct PendingERC721 {
        address collection;
        uint256 tokenId;
    }

    struct PendingERC1155 {
        address collection;
        uint256 id;
        uint256 amount;
    }

    address public immutable owner;
    uint256 private _locked = 1;
    address private _activeRecipient;
    PendingERC721[] private _pending721;
    PendingERC1155[] private _pending1155;

    constructor() {
        owner = msg.sender;
    }

    modifier nonReentrant() {
        if (_locked != 1) revert ReentrancyGuard();
        _locked = 2;
        _;
        _locked = 1;
    }

    modifier onlyOwner() {
        if (msg.sender != owner) revert Unauthorized();
        _;
    }

    /// @notice Allow targets that refund excess ETH during mint calls to send ETH back.
    receive() external payable {}

    /// @notice Execute `count` calls to `target` with `mintCalldata` and `valueEach` wei per call.
    function batchMint(
        address target,
        bytes calldata mintCalldata,
        uint256 count,
        uint256 valueEach,
        address recipient
    ) external payable nonReentrant {
        if (count == 0) revert ZeroCount();
        if (target == address(0) || target == address(this)) revert InvalidTarget();
        if (recipient == address(0) || recipient == address(this)) revert InvalidRecipient();

        uint256 totalRequired = count * valueEach;
        if (msg.value < totalRequired) revert InsufficientValue();

        uint256 balanceBefore = address(this).balance - msg.value;
        _activeRecipient = recipient;

        for (uint256 i = 0; i < count; ) {
            (bool ok, bytes memory ret) = target.call{value: valueEach}(mintCalldata);
            if (!ok) revert MintCallFailed(i, ret);
            unchecked { ++i; }
        }

        _activeRecipient = address(0);

        // Flush queued ERC-721 / ERC-1155 transfers after mint calls complete so targets
        // sharing a reentrancy lock between mint() and transferFrom() do not revert.
        uint256 n721 = _pending721.length;
        for (uint256 i = 0; i < n721; ) {
            PendingERC721 memory item = _pending721[i];
            IERC721Transfer(item.collection).safeTransferFrom(address(this), recipient, item.tokenId);
            unchecked { ++i; }
        }
        if (n721 > 0) delete _pending721;

        uint256 n1155 = _pending1155.length;
        for (uint256 i = 0; i < n1155; ) {
            PendingERC1155 memory item = _pending1155[i];
            IERC1155Transfer(item.collection).safeTransferFrom(
                address(this),
                recipient,
                item.id,
                item.amount,
                ""
            );
            unchecked { ++i; }
        }
        if (n1155 > 0) delete _pending1155;

        uint256 balanceAfter = address(this).balance;
        if (balanceAfter > balanceBefore) {
            uint256 refundable;
            unchecked {
                refundable = balanceAfter - balanceBefore;
            }
            (bool ok, ) = msg.sender.call{value: refundable}("");
            if (!ok) revert RefundFailed();
        }
    }

    /// @notice Gas-optimized ERC-721 batch consolidation from msg.sender (requires setApprovalForAll).
    function sweepERC721Batch(
        address collection,
        uint256[] calldata tokenIds,
        address recipient
    ) external nonReentrant {
        if (recipient == address(0) || recipient == address(this)) revert InvalidRecipient();
        uint256 len = tokenIds.length;
        if (len == 0) revert ZeroCount();
        IERC721Transfer nft = IERC721Transfer(collection);
        for (uint256 i = 0; i < len; ) {
            nft.safeTransferFrom(msg.sender, recipient, tokenIds[i]);
            unchecked { ++i; }
        }
    }

    /// @notice Rescue ERC-721 tokens held by this contract (e.g. from targets using `_mint()` instead of `_safeMint()`).
    function rescueERC721(
        address collection,
        uint256[] calldata tokenIds,
        address recipient
    ) external onlyOwner nonReentrant {
        if (recipient == address(0) || recipient == address(this)) revert InvalidRecipient();
        uint256 len = tokenIds.length;
        if (len == 0) revert ZeroCount();
        IERC721Transfer nft = IERC721Transfer(collection);
        for (uint256 i = 0; i < len; ) {
            nft.safeTransferFrom(address(this), recipient, tokenIds[i]);
            unchecked { ++i; }
        }
    }

    /// @notice Rescue ERC-1155 tokens held by this contract.
    function rescueERC1155(
        address collection,
        uint256[] calldata ids,
        uint256[] calldata amounts,
        address recipient
    ) external onlyOwner nonReentrant {
        if (recipient == address(0) || recipient == address(this)) revert InvalidRecipient();
        uint256 len = ids.length;
        if (len == 0) revert ZeroCount();
        if (len != amounts.length) revert LengthMismatch();
        IERC1155Transfer(collection).safeBatchTransferFrom(address(this), recipient, ids, amounts, "");
    }

    /// @notice Rescue any ETH held by this contract.
    function rescueETH(address recipient) external onlyOwner nonReentrant {
        if (recipient == address(0) || recipient == address(this)) revert InvalidRecipient();
        uint256 bal = address(this).balance;
        if (bal > 0) {
            (bool ok, ) = recipient.call{value: bal}("");
            if (!ok) revert RefundFailed();
        }
    }

    /// @notice Queue received ERC-721 tokens for post-mint forwarding to the active recipient vault.
    function onERC721Received(
        address,
        address,
        uint256 tokenId,
        bytes calldata
    ) external returns (bytes4) {
        if (_activeRecipient != address(0)) {
            _pending721.push(PendingERC721({collection: msg.sender, tokenId: tokenId}));
        }
        return ERC721_RECEIVED;
    }

    /// @notice Queue received ERC-1155 tokens for post-mint forwarding to the active recipient vault.
    function onERC1155Received(
        address,
        address,
        uint256 id,
        uint256 value,
        bytes calldata
    ) external returns (bytes4) {
        if (_activeRecipient != address(0)) {
            _pending1155.push(PendingERC1155({collection: msg.sender, id: id, amount: value}));
        }
        return ERC1155_RECEIVED;
    }

    /// @notice Queue received ERC-1155 batch tokens for post-mint forwarding to the active recipient vault.
    function onERC1155BatchReceived(
        address,
        address,
        uint256[] calldata ids,
        uint256[] calldata values,
        bytes calldata
    ) external returns (bytes4) {
        if (_activeRecipient != address(0)) {
            uint256 len = ids.length;
            if (len != values.length) revert LengthMismatch();
            for (uint256 i = 0; i < len; ) {
                _pending1155.push(
                    PendingERC1155({collection: msg.sender, id: ids[i], amount: values[i]})
                );
                unchecked { ++i; }
            }
        }
        return ERC1155_BATCH_RECEIVED;
    }
}
