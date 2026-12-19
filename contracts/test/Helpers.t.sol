// SPDX-License-Identifier: MIT
pragma solidity ^0.8.24;

import "../src/Disperse.sol";
import "../src/BatchMinter.sol";

contract MockERC721 {
    uint256 public nextId = 1;
    mapping(uint256 => address) public ownerOf;

    function mint() external payable {
        uint256 id = nextId++;
        ownerOf[id] = msg.sender;
        if (msg.sender.code.length > 0) {
            (bool ok, ) = msg.sender.call(
                abi.encodeWithSignature(
                    "onERC721Received(address,address,uint256,bytes)",
                    msg.sender,
                    address(0),
                    id,
                    ""
                )
            );
            require(ok, "receiver rejected");
        }
    }

    function safeTransferFrom(address from, address to, uint256 tokenId) external {
        require(ownerOf[tokenId] == from, "not owner");
        ownerOf[tokenId] = to;
    }
}

contract HelpersTest {
    function testDisperseEther() external {
        Disperse d = new Disperse();
        address[] memory recips = new address[](2);
        recips[0] = address(0x1001);
        recips[1] = address(0x1002);
        uint256[] memory vals = new uint256[](2);
        vals[0] = 1 ether;
        vals[1] = 2 ether;
        d.disperseEther{value: 3 ether}(recips, vals);
        require(recips[0].balance == 1 ether, "recip0 mismatch");
        require(recips[1].balance == 2 ether, "recip1 mismatch");
    }

    function testBatchMintForwardsTokens() external {
        MockERC721 nft = new MockERC721();
        BatchMinter minter = new BatchMinter();
        address vault = address(0xBEEF);
        minter.batchMint{value: 0}(
            address(nft),
            abi.encodeWithSignature("mint()"),
            3,
            0,
            vault
        );
        require(nft.ownerOf(1) == vault, "token 1 not forwarded");
        require(nft.ownerOf(2) == vault, "token 2 not forwarded");
        require(nft.ownerOf(3) == vault, "token 3 not forwarded");
    }
}
