"""Waterfall through a PTY and an isolated synthetic local chain."""
from pathlib import Path
import tempfile
from bookmarks_terminal import Terminal, VDEX, VRSC, daemon
from defi_terminal import wait
from navigation_terminal import dispose


def run():
    server = daemon(VRSC)
    other = daemon(VDEX)
    other.rpc_handlers = {"getrawmempool": lambda _: {}}
    height = 1
    members = {"f" * 64: dict(size=100, time=1, depends=[])}
    blocks = [
        dict(height=n, hash=f"{n+1:064x}", time=1700000000+60*n,
             blocktype="minted", size=200, tx=[])
        for n in range(3)
    ]
    for n in (1, 2):
        blocks[n]["previousblockhash"] = blocks[n-1]["hash"]
    block = blocks[2]
    txid = "a"*64
    block["tx"] = [txid]
    outputs = [dict(n=i, valueSat=100, scriptPubKey=dict(type="pubkeyhash")) for i in range(15)]
    verbose = dict(block, tx=[dict(txid=txid, size=800, vin=[dict(coinbase="00")], vout=outputs)])

    def fetch(args):
        key = args[0]
        result = next((b for b in blocks if b["hash"] == key), None)
        if result is None:
            result = blocks[int(key)]
        return verbose if result is block and args[1:] == [2] else result

    server.rpc_handlers = {
        "getinfo": lambda _: dict(chainid=VRSC, testnet=False, blocks=height,
                                  longestchain=height, connections=1),
        "getblockchaininfo": lambda _: dict(blocks=height, bestblockhash=blocks[height]["hash"]),
        "getblockhash": lambda args: blocks[int(args[0])]["hash"],
        "getblockheader": lambda args: {k: v for k, v in fetch(args).items() if k != "tx"},
        "getblock": fetch,
        "getrawmempool": lambda _: dict(members),
    }
    try:
        with tempfile.TemporaryDirectory(prefix="waterfall-") as folder:
            root = Path(folder)
            conf = root / "VRSC.conf"
            conf.write_text(f"rpcconnect=127.0.0.1\nrpcport={server.server_port}\n")
            other_conf = root / "vDEX.conf"
            other_conf.write_text(f"rpcconnect=127.0.0.1\nrpcport={other.server_port}\n")
            config = root / "config/verus-explorer-tui"
            config.mkdir(parents=True)
            (config / "config.toml").write_text(
                f'[[connections]]\nnetwork="mainnet"\nchain="vDEX"\nconfig_file="{other_conf}"\nstate="enabled"\n')
            terminal = Terminal(root, conf, poll_interval=1)
            try:
                wait(terminal, "Recent Blocks")
                terminal.key("/🐇\r".encode())
                terminal.key(b"d")
                wait(terminal, "mempool 1")
                assert "Queue 0 objects" in terminal.screen()
                terminal.key(b"n ")
                wait(terminal, "PAUSED")
                members["e" * 64] = dict(size=100, time=2, depends=[])
                wait(terminal, "mempool 2")
                height = 2
                wait(terminal, "Queue 10 objects")
                assert "capped 5" in terminal.screen()
                assert server.requests.count(("getblock", [block["hash"], 2])) == 1
                assert "getrawtransaction" not in server.calls
                terminal.key(b" ")
                wait(terminal, "PoS reward")
                terminal.key(b"?")
                wait(terminal, "Waterfall")
                terminal.resize(55, 16)
                wait(terminal, "preview")
                terminal.key(b"\x1b")
                wait(terminal, "Queue")
                terminal.key(b"\x1b")
                terminal.resize(160, 40)
                wait(terminal, "Recent Blocks")
                terminal.key("/🐰\r".encode())
                terminal.key(b"d")
                wait(terminal, "Queue 0 objects")
                assert "verbose reads 0" in terminal.screen()
                terminal.key(b"B")
                wait(terminal, "Add bookmark")
                terminal.key(b"Waterfall test\r")
                terminal.key(b"\x1bOQ")
                wait(terminal, "Sources")
                terminal.key(b"j\r")
                wait(terminal, "vDEX  connected")
                terminal.key(b"d")
                wait(terminal, "Queue 0 objects")
                assert "Active 0" in terminal.screen()
                terminal.key(b"\x1b[17~")
                wait(terminal, "Waterfall test")
                terminal.key(b"\r")
                wait(terminal, "VRSC  connected")
                terminal.key(b"d")
                wait(terminal, "Queue 0 objects")
                assert server.requests.count(("getblock", [block["hash"], 2])) == 1
                terminal.key(b"q")
                assert terminal.process.wait(timeout=5) == 0
            finally:
                dispose(terminal)
    finally:
        server.shutdown()
        server.server_close()
        other.shutdown()
        other.server_close()


if __name__ == "__main__":
    run()
