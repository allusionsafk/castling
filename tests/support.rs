//! A stand-in for Google's ADB server plus a phone.
//!
//! It speaks the real wire protocol over a real socket and runs Castling's real
//! phone scripts with a real `sh`, inside a temporary folder that plays `/sdcard`.
//! It is not Android: toybox, FUSE and USB still need a physical phone.
#![allow(dead_code)]

use std::fs;
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicI64, AtomicU64, Ordering};
use std::time::{Duration, UNIX_EPOCH};

#[derive(Default)]
pub struct Faults {
    /// Drop the connection after this many more bytes. Negative means never.
    pub cut_after: AtomicI64,
    /// Flip one byte in the next file received by the phone.
    pub corrupt_next: AtomicBool,
    /// Pretend the phone has this much free space. Zero means ask the disk.
    pub free: AtomicU64,
    /// Bytes per second, for pictures of a believable transfer. Zero means flat out.
    pub throttle: AtomicU64,
    /// Lose this many bytes from the end of a command's input, as when the cable is pulled while it is sent.
    pub lost_input: AtomicU64,
    /// Counts down once per command or transfer session; the one that reaches zero is cut. Negative means never.
    pub cut_request: AtomicI64,
    /// Cut that command after it has run, so that only its answer is lost.
    pub cut_answer: AtomicBool,
    /// No phone on the cable.
    pub absent: AtomicBool,
}

pub struct FakePhone {
    pub port: u16,
    pub sdcard: PathBuf,
    pub faults: Arc<Faults>,
}

fn sh() -> PathBuf {
    let git = [r"C:\Program Files\Git\bin\sh.exe", r"C:\Program Files\Git\usr\bin\sh.exe"];
    git.iter().map(PathBuf::from).find(|p| p.is_file()).expect("these tests need Git for Windows")
}
fn unix(path: &Path) -> String {
    let s = path.to_str().unwrap().replace('\\', "/");
    format!("/{}{}", s[..1].to_lowercase(), &s[2..])
}

impl FakePhone {
    pub fn start(sdcard: &Path) -> Self {
        fs::create_dir_all(sdcard).unwrap();
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let faults = Arc::new(Faults { cut_after: AtomicI64::new(-1), cut_request: AtomicI64::new(-1), ..Default::default() });
        let phone = Self { port: listener.local_addr().unwrap().port(), sdcard: sdcard.to_owned(), faults: faults.clone() };
        let sdcard = sdcard.to_owned();
        std::thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                let (sdcard, faults) = (sdcard.clone(), faults.clone());
                std::thread::spawn(move || drop(serve(stream, &sdcard, &faults)));
            }
        });
        phone
    }
}

fn request(stream: &mut TcpStream) -> std::io::Result<String> {
    let mut size = [0; 4];
    stream.read_exact(&mut size)?;
    let mut body = vec![0; usize::from_str_radix(std::str::from_utf8(&size).unwrap(), 16).unwrap()];
    stream.read_exact(&mut body)?;
    Ok(String::from_utf8(body).unwrap())
}
fn answer(stream: &mut TcpStream, text: &str) -> std::io::Result<()> {
    stream.write_all(format!("OKAY{:04x}{text}", text.len()).as_bytes())
}

fn serve(mut stream: TcpStream, sdcard: &Path, faults: &Faults) -> std::io::Result<()> {
    stream.set_nodelay(true)?;
    let first = request(&mut stream)?;
    match first.as_str() {
        "host:devices-l" if faults.absent.load(Ordering::SeqCst) => return answer(&mut stream, ""),
        "host:devices-l" => return answer(&mut stream, "FAKE01 device product:x model:Demo_phone device:x transport_id:1\n"),
        "host:track-devices-proto-text" => return answer(&mut stream, "device {\n serial: \"FAKE01\"\n negotiated_speed: 5000\n}\n"),
        s if s.starts_with("host:transport:") => stream.write_all(b"OKAY")?,
        _ => return stream.write_all(b"FAIL0003no."),
    }
    let service = request(&mut stream)?;
    stream.write_all(b"OKAY")?;
    let left = faults.cut_request.load(Ordering::SeqCst);
    let cut = left >= 0 && faults.cut_request.fetch_sub(1, Ordering::SeqCst) == 0;
    let answered = !cut || faults.cut_answer.load(Ordering::SeqCst);
    if cut && !answered {
        return unplugged(&stream, faults);
    }
    if service == "sync:" {
        if cut { unplugged(&stream, faults) } else { sync(stream, sdcard, faults) }
    } else {
        shell(stream, service.strip_prefix("shell,v2,raw:").unwrap(), sdcard, faults, cut)
    }
}

/// True once the simulated cable has been pulled.
fn cut(faults: &Faults, bytes: usize) -> bool {
    let left = faults.cut_after.load(Ordering::SeqCst);
    left >= 0 && faults.cut_after.fetch_sub(bytes as i64, Ordering::SeqCst) <= bytes as i64
}
fn unplugged<T>(stream: &TcpStream, faults: &Faults) -> std::io::Result<T> {
    faults.cut_after.store(-1, Ordering::SeqCst); // Plugged back in for the next connection.
    let _ = stream.shutdown(std::net::Shutdown::Both);
    Err(std::io::Error::other("unplugged"))
}
fn pace(faults: &Faults, bytes: usize) {
    let rate = faults.throttle.load(Ordering::Relaxed);
    if rate > 0 {
        std::thread::sleep(Duration::from_secs_f64(bytes as f64 / rate as f64));
    }
}

fn sync(mut stream: TcpStream, sdcard: &Path, faults: &Faults) -> std::io::Result<()> {
    let local = |remote: &str| sdcard.join(remote.strip_prefix("/sdcard/").unwrap());
    let head = |stream: &mut TcpStream| -> std::io::Result<([u8; 4], usize)> {
        let mut h = [0; 8];
        stream.read_exact(&mut h)?;
        Ok((h[..4].try_into().unwrap(), u32::from_le_bytes(h[4..].try_into().unwrap()) as usize))
    };
    loop {
        let (id, size) = head(&mut stream)?;
        let mut path = vec![0; size];
        stream.read_exact(&mut path)?;
        let path = String::from_utf8(path).unwrap();
        match &id {
            b"SEND" => {
                let path = local(path.rsplit_once(',').unwrap().0);
                fs::create_dir_all(path.parent().unwrap())?;
                let mut file = fs::File::create(&path)?;
                let mut corrupt = faults.corrupt_next.swap(false, Ordering::SeqCst);
                loop {
                    let (id, size) = head(&mut stream)?;
                    if &id == b"DONE" {
                        file.set_modified(UNIX_EPOCH + Duration::from_secs(size as u64))?;
                        stream.write_all(b"OKAY\0\0\0\0")?;
                        break;
                    }
                    let mut body = vec![0; size];
                    stream.read_exact(&mut body)?;
                    if std::mem::take(&mut corrupt) {
                        body[0] ^= 1;
                    }
                    file.write_all(&body)?;
                    pace(faults, size);
                    if cut(faults, size) {
                        return unplugged(&stream, faults);
                    }
                }
            }
            b"RECV" => {
                let mut file = fs::File::open(local(&path))?;
                let mut body = vec![0; 64 * 1024];
                loop {
                    let n = file.read(&mut body)?;
                    if n == 0 {
                        stream.write_all(b"DONE\0\0\0\0")?;
                        break;
                    }
                    stream.write_all(b"DATA")?;
                    stream.write_all(&(n as u32).to_le_bytes())?;
                    stream.write_all(&body[..n])?;
                    pace(faults, n);
                    if cut(faults, n) {
                        return unplugged(&stream, faults);
                    }
                }
            }
            _ => panic!("unexpected sync request"),
        }
    }
}

fn shell(mut stream: TcpStream, script: &str, sdcard: &Path, faults: &Faults, mute: bool) -> std::io::Result<()> {
    let packet = |id: u8, body: &[u8]| [&[id][..], &(body.len() as u32).to_le_bytes(), body].concat();
    let free = faults.free.load(Ordering::SeqCst);
    if script == "df -k /sdcard" && free > 0 {
        let total = 477_000_000_u64;
        let df = format!(
            "Filesystem 1K-blocks Used Available Use% Mounted on\n/dev/fuse {total} {} {} 50% /storage/emulated\n",
            total - free / 1024,
            free / 1024
        );
        stream.write_all(&packet(1, df.as_bytes()))?;
        return stream.write_all(&packet(3, &[0]));
    }
    if script.starts_with("settings get") {
        stream.write_all(&packet(1, b"Demo phone\n"))?;
        return stream.write_all(&packet(3, &[0]));
    }
    let script = if script == "sync" { "true".into() } else { script.replace("/sdcard", &unix(sdcard)) };
    // Through a file, because Windows command-line quoting would alter the script.
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let file = std::env::temp_dir().join(format!("castling-fake-{}-{}.sh", std::process::id(), NEXT.fetch_add(1, Ordering::SeqCst)));
    fs::write(&file, format!("export PATH=/usr/bin:$PATH TMPDIR=/tmp\n{script}\n"))?;
    let _cleanup = Cleanup(file.clone());
    let mut child = Command::new(sh()).arg(&file).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn()?;
    let mut stdin = child.stdin.take();
    let mut reader = stream.try_clone()?;
    let lost = faults.lost_input.load(Ordering::SeqCst) as usize;
    std::thread::spawn(move || {
        let mut head = [0; 5];
        while reader.read_exact(&mut head).is_ok() {
            let mut body = vec![0; u32::from_le_bytes(head[1..].try_into().unwrap()) as usize];
            if reader.read_exact(&mut body).is_err() {
                break;
            }
            // As on Android: 0 is input, 4 ends it, and anything else is ignored.
            match (head[0], &mut stdin) {
                (0, Some(pipe)) => {
                    let _ = pipe.write_all(&body[..body.len().saturating_sub(lost)]);
                    if lost > 0 {
                        break;
                    }
                }
                (4, _) => stdin = None,
                _ => {}
            }
        }
    });
    let mut errors = child.stderr.take().unwrap();
    let errors = std::thread::spawn(move || {
        let mut text = Vec::new();
        let _ = errors.read_to_end(&mut text);
        text
    });
    let mut out = child.stdout.take().unwrap();
    let mut body = vec![0; 32 * 1024];
    loop {
        let n = out.read(&mut body)?;
        if n == 0 {
            break;
        }
        if !mute {
            stream.write_all(&packet(1, &body[..n]))?;
        }
    }
    let problems = errors.join().unwrap();
    let code = child.wait()?.code().unwrap_or(1) as u8;
    if mute {
        return unplugged(&stream, faults); // It ran; only the answer is lost.
    }
    stream.write_all(&packet(2, &problems))?;
    stream.write_all(&packet(3, &[code]))
}

struct Cleanup(PathBuf);
impl Drop for Cleanup {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
    }
}
