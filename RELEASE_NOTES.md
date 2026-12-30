# Release notes

## 0.2.0 (in development)

- **Central server.** SBHA can report to [sbha-server](https://github.com/skylinebiz/sbha-server), alone or beside Uptime Kuma. Readings are kept while there is no connection.
- Limits can be changed on the central server, unless this is switched off on the computer.
- **Short setup:** port, central server, organization. Everything else is on the web page or the server. New command `sbha setup`.
- The web page password is no longer asked for during installation. Until `sbha set-password` sets one, the page only shows results.
- The web page has a new look.
- macOS, not yet tested on a real Mac.

## 0.1.3

- New web page. It starts with the answer: healthy, or what is wrong. Disks show a health bar with your limits, and checks are grouped.
- **Any antivirus is recognised**, not only Windows Defender. On Windows Server, which keeps no antivirus list, SBHA finds the product by its file-scanning driver.
- **Own limits per component.** Every disk, drive, temperature sensor, backup, service, port and web address can have limits of its own, be left out, or only warn. On the web page, or with the new command `sbha limits`.
- Disks are shown with model, type, size, serial number and drive letters, processors with name and cores.
- Settings start with disk health, disk temperature, disk space and average CPU. The rest is under Advanced.
- SBHA is listed in the installed apps of Windows, with Uninstall, and its web page in the Start menu.
- The installer checks the port of the web page and suggests another one if it is in use. New command `sbha web-port`.
- Several backup folders can be watched, separated by `;`.
- Two disks that report the same serial number (some USB cases) are no longer taken for one.
- The Linux service is also restarted after an unexpected normal exit.
- Settings have their own tab with on/off switches. Changed settings are marked, and the password is asked for when you save.
- The programs no longer contain the folder names of the computer they were built on.

## 0.1.2

- **Web page password.** Changing settings on the web page now needs a password. The installer asks for it, also during an upgrade. Without one, the page only shows results.
- New command `sbha set-password` (administrators), also in the menu.
- Only a salted hash is stored. After five wrong passwords, changes are blocked for a minute.
- A settings file that was not created by an administrator is now also checked before `sbha configure` saves it.

## 0.1.1

- Disk health is calculated with Hard Disk Sentinel's published method. SSDs show their remaining write life, so a disk with 31% wear shows 69% instead of 100%.
- New default limits, also Hard Disk Sentinel's: alert below 25%, warn below 50%. An upgrade changes the old 80/90% limits, unless you had chosen your own.
- New setting: strict calculation (`--disk-health-strict yes`).
- Temperature, CRC errors and error-log entries no longer lower the percentage.

## 0.1.0

First version.

- Hard disk health per disk, with a reason for every deduction
- Whole-computer checks: space, read-only volumes, CPU, memory, pagefile, clock, pending reboot, Windows Defender, UPS, unexpected reboots, programs, services, ports, web addresses, backups, network
- Uptime Kuma push: confirmed failures at once, 72 hours of patience with silence
- Single-file installer for Windows 7 SP1 and later, 32-bit and 64-bit
- Settings by questions, command line, web page or file
- smartmontools 7.5 included

Known limits:

- The installer is not signed, so Windows SmartScreen shows a warning.
- No CPU or motherboard temperature on Windows.
- Disks behind RAID controllers and many USB cases show "unknown" health.
- The bundled smartctl is version-pinned and does not update itself.
