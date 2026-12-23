# Castling

Castling swaps large folders between a Windows PC and an Android phone over USB, even when neither has room for both.

It is named after the one chess move where two pieces trade places.

![Two folders chosen to change sides, with the free space afterwards, the estimated speed and the estimated time](docs/castling-plan.png)

You have a 60 GB game on the laptop and another on the phone. You want them the other way round, and there isn't 60 GB free on either. Castling copies a piece, checks it, frees the space it came from, and repeats in both directions until the two folders have traded places.

**Before you start** back up both folders and close programs using them. A swap deletes originals after copy checks. The planner reserves 10 GiB on the PC and 5 GiB on the phone, plus working space. It never splits a file, so there has to be room for your largest one.

If you'd rather do it by hand, here's [how to swap big folders when your PC and phone are both full](https://allusions.pages.dev/castling/pc-and-phone-full/).

**[Download the preview for Windows](https://github.com/allusionsafk/castling/releases/tag/v0.1.0)**

> **Status: preview, tested on one phone.** On 14 December 2026, Castling swapped folders with a Galaxy S26 Ultra, including a 1.99 GB file each way. The cable was pulled three times mid-swap. Each time every file still had a complete copy, and the swap resumed and finished. Other phones are untested. Castling deletes originals by design: keep a backup of anything you can't replace.

## What you see

![A swap in progress, with the current speed, average, estimate, a graph of speed over time and the time left](docs/castling-swap.png)

- **Before:** what will be free on each side afterwards, the estimated speed and the estimated time. Estimates come from this phone's last measured speed. Until there is one, Castling makes a rough guess from the USB connection and says so.
- **During:** the speed now, the average, the estimate, the fastest so far, the time left and a graph you can point at.
- **After:** how much moved, how long it took and how many files were matched.

These pictures show the real app with pretend folders and a simulated phone. The speeds in them are not measurements of a real one.

## How your files are protected

- An original is deleted only after its copy has been read back on the other device and its SHA-256 matches.
- Before deleting anything, Castling writes a receipt to disk. Receipts help with interrupted transfers. Power-loss recovery has not been qualified.
- It works in small pieces of about 1 GB, so most of your data is untouched at any moment.
- **Put everything back** attempts to reverse an unfinished swap. Recovery can stop if either copy is missing or different. Preserve both folders and the recovery records.
- A resumed transfer can recopy some edits. Concurrent changes are unsupported. Keep the same phone connected.

### Recovery changes under review

The development branch checks interrupted copies against the original before resuming. A mismatch stops the swap. Keep both versions, save a separate backup and move the conflicting destination outside both swap folders before resuming. If both versions are missing, restore from backup first. These checks are absent from preview 0.1.0.

## What it doesn't keep

Castling moves file contents, names, folders and modified times. It does not keep Windows permissions, alternate data streams, or the read-only and hidden flags. It refuses folders that contain links or junctions.

Games and other apps won't find a folder while it is on the phone. Bring it back before you use it.

## Use it

You need Windows 10 or 11, an Android phone, a USB data cable and Google's free [platform-tools](https://developer.android.com/tools/releases/platform-tools). Castling doesn't include platform-tools, because Google's licence doesn't allow it.

1. Download the zip from [Releases](https://github.com/allusionsafk/castling/releases), extract it and open `Castling.exe`. There is no installer. The app is not code-signed, so Windows may warn you about it.
2. Connect the phone. Castling shows the steps for a Samsung, another Android phone or an iPhone, and recognises most phones by itself.
3. On a Samsung, turn off Auto Blocker (Settings › Security and privacy). It blocks USB debugging.
4. Tap Build number seven times (Settings › About phone, under Software information on a Samsung), then turn on USB debugging in Developer options.
5. Unlock the phone and tap Allow.
6. Add a folder on either side and send it across.

You can lock the phone during a swap. Leave the cable in.

Use a USB 3 cable and port if you can. Castling shows what the connection agreed on. USB debugging gives a trusted PC wide access to your phone, so turn it off when you've finished, and turn Auto Blocker back on. Some Samsung phones turn Auto Blocker on again by themselves after about 30 minutes. If that stops a swap, turn it off and choose Resume.

**Why not the normal file connection (MTP)?** MTP is how Explorer opens a phone. It can't check a copy on the phone, or carry on part-way through a large file. Castling needs both before it may delete an original.

**iPhone:** Castling can't swap with one. An iPhone has no USB debugging and doesn't let a PC move whole folders in and out. Use the Photos app in Windows for photos and videos, and [Apple Devices](https://support.apple.com/120402) for files inside apps that share them.

## Build it

Install [Rust](https://rustup.rs) 1.92 or later, then:

```powershell
cargo build --release
```

The app is `target\release\Castling.exe`. Downloads are built from this repository by [GitHub Actions](.github/workflows/release.yml). To check that yours was:

```powershell
gh attestation verify Castling.exe -R allusionsafk/castling
```

## Test it

```powershell
cargo test -- --test-threads=1
```

The tests run real swaps over real sockets against a simulated phone that executes the same shell scripts. They cut the cable at seven different points, corrupt data in transit, fill the disk and drive the window. They need Git for Windows, for its `sh`.

To test on your own phone, using only folders the test makes itself:

```powershell
cargo test --release --test device -- --ignored --nocapture a_real_device
```

To pull the cable yourself when it asks, and check that nothing was lost:

```powershell
cargo test --release --test device -- --ignored --nocapture a_pulled_cable
```

## Privacy

Castling has no account, no analytics and no network access beyond the ADB server on your own PC. Its folder list and swap receipts are in `%LOCALAPPDATA%\ALLUSIONS\Castling`.

## Licence

[MIT](LICENSE). The typeface is [Archivo](assets/OFL-Archivo.txt), under the SIL Open Font License. Other components are listed in [THIRD-PARTY.txt](THIRD-PARTY.txt).

Made by [ALLUSIONS](https://allusions.pages.dev). Android is a trademark of Google LLC.
