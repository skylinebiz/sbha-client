# SkylineBiz Health Agent (SBHA)

> **0.2.0 is in development.** The code here works, but there are no downloads yet.

**Know that a computer is failing while there is still time to fix it calmly.**

SBHA is a small open-source service that watches a computer around the clock, hard disk health first, and reports to a central server ([sbha-server](https://github.com/skylinebiz/sbha-server)), to your own [Uptime Kuma](https://github.com/louislam/uptime-kuma), or to both.

## Why SBHA exists

Businesses are often frightened into buying heavy, expensive servers. Unless you are running something as time-critical as a rocket, you do not need one for a PHP application, a billing system or a shop's point of sale.

Ordinary hard disks, SSDs and memory are good, and they run reliably for years. The real risk is that nobody is watching them, so when one does wear out, it takes the business by surprise.

Server parts die too, and their replacements come at server prices. RAID arrays, hot spares and cloned disks waiting to take over solve a problem most small businesses do not have. What they need is an early warning: disk health dropping, temperature climbing, space running out. Then the disk can be cloned and swapped for a normal part, at a normal price, on a day that suits you.

SBHA gives you that warning. It is not a crystal ball: some disks die without any sign, so keep your backups.

## What it monitors

**Hard disk health** is the headline check. For every physical disk SBHA shows a health percentage, calculated like Hard Disk Sentinel, with the reason for every reduction, plus temperature, bad sectors and their growth, SSD wear, powered-on hours and an estimate of the remaining life.

| Check | Catches | Default |
|---|---|---|
| **Hard disk health** | A dying disk | Alert below 25%, warn below 50% |
| Disk temperature | Overheating disk | Warn 50 °C, alert 60 °C |
| Free space, per volume | Full disk | Alert below 10% **or** 20 GB; warn below 15% or 50 GB |
| Volume writable | Volume turned read-only | Alert |
| CPU, average over the interval | Runaway program | Warn 85%, alert 95% |
| Memory | Memory running out | Warn 85%, alert 95% |
| Pagefile / swap | Memory thrashing | Warn 50%, alert 80% |
| System temperature | Overheating | Warn 80 °C, alert 95 °C (Linux only) |
| Clock | Wrong billing timestamps | Warn 60 s, alert 300 s |
| Pending reboot | Half-installed updates | Warn |
| Antivirus, any product | No antivirus on, or its definitions out of date | Warn |
| UPS / battery | Power cut, battery draining | On battery: warn below 50%, alert below 30% |
| Unexpected reboots | Power or hardware trouble | Warn at 3 in 24 hours |
| Programs, Windows services, ports, web addresses | Point of sale or database stopped | Off until you list them; then alert |
| Backup freshness | Backup job stopped | Off until you set a path; warn 20 h, alert 26 h |
| Local gateway and DNS | Network trouble in the shop | Off; warn |
| Internet | Information only | Never alerts |

Every check can be switched off and every limit changed. **Each disk, drive, sensor, service, port, web address and backup is checked separately and can have limits of its own**, for example a stricter temperature for one old hard disk. Volumes smaller than 32 GB, such as recovery partitions, are judged by percentage only. Cloud and network drives are ignored.

SBHA knows no antivirus by name. It asks the Windows Security Center, where every product registers itself. Windows Server has no Security Center; there SBHA asks Microsoft Defender and looks for the file-scanning driver that every antivirus must load. That shows that an antivirus is running, but not whether its definitions are current or its protection was paused.

## How health is scored

SBHA calculates health the way [Hard Disk Sentinel documents it](https://www.hdsentinel.com/help/en/52_cond.html), so the two should normally show the same number. SBHA is an independent program and is not connected with Hard Disk Sentinel.

**Hard disks** start at 100%. Each kind of problem takes away a percentage, up to a limit, and what remains is multiplied:

| Problem | Default method: per unit, at most | Strict method: per unit, at most |
|---|---|---|
| Reallocated sectors (5) | 1%, 70% | 6%, 60% |
| Seek errors (7) | 0.5%, 20% | 2%, 20% |
| Spin retries (10) | 3%, 60% | 6%, 40% |
| Reallocation events (196) | 0.6%, 30% | 4%, 30% |
| Pending sectors (197) | 0.6%, 48% | 4%, 30% |
| Offline-uncorrectable sectors (198) | 1%, 70% | 6%, 60% |

For example, 2 reallocated sectors leave 98%. With 5 pending sectors as well, 98% × 97% = 95%.

**SSDs and NVMe disks** start at their remaining write life instead of 100%: a disk that has used 31% of its rated life shows 69%. If less spare area than life remains, the spare area counts. Any of the problems above reduce it further.

**0%** means the disk itself reports that it is failing: SMART status FAILED, or an NVMe critical warning other than temperature.

So a lower number on an SSD is usually normal wear, not a fault. `sbha status` shows the reason for every reduction. Temperature has its own check. CRC errors, error-log entries and reported uncorrectable errors are listed under "Also seen", but do not change the percentage.

Hard Disk Sentinel does not publish everything. SBHA counts NVMe media errors like offline-uncorrectable sectors, which is our own choice, and special rules for particular disk models may still give a different number.

The default limits are also Hard Disk Sentinel's: warning below 50%, alert below 25%. **A few bad sectors on a hard disk therefore lower the number only slightly and do not alert.** To hear about them early, use the strict method or higher limits on computers with hard disks:

```
sbha configure --disk-health-strict yes --disk-health-min-percent 80 --disk-health-warn-percent 90
```

Do not use such high limits for SSDs, where normal wear would cross them. The percentage is an engineering estimate, not a promise.

## The central server

With [sbha-server](https://github.com/skylinebiz/sbha-server), all computers of an organization are on one page, with graphs, alerts and an inventory of the disks. It is optional: without it, SBHA works alone or with Uptime Kuma.

- **Joining:** the setup asks for the server's address and the organization's name. The computer then waits there until an administrator of the organization accepts it. A short code, shown on both sides, proves that it is the right computer. Until then the server stores nothing about its health.
- **What is sent:** the check results shown by `sbha status`, including disk models and serial numbers. Never passwords, files or the Kuma URL.
- **Offline:** readings are kept on the computer, about a month at the usual interval, and sent when the server can be reached again.
- **What the server can change:** limits, which checks run, and whether the remote control app is in use (see below). Nothing else: no commands, programs, addresses, names or passwords. The computer itself enforces this and writes every change to its log. `sbha configure --server-changes no` refuses changes altogether.

## Remote control

If the SBHA remote control app is installed on the computer, SBHA sets it up for the central server by itself and adds the computer to the address book of its organization. Nothing has to be typed.

- It works only when the super admin of the central server switched it on for the organization and an administrator accepted the computer.
- Only administrators of the same organization can connect, and they also need the password of the computer's remote control app. The central server refuses everybody else.
- Every session is listed on the central server with name and time.
- To forbid it on this computer: switch off "Administrators of the organization may control this computer" in the web page, or type `sbha configure --remote-control no`. Nobody can switch it back on from the central server.

## How alerting with Uptime Kuma works

1. **A confirmed failure is reported at once.** When a check fails 3 times in a row, SBHA tells Kuma "down", with the reason. Two passes in a row bring it back "up". With the default 5-minute interval, a failure is confirmed 10 minutes after it is first seen.
2. **Silence is patient.** A computer that is switched off at night or offline for a weekend sends nothing, and that is no alarm. Only 72 hours of total silence is.

Warnings travel inside the normal heartbeat and never raise an alarm. Something SBHA cannot read is "unknown", which is never treated as bad.

Use exactly these settings for the monitor in Uptime Kuma:

| Setting | Value |
|---|---|
| Monitor Type | Push |
| Heartbeat Interval | **259200** (72 hours × 3600) |
| Retries | **0** |

If you change the silence grace (48 to 72 hours), use hours × 3600. A heartbeat looks like this:

```
OK | Disk0 96% 41C | free 132GB | CPU 23% RAM 61%
```

While Kuma cannot be reached, checks continue. The first heartbeat afterwards says how long contact was lost and what failed meanwhile.

## Windows quick start

1. Download `sbha-setup.exe` from the Releases page.
2. Double-click it.
3. Answer three questions: the port of the web page, the address of the central server, and the name of your organization there. Press Enter at the last one to use no central server.

That is all. Everything SBHA needs is inside. It runs on Windows 7 SP1 and later and on the Windows Server versions of the same age (2008 R2 SP1 and later), 32-bit and 64-bit. Server Core has no browser; use the commands there. See [INSTALL.md](INSTALL.md) for details.

## Configuration

Change settings whenever you like; they apply from the next check, without a restart.

- **Central server:** the limits of every computer of your organization
- **Questions:** `sbha setup` for the three of the installation, `sbha configure` for all
- **Web page:** `http://127.0.0.1:9717` on the computer itself, with the web page password. The four most used settings come first: disk health, disk temperature, disk space and average CPU. The rest is under **Advanced settings**.
- **Own limits for one component:** the web page, or `sbha limits`. Example: `sbha limits "space:D:" warn=10 alert=5`
- **File:** `C:\ProgramData\SBHA\config.toml`, explained in [config.example.toml](examples/config.example.toml)
- **Script:**

```
sbha configure --non-interactive --name "Jaipur Store 1" --kuma-url <url> --disk-free-min-gb 100
```

`sbha --help` lists every option. `sbha status` checks everything immediately; `--json` is for scripts. Its exit code is 0 for healthy, 1 for critical and 2 for warnings only.

If another program already uses port 9717, the installer suggests a free one. `sbha web-port` changes it later.

The web page answers only on the computer itself. Everyone who uses that computer can look at it, but **changing settings needs the web page password**. Until an administrator sets one with `sbha set-password`, the page only shows results. SBHA stores only a salted hash, and pauses for a minute after five wrong tries. For scripts there is `--ui-password`, but other programs may see it on the command line while it runs.

To hide the results too, set `ui-token`, or switch the page off with `sbha configure --ui no`. If you open the page to the network, use a trusted network only: the connection is not encrypted. The Kuma URL is a secret: SBHA never displays it and masks it in the log.

## Architecture

One compiled Rust program runs as a Windows service, systemd unit or launchd daemon. It only makes outgoing connections, apart from the optional local web page. Disk data comes from the bundled [smartmontools](https://www.smartmontools.org/) `smartctl`, a separate program. That copy is fixed to one version and never updates itself; a newer one arrives with a new SBHA release, when you run the new installer.

Git holds only source; programs are on the Releases page. Releases are built locally with `scripts/build-release.sh`, which fetches the bundled smartctl from there and checks it. There is no CI. The Rust version is fixed at 1.77.2, the last that supports Windows 7.

**Linux:** build with `cargo build --release -p sbha --features linux-tls` (needs a C compiler), install smartmontools from your distribution, then run `sbha setup` and `sbha install-service` as root. Linux has had far less testing than Windows.

**macOS:** the same commands; smartmontools comes from Homebrew. The program compiles, and the reading of Apple's tools has unit tests, but **it has not run on a real Mac yet**. It has no CPU temperature or pending-reboot check there.

`tests/e2e.mjs` runs the real client against a real test server.

## Roadmap

- Windows temperature, fan and voltage sensors
- Vendor-specific disk rules, and more side-by-side comparison with Hard Disk Sentinel
- Windows disk error events, RAID controller status, disk latency, certificate expiry
- Signed installer
- Remote control within an organization, and signed automatic updates

## Licence and contributing

SBHA is [Apache-2.0](LICENSE). smartmontools keeps its own licence, GPL-2.0; see [THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md). Issues and pull requests are welcome; please run `cargo test` first.

Made by [SkylineBiz Private Limited](https://skylinebiz.in), Jaipur.
