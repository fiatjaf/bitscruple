#!/usr/bin/env python3
"""End-to-end test of the sidechain against a real scruple devnet node.

Runs a scruple node, two sidechain nodes and a merge-miner. Bitcoin Core's own
bitcoin-cli talks to the nodes, and Bitcoin Core's own wallet makes the
addresses and signs. It writes addresses with Bitcoin's prefix, so they are
rewritten to ours. Everything runs on free ports of 127.0.0.1.

  deposit -> coinbase output -> spend -> peg-out -> vote -> payout on scruple,
  then a sync from scratch, and a scruple reorg that takes a deposit back.

With the argument `pool`, a scruple mining pool mines the sidechain instead.

Environment variables:
  SCRUPLE      scruple binary (default: ../scruple/target/release/scruple)
  BIN          directory of rbitcoin-node, rbitcoin-cli and bitscruple-miner
               (default: target/debug)
  SCRUPLE_POOL for `pool` (default:
               ../scruple_pool/target/release/scruple-pool)
  KEEP_DIR     keep the data and logs in this directory
"""

import json
import os
import re
import shutil
import socket
import subprocess
import sys
import tempfile
import time
from hashlib import sha256
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
SCRUPLE = os.environ.get(
    "SCRUPLE", ROOT.parent / "scruple/target/release/scruple"
)
SCRUPLE_POOL = os.environ.get(
    "SCRUPLE_POOL", ROOT.parent / "scruple_pool/target/release/scruple-pool"
)
BIN = Path(os.environ.get("BIN", ROOT / "target/debug"))
SLOT = 1
COIN = 100_000_000
# Bitcoin's
GENESIS = "000000000019d6689c085ae165831e934ff763ae46a2a6c172b3f1b60a8ce26f"
START = time.monotonic()
processes = []


def log(message):
    print(f"[{time.monotonic() - START:6.1f}s] {message}", flush=True)


def free_port():
    with socket.socket() as s:
        s.bind(("127.0.0.1", 0))
        return s.getsockname()[1]


def spawn(name, args, log_dir):
    with open(log_dir / f"{name}.log", "ab") as out:
        process = subprocess.Popen(
            [str(arg) for arg in args], stdout=out, stderr=subprocess.STDOUT
        )
    processes.append(process)
    return process


def stop(process):
    process.terminate()
    try:
        process.wait(20)
    except subprocess.TimeoutExpired:
        process.kill()
        process.wait()
    processes.remove(process)


def wait_for(what, f, timeout=60):
    deadline = time.monotonic() + timeout
    last = None
    while time.monotonic() < deadline:
        for process in processes:
            if process.poll() is not None:
                raise RuntimeError(f"{process.args[0]} exited unexpectedly")
        try:
            if res := f():
                log(f"ok: {what}")
                return res
        except subprocess.CalledProcessError as err:
            last = err.stderr
        time.sleep(0.2)
    raise TimeoutError(f"timed out: {what} (last error: {last})")


def run(args):
    return subprocess.run(
        [str(arg) for arg in args],
        check=True, capture_output=True, text=True, timeout=60,
    ).stdout.strip()  # fmt: skip


class Scruple:
    def __init__(self, name, dir):
        self.name, self.dir = name, dir / name
        self.rpc = f"127.0.0.1:{free_port()}"
        self.p2p = f"127.0.0.1:{free_port()}"
        self.start()

    def start(self, *args):
        self.process = spawn(
            self.name,
            [SCRUPLE, "node", "--network", "devnet", "--data-dir", self.dir,
             "--rpc", self.rpc, "--p2p", self.p2p, "--no-dns-seeds", *args],
            self.dir.parent,
        )  # fmt: skip
        wait_for(f"{self.name} is running", self.info)

    def cli(self, *args):
        return run([SCRUPLE, *args, "--rpc", self.rpc, "--data-dir", self.dir])

    def info(self):
        return self.cli("drivechain", "info")

    def height(self):
        return int(re.search(r"height\D*(\d+)", self.cli("info"))[1])

    def bootstrap_address(self):
        match = re.search(r"not bootstrapped; pay (\S+)", self.info())
        return match and match[1]

    def slot_balance(self):
        return int(re.search(rf"slot {SLOT}: balance (\d+)", self.info())[1])

    def wallet(self, name):
        path = self.dir.parent / f"{name}.json"
        run([SCRUPLE, "wallet", "new", "--wallet", path])
        listing = run([SCRUPLE, "wallet", "list",
                       "--wallet", path])  # fmt: skip
        return path, re.search(r"d?xsl1[0-9a-z:]{20,}", listing)[0]

    def send(self, wallet, address, grains):
        amount = f"{grains // COIN}.{grains % COIN:08}"
        return self.cli("send", "--wallet", wallet, "--to", address,
                        "--amount", amount)  # fmt: skip

    def fork(self, name):
        """Another node that starts with the same blocks"""
        stop(self.process)
        shutil.copytree(self.dir, self.dir.parent / name)
        self.start()
        return Scruple(name, self.dir.parent)


class Node:
    def __init__(self, name, dir, scruple, connect=None):
        self.name, self.dir, self.scruple = name, dir / name, scruple
        self.rpc, self.p2p, self.electrum, self.esplora = (
            free_port() for _ in range(4)
        )
        self.connect = connect
        # For bitcoin-cli. The node reads this file, but never writes it.
        self.dir.mkdir(mode=0o700)
        cookie = self.dir / ".cookie"
        cookie.touch(0o600)
        cookie.write_text("user:password")
        self.start()

    def start(self):
        args = [
            BIN / "rbitcoin-node", "--slot", SLOT, "--block-time", "10s",
            "--scruple-rpc", self.scruple.rpc, "--scruple-dir", self.scruple.dir,
            "--datadir", self.dir, "--listen", f"127.0.0.1:{self.p2p}",
            "--rpc-listen", f"127.0.0.1:{self.rpc}",
            "--rpc-cookie-file", self.dir / ".cookie", "--sh-index",
            "--electrum-listen", f"127.0.0.1:{self.electrum}",
            "--esplora-listen", f"127.0.0.1:{self.esplora}",
        ]  # fmt: skip
        if self.connect:
            args += ["--connect", f"127.0.0.1:{self.connect.p2p}"]
        self.process = spawn(self.name, args, self.dir.parent)
        wait_for(f"{self.name} is running", lambda: self.cli("uptime") or True)

    def cli(self, *args):
        """Bitcoin Core's bitcoin-cli"""
        out = run(["bitcoin-cli", f"-rpcport={self.rpc}",
                   f"-rpccookiefile={self.dir / '.cookie'}", *args])  # fmt: skip
        try:
            return json.loads(out)
        except json.JSONDecodeError:
            return out

    def pegout(self, receiver):
        """The CLI's process, and the address it waits at for a payment"""
        with open(self.dir.parent / "pegout.log", "ab") as err:
            process = subprocess.Popen(
                [BIN / "rbitcoin-cli", "--datadir",
                 self.dir, "--rpc-url", f"127.0.0.1:{self.rpc}", "pegout",
                 receiver],
                stdout=subprocess.PIPE, stderr=err, text=True,
            )  # fmt: skip
        return process, process.stdout.readline().strip()

    def tip(self):
        return self.cli("getbestblockhash")

    def pegs(self):
        return self.cli("getpeginfo")

    def electrum_call(self, method, *params):
        with socket.create_connection(("127.0.0.1", self.electrum), 10) as s:
            f = s.makefile("rw")
            for id, (method, params) in enumerate(
                [("server.version", ["test", "1.4"]), (method, params)]
            ):
                f.write(json.dumps(
                    {"id": id, "method": method, "params": params}) + "\n")
                f.flush()
                reply = json.loads(f.readline())
            assert "error" not in reply, reply
            return reply["result"]


class Wallet:
    """Bitcoin Core's wallet. Its node never sees the sidechain: it only makes
    addresses and signs, as a hardware wallet would."""

    def __init__(self, dir):
        self.dir, self.rpc = dir / "core", free_port()
        self.dir.mkdir()
        spawn("core", ["bitcoind", "-regtest", f"-datadir={self.dir}",
                       "-listen=0", "-connect=0", "-dnsseed=0",
                       f"-rpcport={self.rpc}"], dir)  # fmt: skip
        wait_for("Bitcoin Core's wallet is running",
                 lambda: self.cli("getblockcount") == "0")  # fmt: skip
        self.cli("createwallet", "w")

    def cli(self, *args):
        return run(["bitcoin-cli", "-regtest", f"-datadir={self.dir}",
                    f"-rpcport={self.rpc}", *args])  # fmt: skip

    def pay(self, coin, outputs):
        raw = self.cli(
            "createrawtransaction",
            json.dumps([{"txid": coin["txid"], "vout": coin["vout"]}]),
            json.dumps(outputs),
        )
        signed = json.loads(self.cli("signrawtransactionwithwallet", raw,
                                     json.dumps([coin])))  # fmt: skip
        assert signed["complete"], signed
        return signed["hex"]


CHARSET = "qpzry9x8gf2tvdw0s3jn54khce6mua7l"


def with_prefix(address, prefix):
    """The same bech32 address with another prefix. Others have none."""
    old, separator, data = address.rpartition("1")
    if old not in ("bcrt", "bs") or not separator:
        return address

    def polymod(prefix, values):
        chk = 1
        for value in [*(ord(c) >> 5 for c in prefix), 0,
                      *(ord(c) & 31 for c in prefix), *values]:  # fmt: skip
            top = chk >> 25
            chk = (chk & 0x1FFFFFF) << 5 ^ value
            for i, generator in enumerate(
                (0x3B6A57B2, 0x26508E6D, 0x1EA119FA, 0x3D4233DD, 0x2A1462B3)
            ):
                chk ^= generator if top >> i & 1 else 0
        return chk

    values = [CHARSET.index(c) for c in data]
    # What it is tells bech32 and bech32m apart
    constant = polymod(old, values)
    assert constant in (1, 0x2BC830A3), address
    values = values[:-6]
    checksum = polymod(prefix, values + [0] * 6) ^ constant
    values += [checksum >> 5 * (5 - i) & 31 for i in range(6)]
    return prefix + "1" + "".join(CHARSET[v] for v in values)


BASE58 = "123456789ABCDEFGHJKLMNPQRSTUVWXYZabcdefghijkmnopqrstuvwxyz"


def ours(address):
    """The same address on the sidechain, which has Bitcoin's version bytes for
    base58 addresses"""
    if address.startswith("bcrt1"):
        return with_prefix(address, "bs")
    n = 0
    for c in address:
        n = n * 58 + BASE58.index(c)
    old = n.to_bytes(25, "big")
    new = bytes([{111: 0, 196: 5}[old[0]]]) + old[1:21]
    new += sha256(sha256(new).digest()).digest()[:4]
    n, encoded = int.from_bytes(new, "big"), ""
    while n:
        n, digit = divmod(n, 58)
        encoded = BASE58[digit] + encoded
    return "1" * (len(new) - len(new.lstrip(b"\0"))) + encoded


def btc(sat):
    return f"{sat // COIN}.{sat % COIN:08}"


def find_output(node, address, start=1):
    """The first output that pays an address, scanning the blocks"""
    for height in range(start, node.cli("getblockcount") + 1):
        block = node.cli("getblock", node.cli("getblockhash", str(height)), "2")
        for tx in block["tx"]:
            for out in tx["vout"]:
                if out["scriptPubKey"].get("address") == address:
                    return {
                        "txid": tx["txid"], "vout": out["n"],
                        "scriptPubKey": out["scriptPubKey"]["hex"],
                        "amount": f"{out['value']:.8f}", "height": height,
                    }  # fmt: skip
    return None


def announce(scruple, output, swept):
    """Tell miners about a deposit or proposal, once it is confirmed. Fails if
    a miner already swept it."""
    command = re.search(r"scruple drivechain.* announce (.*)", output)[1].split()
    skip = {"--rpc", "--data-dir", "--network"}
    args = []
    while command:
        arg = command.pop(0).strip("`'\"")
        if arg in skip:
            command.pop(0)
        else:
            args.append(arg)

    def try_announce():
        if swept():
            return True
        scruple.cli("drivechain", "announce", *args)
        return True

    wait_for("scruple's miners know it", try_announce)


def make_treasury(scruple, wallet):
    wait_for("treasury is paid", lambda: scruple.send(
        wallet, scruple.bootstrap_address(), COIN // 10))  # fmt: skip
    wait_for("treasury exists", lambda: not scruple.bootstrap_address())


def make_deposit(scruple, node, wallet, address, value, balance):
    """`balance` is what the slot has after it"""
    dest = node.cli("getdepositaddress", address)["dest"]
    out = scruple.cli("drivechain", "deposit", "--slot", str(SLOT),
                      "--dest", dest, "--wallet", wallet)  # fmt: skip
    to = re.search(r"d?xsl\d?1[0-9a-z]{30,}|xsl2:[0-9a-f]{64}", out)[0]
    wait_for("deposit is sent",
             lambda: scruple.send(wallet, to, value))  # fmt: skip
    announce(scruple, out, lambda: scruple.slot_balance() == balance)


def test_pool(dir):
    """A pool finds the proofs, and knows nothing about Bitcoin blocks"""
    scruple = Scruple("scruple", dir)
    wallet, address = scruple.wallet("miner")
    scruple.cli("mine", "--to", address, "--blocks", "5")
    alice = Node("alice", dir, scruple)
    bob = Node("bob", dir, scruple, alice)
    listen, data = f"127.0.0.1:{free_port()}", dir / "pool"
    spawn("pool", [SCRUPLE_POOL, "--network", "devnet", "--data-dir", data,
                   "--listen", listen, "--rpc", scruple.rpc, "--scruple-dir",
                   scruple.dir, "--wallet", wallet], dir)  # fmt: skip
    config = data / "config.json"
    wait_for("pool is running", config.exists)
    token = dir / "token"
    token.write_text(json.loads(config.read_text())["hooks"][SLOT]["token"])
    fees_address = ours("bcrt1qw508d6qejxtdg4y5r3zarvary0c5xw7kygt080")
    spawn("bitscruple-miner", [
        BIN / "bitscruple-miner",
        "--rpc", f"127.0.0.1:{alice.rpc}",
        "--rpc-token-file", alice.dir / "rpc.token",
        "--address", fees_address, "--pool", f"http://{listen}",
        "--pool-token-file", token], dir)  # fmt: skip
    spawn("pool-miner", [
        SCRUPLE, "mine", "--network", "devnet", "--pool", f"ws://{listen}/ws",
        "--to", address, "--threads", "1"], dir)  # fmt: skip
    make_treasury(scruple, wallet)
    # The pool skips blocks without deposits or fees
    make_deposit(scruple, alice, wallet, fees_address, COIN, COIN)
    wait_for("the pool mines the deposit for alice, and bob follows",
             lambda: alice.cli("getblockcount") >= 1
             and alice.tip() == bob.tip())  # fmt: skip


def test_chain(dir):
    scruple = Scruple("scruple", dir)
    miner_wallet, miner_address = scruple.wallet("miner")
    _, payout_address = scruple.wallet("payout")
    core = Wallet(dir)
    alice = Node("alice", dir, scruple)
    bob = Node("bob", dir, scruple, alice)

    def start_miner(scruple):
        return spawn(
            "bitscruple-miner",
            [BIN / "bitscruple-miner",
             "--rpc", f"127.0.0.1:{alice.rpc}",
             "--rpc-token-file", alice.dir / "rpc.token",
             "--address", fees_address, "--scruple-rpc", scruple.rpc,
             "--scruple-dir", scruple.dir, "--scruple-payout", miner_address,
             "--key-file", dir / "key"],
            dir,
        )  # fmt: skip

    fees_address = ours(core.cli("getnewaddress", "", "bech32m"))
    miner = start_miner(scruple)
    wait_for("alice merge-mines, and bob follows",
             lambda: alice.cli("getblockcount") >= 5
             and alice.tip() == bob.tip())  # fmt: skip
    make_treasury(scruple, miner_wallet)

    deposited = 0

    def deposit(address, value):
        nonlocal deposited
        deposited += value
        make_deposit(scruple, alice, miner_wallet, address, value, deposited)

    # Deposits to each kind of address. One is enough to spend.
    addresses = {
        kind: ours(core.cli("getnewaddress", "", kind))
        for kind in ("bech32", "bech32m", "legacy", "p2sh-segwit")
    }
    amounts = {k: COIN // 2 + i for i, k in enumerate(addresses)}
    amounts["bech32"] = 2 * COIN
    for kind in addresses:
        deposit(addresses[kind], amounts[kind])
    coins = {
        kind: wait_for(f"deposit to a {kind} address is credited",
                       lambda: find_output(bob, address))  # fmt: skip
        for kind, address in addresses.items()
    }
    for kind, coin in coins.items():
        assert coin["amount"] == btc(amounts[kind]), (kind, coin)
    total = sum(amounts.values())
    supply = bob.cli("gettxoutsetinfo")["total_amount"]
    assert f"{supply:.8f}" == btc(total), supply
    log("ok: the supply is what was deposited")

    # Wallets see it through Electrum and Esplora servers too
    coin = coins["bech32"]
    script = bytes.fromhex(coin["scriptPubKey"])
    import hashlib
    from urllib.request import urlopen
    scripthash = hashlib.sha256(script).digest()[::-1].hex()
    [unspent] = wait_for("Electrum server lists the deposit", lambda: 
        bob.electrum_call("blockchain.scripthash.listunspent", scripthash))
    assert unspent["value"] == amounts["bech32"], unspent
    genesis = bob.electrum_call("server.features")["genesis_hash"]
    assert genesis == GENESIS, genesis
    stats = json.load(urlopen(
        f"http://127.0.0.1:{bob.esplora}/address/{addresses['bech32']}"))
    assert stats["chain_stats"]["funded_txo_sum"] == amounts["bech32"], stats
    log("ok: Esplora server lists the deposit")

    # Spend: a payment, a peg-out and change
    try:
        too_early = bob.cli("sendrawtransaction", core.pay(
            coin, [{core.cli("getnewaddress"): "1.0"}]), "0")  # fmt: skip
        raise AssertionError(f"spent an immature deposit: {too_early}")
    except subprocess.CalledProcessError as err:
        assert "premature-spend" in err.stderr, err.stderr
    wait_for("deposits mature after 100 blocks", lambda:
             bob.cli("getblockcount") >= coin["height"] + 100, 400)  # fmt: skip
    script = bob.cli("getpegoutscript", payout_address)["script"]
    data = {"data": script.removeprefix("6a28")}
    withdrawn, fee, paid = COIN // 4, 20_000, COIN // 2
    # An amount in an OP_RETURN output is not something wallets make
    raw = bytes.fromhex(core.cli("createrawtransaction", json.dumps(
        [{"txid": coin["txid"], "vout": coin["vout"]}]),
        json.dumps([data])))  # fmt: skip
    empty = bytes(8) + bytes([42]) + bytes.fromhex(script)
    assert raw.count(empty) == 1, raw.hex()
    raw = raw.replace(empty, (4_999).to_bytes(8, "little") + empty[8:])
    signed = json.loads(core.cli("signrawtransactionwithwallet", raw.hex(),
                                 json.dumps([coin])))  # fmt: skip
    try:
        bob.cli("sendrawtransaction", signed["hex"], "0", "10")
        raise AssertionError("pegged out less than scruple can pay")
    except subprocess.CalledProcessError as err:
        assert "pegout" in err.stderr, err.stderr

    # Any wallet can pay to the address that the CLI makes
    pegout, pegout_address = bob.pegout(payout_address)
    recipient, change = (core.cli("getnewaddress") for _ in range(2))
    tx = core.pay(coin, [
        {recipient: btc(paid)},
        {with_prefix(pegout_address, "bcrt"): btc(withdrawn)},
        {change: btc(amounts["bech32"] - paid - withdrawn - fee)},
    ])  # fmt: skip
    txid = bob.cli("sendrawtransaction", tx)
    wait_for("payment is confirmed", lambda: bob.cli(
        "getrawtransaction", txid, "1").get("confirmations"))  # fmt: skip
    fees = find_output(alice, fees_address, coin["height"] + 100)
    assert fees["amount"] == btc(fee), fees
    log("ok: the miner got the fee")

    pegout_txid = pegout.communicate(timeout=60)[0].strip()
    assert pegout.returncode == 0
    log("ok: the CLI pegged out what was paid to its address")
    [pending] = wait_for("the peg-out is confirmed",
                         lambda: bob.pegs()["pending"])  # fmt: skip
    assert withdrawn - 2_000 < pending["amount"] < withdrawn, pending
    withdrawn = pending["amount"]
    assert pending["txid"] == pegout_txid, pending
    bundle = bob.pegs()["bundle"]
    assert bundle["amount"] == withdrawn, bundle
    [receiver] = bundle["receivers"]
    out = scruple.cli("drivechain", "propose", "--slot", str(SLOT), "--pay",
                      f"{receiver['receiver']}:{receiver['amount']}",
                      "--wallet", miner_wallet)  # fmt: skip
    to = re.search(r"d?xsl\d?1[0-9a-z]{30,}|xsl2:[0-9a-f]{64}", out)[0]
    wait_for("peg-out is proposed",
             lambda: scruple.send(miner_wallet, to, 100_000))  # fmt: skip
    announce(scruple, out, lambda: not bob.pegs()["pending"])
    wait_for("miners vote for it, and scruple pays it",
             lambda: not bob.pegs()["pending"], 90)  # fmt: skip
    balance = scruple.cli("balance", "--wallet", dir / "payout.json")
    assert btc(withdrawn) in balance, balance
    assert scruple.slot_balance() == total - withdrawn
    log("ok: scruple's slot balance matches the coins here")
    deposited -= withdrawn

    # The rest was burned here
    supply = bob.cli("gettxoutsetinfo")["total_amount"]
    assert f"{supply:.8f}" == btc(total - withdrawn), supply

    # From scratch
    carol = Node("carol", dir, scruple, bob)
    wait_for("a new node syncs from bob",
             lambda: carol.tip() == alice.tip())  # fmt: skip
    a, b = (n.pegs() for n in (alice, carol))
    keys = ("pending", "bundle")
    assert [a[k] for k in keys] == [b[k] for k in keys]
    # A restart
    stop(bob.process)
    bob.start()
    wait_for("bob catches up after a restart",
             lambda: bob.tip() == alice.tip())  # fmt: skip

    # Scruple reorgs away a deposit
    stop(miner)
    fork = scruple.fork("fork")
    miner = start_miner(scruple)
    address = ours(core.cli("getnewaddress"))
    start = alice.cli("getblockcount")
    deposit(address, COIN)
    wait_for("another deposit is credited", lambda:
             find_output(bob, address, start) and alice.tip() == bob.tip())  # fmt: skip
    stop(miner)
    orphaned = alice.tip()
    blocks = scruple.height() - fork.height() + 5
    fork.cli("mine", "--to", miner_address, "--blocks", str(blocks))
    stop(scruple.process)
    scruple.start("--peer", fork.p2p)
    wait_for("scruple switches to the fork",
             lambda: scruple.height() == fork.height())  # fmt: skip
    wait_for("all nodes take the deposit back", lambda: all(
        find_output(node, address, start) is None
        and node.tip() != orphaned for node in (alice, bob, carol)))  # fmt: skip
    height = alice.cli("getblockcount")
    miner = start_miner(scruple)
    wait_for("the chain goes on from there", lambda:
             alice.cli("getblockcount") > height + 3
             and alice.tip() == bob.tip() == carol.tip())  # fmt: skip
    supply = carol.cli("gettxoutsetinfo")["total_amount"]
    assert f"{supply:.8f}" == btc(total - withdrawn), supply
    log("ok: the supply is right after all of it")


if __name__ == "__main__":
    test = {"chain": test_chain, "pool": test_pool}[(sys.argv + ["chain"])[1]]
    keep = os.environ.get("KEEP_DIR")
    dir = Path(keep or tempfile.mkdtemp(prefix="bitscruple-test-"))
    dir.mkdir(parents=True, exist_ok=True)
    try:
        test(dir)
        log("passed")
    except BaseException as err:
        log(f"FAILED: {err!r}\nlogs in {dir}")
        keep = True
        raise
    finally:
        for process in list(processes):
            stop(process)
        if not keep:
            shutil.rmtree(dir)
