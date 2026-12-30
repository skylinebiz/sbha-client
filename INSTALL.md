# Installing SBHA on Windows

You need one file, `sbha-setup.exe`, and an administrator password for the computer. It works on Windows 7 SP1 and later, 32-bit and 64-bit, and on Windows Server 2008 R2 SP1 and later.

## 1. Prepare

Have the exact name of your organization on the central server ready. Without a central server you need nothing for now.

**Only if you also use Uptime Kuma:**
Add a monitor with exactly these settings:

| Setting | Value |
|---|---|
| Monitor Type | Push |
| Heartbeat Interval | **259200** |
| Retries | **0** |

Copy its **Push URL**. The URL is a secret: anyone who has it can send false heartbeats.

## 2. Install

1. Double-click `sbha-setup.exe`.
2. Windows may show a blue "Windows protected your PC" window, because the installer is not signed yet. Click **More info**, then **Run anyway**.
3. Choose **Yes** when Windows asks for permission.
4. Press Enter to accept the port of the web page. If another program uses it, a free one is suggested.
5. Press Enter to accept the address of the central server, or type yours.
6. Type the name of your organization. The installer shows a code. Press Enter instead to use no central server.
7. The installer starts the service, which from now on starts with Windows, waits for the first check and shows the result. Take a screenshot if you like, then press Enter.

**Accept the computer:** sign in to the central server as an administrator of the organization. The computer is listed as waiting. Compare the code, then accept it.

**Uptime Kuma:** run `sbha configure --kuma-url <push URL>` as administrator. The monitor should turn green.

## 3. Check the result

Open a **new** command prompt and type `sbha status`:

```
SkylineBiz Health Agent (SBHA) 0.2.0
Computer:  Jaipur Store 1
Processor: Example CPU 3000, 6 cores, 12 threads
Time:      2026-12-29 17:13:59
Service:   running
Overall:   HEALTHY

HARD DISK HEALTH
  Disk0 EXAMPLE SSD 512 C:
    NVMe SSD, 512GB, serial XXXXXXXX
    Health          69%
      -31%   31% of rated write life used
    Temperature     41C
    Media errors    0
    Wear used       31%
    ...
  OK        Disk0 health           69%  [alert <25%, warn <50%]
...
smartctl: C:\Program Files\SBHA\tools\smartctl.exe (version 7.5 r5714)
```

In an ordinary command prompt you see the service's latest result. For a fresh check, open the command prompt with **Run as administrator**.

## Change settings

- Type `sbha configure`, or
- change the limits on the central server, or
- open `http://127.0.0.1:9717` on the computer, and enter the web page password to save. There is none at first: set it with `sbha set-password` as administrator.

The web page is also in the Start menu: **SkylineBiz Health Agent**. If you chose another port, use that one.

New settings apply from the next check.

**Own limits for one disk or drive:** on the web page, fill in its line below the shared limits. An empty field uses the shared limit. In a command prompt opened with **Run as administrator**, type `sbha limits` and choose from the list.

**Another port for the web page:** `sbha web-port`, also as administrator.

To set, replace or recover the web page password, type `sbha set-password` in a command prompt opened with **Run as administrator**. The old password is not needed.

## Upgrade

Double-click the new `sbha-setup.exe`. Your settings are kept. Coming from a version before 0.2.0, it asks once for the central server and the organization. (From 0.1.0, disk health limits still at the old 80/90% change to 25/50%, because health is calculated differently now.) To be asked for them again, run `sbha-setup.exe --configure`.

The bundled smartctl never updates itself. A newer version arrives only with a new SBHA release.

## Uninstall

Open **Installed apps** in the Windows settings (older Windows: **Programs and Features** in the Control Panel), choose **SkylineBiz Health Agent (SBHA)** and click **Uninstall**. Or double-click `Uninstall-SBHA.bat` in `C:\Program Files\SBHA`. It removes the service, the PATH entry and the program, and asks whether to delete your settings too.

## Troubleshooting

| Problem | What to do |
|---|---|
| The computer waits on the central server | An administrator of the organization must accept it there. |
| "There is no organization" | The name must be written as on the server; capitals do not matter. Run `sbha setup` as administrator. |
| The computer was removed on the server by mistake | Run `sbha setup` as administrator to join again. |
| Kuma stays grey or red after installing | Run `sbha status` and read "Last push" at the end. |
| "Kuma refused the heartbeat" | The push URL is wrong, or the monitor is paused in Kuma. Run `sbha configure`. |
| "the server answered ... but not like Uptime Kuma" | The URL points to something else. Copy the Push URL again. |
| SSD health is below 100% although nothing is wrong | Normal. It is the remaining write life, as in Hard Disk Sentinel. |
| Disk health is "unknown" | Some USB cases, RAID controllers and virtual machines hide disk data. SBHA does not alert for this. |
| Alert for low space on a volume that is always full | `sbha configure --disk-free-exclude E:` |
| The web page says "Settings are locked", or the password is forgotten | Run `sbha set-password` as administrator, then reload the page. |
| Antivirus on Windows Server shows only "running" | Normal. Windows Server does not tell whether another product is up to date. |
| `sbha` is not recognised | Open a new command prompt; old windows do not know the new PATH. |
| Secure connection fails on Windows 7 or 8 | Install all Windows updates. These systems lack some modern encryption methods, so the Kuma server must also offer one they know. |
| Service is not running | Look at the end of `C:\ProgramData\SBHA\sbha.log`. |
| Installer reports an error | Take a screenshot of the window and send it to your SkylineBiz contact. |

If the installer itself cannot run, unpack `SBHA-<version>-windows.zip` and double-click `Install-SBHA.bat` inside it. It does the same.
