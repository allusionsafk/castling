# Castling

Castling swaps large folders between a Windows PC and an Android phone over USB, even when neither has room for both.

It is named after the one chess move where two pieces trade places.

![Two folders chosen to change sides, with the free space afterwards, the estimated speed and the estimated time](docs/castling-plan.png)

You have a 60 GB game on the laptop and another on the phone. You want them the other way round, and there isn't 60 GB free on either. Castling copies a piece, checks it, frees the space it came from, and repeats in both directions until the two folders have traded places.

> **Status: preview.** The automated tests cover whole swaps, pauses and pulled cables against a simulated phone. Castling has not yet been tested on a physical phone, so there is no download yet. It deletes originals by design: keep a backup of anything you can't replace.

## What you see

![A swap in progress, with the current speed, average, estimate, a graph of speed over time and the time left](docs/castling-swap.png)

- **Before:** what will be free on each side afterwards, the estimated speed and the estimated time. Estimates come from this phone's last measured speed. Until there is one, Castling makes a rough guess from the USB connection and says so.
- **During:** the speed now, the average, the estimate, the fastest so far, the time left and a graph you can point at.
- **After:** how much moved, how long it took and how many files were matched.

These pictures show the real app with pretend folders and a simulated phone. The speeds in them are not measurements of a real one.

## How your files are protected

- An original is deleted only after its copy has been read back on the other device and its SHA-256 matches.
- Before deleting anything, Castling writes a receipt to disk. If the cable, the app or the power goes, it picks up from there.
- It works in small pieces of about 1 GB, so most of your data is untouched at any moment.
- **Put everything back** reverses an unfinished swap.
- It stops if a file changes mid-swap, if the destination already holds files, if a program has a file open, or if a different phone is connected.
- It leaves 10 GB free on the PC and 5 GB on the phone.

## What it doesn't keep

Castling moves file contents, names, folders and modified times. It does not keep Windows permissions, alternate data streams, or the read-only and hidden flags. It refuses folders that contain links or junctions.

Games and other apps won't find a folder while it is on the phone. Bring it back before you use it.

## Use it

You need Windows 10 or 11, an Android phone, a USB data cable and Google's free [platform-tools](https://developer.android.com/tools/releases/platform-tools). Castling doesn't include platform-tools, because Google's licence doesn't allow it.

1. On the phone, turn on Developer options, then USB debugging.
2. Connect the phone, unlock it, and allow this PC.
3. Add a folder on either side and send it across.

Use a USB 3 cable and port if you can. Castling shows what the connection agreed on. USB debugging gives a trusted PC wide access to your phone, so turn it off when you've finished.

## Build it

Install [Rust](https://rustup.rs) 1.92 or later, then:

```powershell
cargo build --release
```

The app is `target\release\Castling.exe`. It is not code-signed, so Windows may warn you about it.

## Test it

```powershell
cargo test -- --test-threads=1
```

The tests run real swaps over real sockets against a simulated phone that executes the same shell scripts. They cut the cable at seven different points, corrupt data in transit, fill the disk and drive the window. They need Git for Windows, for its `sh`.

To test on your own phone, using only folders the test makes itself:

```powershell
cargo test --release --test device -- --ignored --nocapture
```

## Privacy

Castling has no account, no analytics and no network access beyond the ADB server on your own PC. Its folder list and swap receipts are in `%LOCALAPPDATA%\ALLUSIONS\Castling`.

## Licence

[MIT](LICENSE). The typeface is [Archivo](assets/OFL-Archivo.txt), under the SIL Open Font License. Other components are listed in [THIRD-PARTY.txt](THIRD-PARTY.txt).

Made by [ALLUSIONS](https://allusions.pages.dev). Android is a trademark of Google LLC.
