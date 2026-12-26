# Setup and installation

## Status

BIP324 v2 P2P (v1 only on an opt-in wallet-sync listener). Cluster mempool
with Libre admission and **consensus script checks on accept**. Electrum
serves confirmed + unconfirmed (TLS via reverse proxy). Mainnet is safe to
run. A consensus split is vanishingly unlikely. The runbook is
[`mainnet.md`](mainnet.md). **1.0** is the release planned for further
hardening, a support window, and signed binaries.

Every script and signature is checked by default. `--milestone HEIGHT` skips
those checks up to a height.

Architecture and confirm pipeline: [`docs/architecture.md`](../../docs/architecture.md),
[`docs/concurrency.md`](../../docs/concurrency.md). Download defaults to **1024**
concurrent getdata (not a tip-distance cap). At most **64** blocks are in
transit per peer; a 16 MiB payload cap stops one peer holding 64 large bodies.

## Build

The scruple crate is a path dependency, so its repository has to sit next to
this one, as `../scruple`:

```bash
cargo build --release -p rbitcoin-node -p rbitcoin-cli
./target/release/rbitcoin-node --help
```

### TLS

The daemon does not terminate TLS. Keep its application listeners on loopback
and put a proxy in front. With nginx, Esplora and RPC go over HTTPS and
Electrum is TLS-wrapped TCP on port 50002:

```nginx
http {
  server {
    listen 443 ssl;
    server_name node.example.com;
    ssl_certificate /etc/ssl/node.example.com/fullchain.pem;
    ssl_certificate_key /etc/ssl/node.example.com/key.pem;
    location / { proxy_pass http://127.0.0.1:3000; }
    location /rpc/ { proxy_pass http://127.0.0.1:8332/; }
  }
}
stream {
  server {
    listen 50002 ssl;
    proxy_pass 127.0.0.1:50001;
    ssl_certificate /etc/ssl/node.example.com/fullchain.pem;
    ssl_certificate_key /etc/ssl/node.example.com/key.pem;
  }
}
```

Apply authentication and network policy to RPC for your deployment.

### Files

**Windows store files** are opened `FILE_FLAG_OVERLAPPED` (IOCP). Header
create/open/grow use positional `ReadFile`/`WriteFile` +
`SetFileInformationByHandle`, not std `Read`/`Write`/`Seek`. Mixed
`./datadir\store\...` in logs is display only — not a path bug.

Default `--datadir` is cwd-relative `datadir` via
`PathBuf::from(".").join("datadir")` (`./datadir` on Unix, `.\datadir` on
Windows).

### Stop timeout

A stop flushes the store and can take tens of seconds during catch-up
([`mainnet.md`](mainnet.md)). A systemd unit should allow 5 minutes, because
the default is 90 s and a kill on timeout is a `kill -9`:

```ini
[Service]
TimeoutStopSec=5min
```

### Low-priority service on a shared Linux host

Initial block download (IBD) sustains CPU and storage work for a long time. On
a workstation or multipurpose server, running the service at low priority can
keep interactive work and latency-sensitive services responsive, while letting
rbitcoin use otherwise-idle resources.

This is an opt-in host policy, not a performance setting. Sync can slow
substantially under contention, and an idle I/O class can starve while
higher-priority storage work continues.

Idle `IOSchedulingClass` (and some filesystems, including bcachefs) can starve
`io_uring` completions. Expect `store: io_uring drain slow`, then at most one
recover per ~1000 heights. If the node aborts
(`store: completion session unusable`), restart as-is or with
`RBITCOIN_IO=pread`. There is no mid-IBD libc fallback.

For a regular systemd installation, create a service drop-in with
`systemctl edit rbitcoin.service`:

```ini
[Service]
Nice=19
CPUWeight=10
IOWeight=10
IOSchedulingClass=idle
```

Apply it at a planned service restart.

These controls cover different layers:

- `Nice=19` lowers CPU scheduling priority for every rbitcoin thread.
- `CPUWeight=10` requests a smaller relative CPU share than sibling cgroups
  with the default weight of 100 through the cgroup v2 CPU controller and the
  standard fair scheduler.
- `IOSchedulingClass=idle` requests the kernel's idle per-process I/O class.
- `IOWeight=10` gives the service a smaller relative share through the cgroup
  v2 I/O controller.

Weights divide resources only when eligible cgroups compete; they are not
bandwidth caps. On an otherwise idle host, these settings still allow rbitcoin
to use the available CPU and storage. They do not limit process memory or
network traffic.

Add memory limits only from a separate, host-specific capacity plan. An
undersized limit can terminate the node or make IBD impractically slow. The
scripthash extract and `tx.head` rebuild size their worker pools from the
smaller of `MemAvailable` and the cgroup v2 headroom (`MemoryMax=`,
`MemoryHigh=`), so a limit lowers parallelism instead of inviting the OOM
killer. One extract worker still needs about 1.5 GiB.

I/O priority is also storage-stack dependent. Linux currently implements
per-process I/O priorities in the `bfq` and `mq-deadline` schedulers; `none`
does not make `IOSchedulingClass=idle` effective. `mq-deadline` honors that
process class but does not implement cgroup weights. `IOWeight` needs BFQ group
scheduling or a configured kernel I/O cost controller; accepting the systemd
setting alone does not prove that the storage stack enforces it.

rbitcoin uses multiple OS threads and bulk `io_uring` or positional I/O, but
systemd places all service tasks in the same cgroup. The kernel and active
device scheduler still decide how strongly these requests are separated from
other workloads.

#### Select the block-device I/O scheduler

Identify every physical device that backs `--datadir` and `--datadir-cold`. Layered
storage such as LVM, RAID, dm-crypt, or multi-device filesystems may involve
more than the mount's immediate block device:

```bash
findmnt -no SOURCE --target /var/lib/rbitcoin-mainnet
lsblk -o NAME,TYPE,PKNAME,MOUNTPOINTS
cat /sys/block/nvme0n1/queue/scheduler
```

The active scheduler appears in brackets, for example:

```text
none [mq-deadline] kyber
```

When the goal is to honor the idle I/O class, `mq-deadline` is a conservative
choice when the device offers it. BFQ also implements process priorities and
cgroup weights, and may improve latency isolation, but its fairness machinery
can reduce throughput or add overhead on fast devices.

Do not prescribe BFQ solely because a device is rotational or NVMe; test the
tradeoff on the actual host. If maximum throughput matters more than isolation,
leaving `none` active may be correct, even though process I/O priority will not
apply.

Test a supported scheduler until reboot:

```bash
echo mq-deadline | sudo tee /sys/block/nvme0n1/queue/scheduler
```

The scheduler is device-wide, so this changes policy for every workload using
that device, not only rbitcoin. Persist it only after verifying the physical
device and available scheduler. A udev rule should match a stable device
identity rather than a probe-order name:

```udev
ACTION=="add", SUBSYSTEM=="block", ENV{DEVTYPE}=="disk", \
  ENV{ID_WWN}=="<device-WWN>", ATTR{queue/scheduler}="mq-deadline"
```

Check the property first with
`udevadm info --query=property --name=/dev/nvme0n1`. Use another stable property
such as `ID_SERIAL` if the device exports no `ID_WWN`.

Re-check `/sys/block/<device>/queue/scheduler` after reboot. See the kernel
documentation for [block I/O priorities](https://docs.kernel.org/block/ioprio.html),
[BFQ](https://docs.kernel.org/block/bfq-iosched.html), and
[switching schedulers](https://kernel.org/doc/html/latest/block/switching-sched.html),
plus systemd's
[`systemd.exec`](https://www.freedesktop.org/software/systemd/man/latest/systemd.exec.html)
and
[`systemd.resource-control`](https://www.freedesktop.org/software/systemd/man/latest/systemd.resource-control.html)
manuals for the enforcement boundaries.
