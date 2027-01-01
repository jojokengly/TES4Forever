# TES4Forever Unofficial Build

TES4Forever is a clean-room reimplementation of *The Elder Scrolls IV: Oblivion* engine
built on NVForever. This archive is an **unofficial community fork build** from
`https://github.com/jojokengly/TES4Forever` (`[FORK-ONLY]`) — not an official release from
`LootJunkieAzza/TES4Forever`.

**It ships no game content**: you must supply your own lawful copy of *The Elder Scrolls IV:
Oblivion* (classic 2006 edition with `Oblivion.esm` and its base BSAs). TES4Forever only
reads your game's `Data` folder and never modifies the original Oblivion install or
`Documents\My Games\Oblivion`.

## What is in this archive

| File | What it is |
|---|---|
| `tes4forever(.exe)` | the game: opens on the main menu; `--explore` for the free-camera explorer |
| `tes4forever-launcher(.exe)` | the offline unofficial launcher: game folder setup, Play, settings, and load order (news, analytics, and uploads disabled) |
| `nvf-viewer(.exe)` | the asset viewer: meshes, textures, and animations from your data |
| `fnvtool(.exe)` | the command-line tool: setup, paths, archive, and plugin inspection as JSON |
| `tes4forever.cmd` / `.sh`, `nvf-viewer.cmd` / `.sh` | wrapper scripts that point the programs at `schemas/` beside them |
| `dxcompiler.dll` (Windows, when present) | the DirectX shader compiler, built from Microsoft's open source (NCSA licence: `DXC-LICENSE.TXT`, `DXC-ThirdPartyNotices.txt`) |
| `schemas/` | record, NIF, and script-function schemas the programs read at start-up |

## Running

Unpack anywhere **outside** your Oblivion install folder (for example `C:\Games\TES4Forever`)
and run `tes4forever-launcher.exe` (Windows) or `./tes4forever-launcher` (Linux).

1. On first launch, the launcher opens to the **Game folder** page.
2. Click **Browse** and select your classic 2006 Oblivion folder (either `...\Oblivion` or
   `...\Oblivion\Data` containing `Oblivion.esm`), then click **Save**.
3. Click **Play** to launch `tes4forever.exe`.

You can also launch directly from the command line (`--data` overrides the saved folder for
one run):

```
tes4forever.cmd                            # open the main menu
tes4forever.cmd --play --new-game          # start directly into the opening
tes4forever.cmd --explore                  # free-camera explorer
tes4forever.cmd --help                     # list all command-line options
nvf-viewer.cmd --mesh meshes\...
```

On Windows, double-click `tes4forever.exe` or start it through `tes4forever-launcher.exe`.
Pass `--console` to attach to or open a console window. In PowerShell, use
`& .\tes4forever.exe --help | Out-Host` or `tes4forever.cmd --help`.

The Linux binaries require glibc 2.39 or newer (Ubuntu 24.04, Fedora 40, or newer). On
Linux, use the `.sh` wrappers and pass `--data` (or configure your Oblivion folder in the
launcher).

## Privacy & Offline Defaults

This unofficial fork build disables network features by default:

- **No news fetching** from upstream sites or GitHub.
- **No analytics, telemetry, bug-report, or benchmark uploads** (`NVF_OFFICIAL_BUILD` is
  omitted at build time and launcher upload endpoints are disabled).

## Licence

Licensed under GPL-3.0-or-later (`LICENSE`); see `LEGAL.md` for legal notices and
`THIRD-PARTY-LICENSES.txt` for third-party package licences.
