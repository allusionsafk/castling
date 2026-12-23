//! A small client for the ADB server that ships with Google's platform-tools.
//!
//! Castling talks to the server's local socket directly instead of scraping
//! `adb push` output. That gives an exact byte count for the live speed, and
//! never puts a file name through a Windows command line.

use crate::error::{Fail, Result, ensure, fail};
use crate::model::{Entry, Files, Hashes, MIB, Tree, check_relative, check_remote};
use sha2::{Digest, Sha256};
use std::fs::File;
use std::io::{BufReader, Read, Seek, SeekFrom, Write};
use std::net::{Ipv4Addr, SocketAddrV4, TcpStream};
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

const CHUNK: usize = 64 * 1024;
const NO_WINDOW: u32 = 0x0800_0000;
const MAX_REPLY: usize = 16 * MIB as usize;

/// Called with each number of bytes moved. Returning an error stops the transfer.
pub type Tick<'a> = &'a (dyn Fn(u64) -> Result<()> + Sync);

fn gone(e: impl std::fmt::Display) -> Fail {
    Fail::Disconnected(format!("The phone stopped answering ({e}). Reconnect it, then choose Resume."))
}

pub fn port() -> u16 {
    std::env::var("ANDROID_ADB_SERVER_PORT").ok().and_then(|p| p.parse().ok()).unwrap_or(5037)
}

/// Finds adb.exe in the usual places. Castling does not bundle it.
pub fn find_adb(chosen: Option<&Path>) -> Option<PathBuf> {
    let mut places: Vec<PathBuf> = chosen.map(Path::to_owned).into_iter().collect();
    if let Ok(exe) = std::env::current_exe()
        && let Some(dir) = exe.parent()
    {
        places.push(dir.join(r"platform-tools\adb.exe"));
    }
    if let Some(local) = std::env::var_os("LOCALAPPDATA") {
        places.push(Path::new(&local).join(r"Android\Sdk\platform-tools\adb.exe"));
        places.push(Path::new(&local).join(r"Microsoft\WinGet\Links\adb.exe"));
    }
    places.push(r"C:\platform-tools\adb.exe".into());
    if let Some(path) = std::env::var_os("PATH") {
        places.extend(std::env::split_paths(&path).filter(|p| p.is_absolute()).map(|p| p.join("adb.exe")));
    }
    places.into_iter().find(|p| p.is_file())
}

fn dial(port: u16) -> std::io::Result<TcpStream> {
    let stream = TcpStream::connect_timeout(&SocketAddrV4::new(Ipv4Addr::LOCALHOST, port).into(), Duration::from_secs(2))?;
    stream.set_nodelay(true)?;
    Ok(stream)
}

/// Makes sure an ADB server is listening, starting one without a console window if needed.
pub fn ensure_server(adb: Option<&Path>, port: u16) -> Result<()> {
    if dial(port).is_ok() {
        return Ok(());
    }
    let Some(adb) = adb else {
        return fail("Castling needs Google's free Android platform-tools.");
    };
    let out = Command::new(adb).args(["-P", &port.to_string(), "start-server"]).creation_flags(NO_WINDOW).output()?;
    ensure(out.status.success() && dial(port).is_ok(), || "ADB could not start.".into())
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum State {
    Ready,
    /// Waiting for "Allow USB debugging" on the phone.
    Locked,
    Offline,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Device {
    pub serial: String,
    pub model: String,
    pub state: State,
    /// Negotiated USB link speed in megabits per second, when ADB knows it.
    pub link_mbps: Option<u32>,
}
impl Device {
    pub fn wireless(&self) -> bool {
        self.serial.contains([':', '.'])
    }
}

/// One request to the ADB server.
fn request(stream: &mut TcpStream, service: &str) -> Result<()> {
    let message = format!("{:04x}{service}", service.len());
    stream.write_all(message.as_bytes()).map_err(gone)?;
    let mut status = [0; 4];
    stream.read_exact(&mut status).map_err(gone)?;
    match &status {
        b"OKAY" => Ok(()),
        b"FAIL" => {
            let text = reply(stream)?;
            Err(Fail::Disconnected(match text.as_str() {
                t if t.contains("unauthorized") => "Unlock the phone and allow USB debugging.".into(),
                t if t.contains("not found") || t.contains("offline") => {
                    "The phone was disconnected. Reconnect it, then choose Resume.".into()
                }
                t => format!("ADB said: {t}"),
            }))
        }
        _ => fail("ADB sent an answer Castling doesn't understand."),
    }
}
fn reply(stream: &mut TcpStream) -> Result<String> {
    let mut size = [0; 4];
    stream.read_exact(&mut size).map_err(gone)?;
    let size = std::str::from_utf8(&size).ok().and_then(|s| usize::from_str_radix(s, 16).ok()).ok_or_else(|| gone("bad length"))?;
    let mut body = vec![0; size];
    stream.read_exact(&mut body).map_err(gone)?;
    Ok(String::from_utf8_lossy(&body).into_owned())
}

pub fn devices(port: u16) -> Result<Vec<Device>> {
    let ask = |service: &str| -> Result<String> {
        let mut stream = dial(port).map_err(gone)?;
        stream.set_read_timeout(Some(Duration::from_secs(4))).map_err(gone)?;
        request(&mut stream, service)?;
        reply(&mut stream)
    };
    let mut found = parse_devices(&ask("host:devices-l")?);
    // Newer servers also report the link speed. Older ones refuse, which is fine.
    if !found.is_empty()
        && let Ok(text) = ask("host:track-devices-proto-text")
    {
        for (serial, mbps) in parse_links(&text) {
            for device in found.iter_mut().filter(|d| d.serial == serial) {
                device.link_mbps = Some(mbps);
            }
        }
    }
    Ok(found)
}

fn parse_devices(list: &str) -> Vec<Device> {
    list.lines()
        .filter_map(|line| {
            let mut words = line.split_whitespace();
            let serial = words.next()?.to_owned();
            let state = match words.next()? {
                "device" => State::Ready,
                "unauthorized" | "authorizing" => State::Locked,
                _ => State::Offline,
            };
            let model = words.find_map(|w| w.strip_prefix("model:")).unwrap_or("Android phone").replace('_', " ");
            Some(Device { serial, model, state, link_mbps: None })
        })
        .collect()
}

fn parse_links(text: &str) -> Vec<(String, u32)> {
    let mut out = Vec::new();
    let mut serial = None;
    for line in text.lines() {
        if let Some((key, value)) = line.trim().split_once(':') {
            match key.trim() {
                "serial" => serial = Some(value.trim().trim_matches('"').to_owned()),
                "negotiated_speed" => {
                    if let (Some(s), Ok(mbps)) = (serial.clone(), value.trim().parse::<u32>())
                        && mbps > 0
                    {
                        out.push((s, mbps));
                    }
                }
                _ => {}
            }
        }
    }
    out
}

/// Single-quotes a string for the phone's shell.
fn quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', r"'\''"))
}

#[derive(Clone, Debug)]
pub struct Phone {
    pub serial: String,
    port: u16,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Space {
    pub free: u64,
    pub total: u64,
}

impl Phone {
    pub fn new(serial: &str, port: u16) -> Self {
        Self { serial: serial.into(), port }
    }

    fn open(&self, service: &str) -> Result<TcpStream> {
        let mut stream = dial(self.port).map_err(gone)?;
        // Large on purpose: hashing one 100 GB file on the phone sends nothing until it is done.
        stream.set_read_timeout(Some(Duration::from_secs(1800))).map_err(gone)?;
        stream.set_write_timeout(Some(Duration::from_secs(60))).map_err(gone)?;
        request(&mut stream, &format!("host:transport:{}", self.serial))?;
        request(&mut stream, service)?;
        Ok(stream)
    }

    /// Runs a script on the phone. `input` feeds its stdin; `output` receives stdout as it arrives.
    ///
    /// A script given input must read all of it. One that finishes with input still unread
    /// closes the connection early, and Windows may then discard the end of its answer.
    fn script(
        &self,
        script: &str,
        input: Option<&mut (dyn Read + Send)>,
        output: &mut dyn FnMut(&[u8]) -> Result<()>,
    ) -> Result<(u8, String)> {
        // Shell protocol packets: one id byte, a little-endian length, the body.
        const STDIN: u8 = 0;
        const STDOUT: u8 = 1;
        const STDERR: u8 = 2;
        const EXIT: u8 = 3;
        const STDIN_ENDS: u8 = 4;
        let stream = self.open(&format!("shell,v2,raw:{script}"))?;
        // Writing and reading run side by side, so a long file list can't deadlock
        // against a long answer.
        std::thread::scope(|scope| {
            let mut writer = &stream;
            if let Some(input) = input {
                scope.spawn(move || {
                    let mut packet = vec![0; 5 + CHUNK / 2];
                    loop {
                        let Ok(n) = input.read(&mut packet[5..]) else {
                            let _ = writer.shutdown(std::net::Shutdown::Both);
                            return;
                        };
                        packet[0] = if n == 0 { STDIN_ENDS } else { STDIN };
                        packet[1..5].copy_from_slice(&(n as u32).to_le_bytes());
                        // The script may finish early and close; its exit code says why.
                        if writer.write_all(&packet[..5 + n]).is_err() || n == 0 {
                            return;
                        }
                    }
                });
            }
            let mut reader = BufReader::with_capacity(MIB as usize, &stream);
            let mut problems = Vec::new();
            let mut body = Vec::new();
            let mut listen = || -> Result<u8> {
                loop {
                    let mut head = [0; 5];
                    reader.read_exact(&mut head).map_err(gone)?;
                    let size = u32::from_le_bytes(head[1..5].try_into().unwrap()) as usize;
                    ensure(size <= MAX_REPLY, || "The phone sent an oversized answer.".into())?;
                    body.resize(size, 0);
                    reader.read_exact(&mut body).map_err(gone)?;
                    match head[0] {
                        STDOUT => output(&body)?,
                        STDERR if problems.len() < 4096 => problems.extend_from_slice(&body),
                        EXIT => return Ok(body.first().copied().unwrap_or(1)),
                        _ => {}
                    }
                }
            };
            let code = listen();
            let _ = stream.shutdown(std::net::Shutdown::Both);
            Ok((code?, String::from_utf8_lossy(&problems).trim().into()))
        })
    }

    fn text(&self, script: &str, mut input: &[u8]) -> Result<(u8, String, String)> {
        let mut out = Vec::new();
        let (code, problems) = self.script(script, (!input.is_empty()).then_some(&mut input as _), &mut |bytes: &[u8]| {
            out.extend_from_slice(bytes);
            Ok(())
        })?;
        let out = String::from_utf8(out).map_err(|_| Fail::Other("A file name on the phone isn't valid text.".into()))?;
        Ok((code, out, problems))
    }
    fn run(&self, script: &str, input: &[u8]) -> Result<String> {
        let (code, out, problems) = self.text(script, input)?;
        ensure(code == 0, || format!("The phone refused a command: {problems}"))?;
        Ok(out)
    }

    /// The name shown in Android settings, if there is one.
    pub fn name(&self) -> Option<String> {
        let name = self.run("settings get global device_name", b"").ok()?;
        let name = name.trim();
        (!name.is_empty() && name != "null").then(|| name.to_owned())
    }

    pub fn space(&self) -> Result<Space> {
        let df = self.run("df -k /sdcard", b"")?;
        let fields: Vec<u64> = df.lines().last().unwrap_or("").split_whitespace().filter_map(|w| w.parse::<u64>().ok()).collect();
        // 1K-blocks, used, available
        match fields[..] {
            [total, _, free, ..] => Ok(Space { free: free * 1024, total: total * 1024 }),
            _ => fail("The phone's free space could not be read."),
        }
    }

    /// Folders that could be added, with no sizes: listing is quick, measuring is not.
    pub fn list(&self, root: &str) -> Result<Vec<String>> {
        let out = self.run(
            &format!(
                "cd {} && for d in */; do if [ -d \"$d\" ] && [ ! -L \"${{d%/}}\" ]; then printf '%s\\n' \"${{d%/}}\"; fi; done",
                quote(root)
            ),
            b"",
        )?;
        let mut names: Vec<String> = out.lines().map(str::to_owned).collect();
        names.sort_by_key(|n| n.to_lowercase());
        Ok(names)
    }

    pub fn scan(&self, root: &str) -> Result<Tree> {
        let root = quote(root);
        let script = format!(
            "[ ! -L {root} ] || exit 8; [ -e {root} ] || exit 0; cd {root} || exit 9; \
             [ -z \"$(find . ! -type f ! -type d | head -n 1)\" ] || exit 7; \
             find . -type d -exec stat -c 'd|%s|%Y|%n' {{}} + && find . -type f -exec stat -c 'f|%s|%Y|%n' {{}} +"
        );
        let (code, out, problems) = self.text(&script, b"")?;
        match code {
            0 => {}
            7 | 8 => return fail("That phone folder contains links or special files, which Castling won't move."),
            _ => return fail(format!("The phone folder could not be read: {problems}")),
        }
        let mut tree = Tree::default();
        for line in out.lines() {
            let (kind, name, entry) = parse_stat(line)?;
            if name == "." {
                continue;
            }
            let name = name.strip_prefix("./").unwrap_or(name);
            check_relative(name)?;
            if kind == "d" {
                tree.dirs.push(name.into());
            } else {
                ensure(tree.files.insert(name.into(), entry).is_none(), || format!("The phone listed {name} twice."))?;
            }
        }
        Ok(tree)
    }

    /// Looks at specific files. Ones that don't exist are simply absent from the answer.
    pub fn stat(&self, root: &str, paths: &[String]) -> Result<Files> {
        if paths.is_empty() {
            return Ok(Files::new());
        }
        let script = format!(
            "[ -d {0} ] || {{ cat >/dev/null; exit 0; }}; cd {0} || exit 9; xargs -0 stat -c 'f|%s|%Y|%n' 2>/dev/null; echo end",
            quote(root)
        );
        let out = self.run(&script, &names(paths))?;
        let mut files = Files::new();
        let mut ended = out.is_empty();
        for line in out.lines() {
            if line == "end" {
                ended = true;
                continue;
            }
            let (_, name, entry) = parse_stat(line)?;
            files.insert(name.strip_prefix("./").unwrap_or(name).into(), entry);
        }
        ensure(ended, || "The phone's answer was cut short.".into())?;
        Ok(files)
    }

    pub fn prefix_hash(&self, root: &str, path: &str, bytes: u64) -> Result<String> {
        check_remote(root, path)?;
        let name = quote(&format!("{root}/{path}"));
        let out = self.run(&format!("head -c {bytes} {name} | sha256sum"), b"")?;
        let hash = out.split_whitespace().next().unwrap_or("");
        ensure(hash.len() == 64 && hash.bytes().all(|b| b.is_ascii_hexdigit()), || "Cannot verify the partial file.".into())?;
        Ok(hash.to_ascii_lowercase())
    }

    /// SHA-256 on the phone itself. `done` hears about each finished file.
    pub fn hashes(&self, root: &str, paths: &[String], done: &dyn Fn(&str) -> Result<()>) -> Result<Hashes> {
        let mut out = Hashes::new();
        let mut rest = Vec::new();
        if paths.is_empty() {
            return Ok(out);
        }
        let list = names(paths);
        let (code, problems) = self.script(&format!("cd {} && xargs -0 sha256sum", quote(root)), Some(&mut &list[..]), &mut |bytes| {
            rest.extend_from_slice(bytes);
            while let Some(end) = rest.iter().position(|b| *b == b'\n') {
                let line: Vec<u8> = rest.drain(..=end).collect();
                let line = std::str::from_utf8(&line).unwrap_or("").trim_end();
                let (hash, name) = line.split_once(char::is_whitespace).unwrap_or_default();
                let name = name.trim_start().trim_start_matches('*');
                let name = name.strip_prefix("./").unwrap_or(name);
                ensure(hash.len() == 64 && hash.bytes().all(|b| b.is_ascii_hexdigit()), || {
                    "The phone's checksum could not be read.".into()
                })?;
                out.insert(name.to_owned(), hash.to_ascii_lowercase());
                done(name)?;
            }
            Ok(())
        })?;
        ensure(code == 0, || format!("The phone could not check its files: {problems}"))?;
        ensure(out.len() == paths.len() && paths.iter().all(|p| out.contains_key(p)), || "The phone didn't check every file.".into())?;
        Ok(out)
    }

    /// Deletes exactly these files. Callers must already hold a verified copy of each.
    pub fn remove(&self, root: &str, paths: &[String]) -> Result<()> {
        if paths.is_empty() {
            return Ok(());
        }
        // The phone checks that the whole list arrived first. If the cable were pulled while it was
        // being sent, a name cut short could otherwise be the name of a different file.
        let list = names(paths);
        let script = format!(
            "l=$(mktemp) || {{ cat >/dev/null; exit 9; }}; cat >\"$l\"; \
             if [ \"$(stat -c %s \"$l\")\" = {} ] && cd {}; then xargs -0 rm -- <\"$l\"; r=$?; else echo 'the list was cut short' >&2; r=9; fi; \
             rm -f \"$l\"; exit $r",
            list.len(),
            quote(root)
        );
        self.run(&script, &list).map(drop)
    }

    pub fn make_dirs(&self, root: &str, dirs: &[String]) -> Result<()> {
        self.run(&format!("mkdir -p {0} && cd {0}", quote(root)), b"")?;
        if dirs.is_empty() {
            return Ok(());
        }
        self.run(&format!("cd {} && xargs -0 mkdir -p", quote(root)), &names(dirs)).map(drop)
    }

    /// Keeps moved images and music out of the phone's gallery and players.
    pub fn hide_from_gallery(&self, root: &str) -> Result<()> {
        self.run(&format!("mkdir -p {0} && : > {0}/.nomedia", quote(root)), b"").map(drop)
    }

    /// Removes folders that are already empty. `rmdir` cannot remove anything else.
    pub fn prune(&self, root: &str) -> Result<()> {
        self.run(&format!("[ -d {0} ] && find {0} -depth -type d -exec rmdir {{}} + 2>/dev/null; true", quote(root)), b"").map(drop)
    }

    pub fn flush(&self) -> Result<()> {
        self.run("sync", b"").map(drop)
    }

    pub fn session(&self) -> Result<Session<'_>> {
        Ok(Session { phone: self, sync: None })
    }
}

fn names(paths: &[String]) -> Vec<u8> {
    paths.iter().flat_map(|p| [b"./", p.as_bytes(), b"\0"].concat()).collect()
}
fn parse_stat(line: &str) -> Result<(&str, &str, Entry)> {
    let fields: Vec<_> = line.splitn(4, '|').collect();
    let parsed = match fields[..] {
        [kind, bytes, seconds, name] => bytes.parse().ok().map(|bytes| {
            let seconds = seconds.parse::<i64>().unwrap_or(0).max(0) as u64;
            (kind, name, Entry { bytes, modified: seconds * 1_000_000_000 })
        }),
        _ => None,
    };
    parsed.ok_or_else(|| Fail::Other("The phone's file list could not be read.".into()))
}

/// A reusable file-transfer connection: thousands of small files share one.
pub struct Session<'a> {
    phone: &'a Phone,
    sync: Option<TcpStream>,
}

impl Session<'_> {
    fn sync(&mut self) -> Result<&mut TcpStream> {
        if self.sync.is_none() {
            self.sync = Some(self.phone.open("sync:")?);
        }
        Ok(self.sync.as_mut().unwrap())
    }

    /// Sends a whole file and returns the SHA-256 of what was read from the PC.
    pub fn send(&mut self, local: &mut File, root: &str, relative: &str, modified: u64, tick: Tick) -> Result<String> {
        check_remote(root, relative)?;
        let result = self.send_inner(local, &format!("{root}/{relative}"), modified, tick);
        if result.is_err() {
            self.sync = None; // Never reuse a connection that stopped half-way.
        }
        result
    }
    fn send_inner(&mut self, local: &mut File, remote: &str, modified: u64, tick: Tick) -> Result<String> {
        let stream = self.sync()?;
        let target = format!("{remote},33188"); // 0100644: a plain file
        stream.write_all(&[b"SEND", &(target.len() as u32).to_le_bytes()[..], target.as_bytes()].concat()).map_err(gone)?;
        let mut hash = Sha256::new();
        const PACKETS: usize = 16;
        let mut buffer = vec![0; PACKETS * (CHUNK + 8)];
        loop {
            let mut used = 0;
            let mut moved = 0;
            for _ in 0..PACKETS {
                let body = &mut buffer[used + 8..used + 8 + CHUNK];
                let n = fill(local, body)?;
                if n == 0 {
                    break;
                }
                hash.update(&body[..n]);
                buffer[used..used + 4].copy_from_slice(b"DATA");
                buffer[used + 4..used + 8].copy_from_slice(&(n as u32).to_le_bytes());
                used += 8 + n;
                moved += n as u64;
                if n < CHUNK {
                    break;
                }
            }
            if used == 0 {
                break;
            }
            if let Err(e) = stream.write_all(&buffer[..used]) {
                // The phone usually explains itself (for example, "No space left") before closing.
                return Err(finish(stream).err().unwrap_or_else(|| gone(e)));
            }
            tick(moved)?;
        }
        let seconds = (modified / 1_000_000_000).min(u32::MAX.into()) as u32;
        stream.write_all(&[b"DONE", &seconds.to_le_bytes()[..]].concat()).map_err(gone)?;
        finish(stream)?;
        Ok(format!("{:x}", hash.finalize()))
    }

    /// Receives a whole file into `local`.
    pub fn receive(&mut self, root: &str, relative: &str, local: &mut File, tick: Tick) -> Result<()> {
        check_remote(root, relative)?;
        let result = self.receive_inner(&format!("{root}/{relative}"), local, tick);
        if result.is_err() {
            self.sync = None;
        }
        result
    }
    fn receive_inner(&mut self, remote: &str, local: &mut File, tick: Tick) -> Result<()> {
        let stream = self.sync()?;
        stream.write_all(&[b"RECV", &(remote.len() as u32).to_le_bytes()[..], remote.as_bytes()].concat()).map_err(gone)?;
        let mut buffer = vec![0; MIB as usize];
        let mut used = 0;
        loop {
            let mut head = [0; 8];
            stream.read_exact(&mut head).map_err(gone)?;
            let size = u32::from_le_bytes(head[4..8].try_into().unwrap()) as usize;
            match &head[..4] {
                b"DATA" => {
                    ensure(size <= CHUNK, || "The phone sent an oversized block.".into())?;
                    if used + size > buffer.len() {
                        local.write_all(&buffer[..used])?;
                        used = 0;
                    }
                    stream.read_exact(&mut buffer[used..used + size]).map_err(gone)?;
                    used += size;
                    tick(size as u64)?;
                }
                b"DONE" => {
                    local.write_all(&buffer[..used])?;
                    return Ok(());
                }
                b"FAIL" => return refused(stream, size),
                _ => return fail("The phone sent an answer Castling doesn't understand."),
            }
        }
    }

    /// Continues an interrupted send by appending what is missing.
    pub fn send_rest(&self, local: &mut File, offset: u64, root: &str, relative: &str, modified: u64, tick: Tick) -> Result<()> {
        local.seek(SeekFrom::Start(offset))?;
        let remote = quote(&format!("{root}/{relative}"));
        let mut source = Counted { file: local, tick, stopped: None };
        let outcome = self.phone.script(&format!("cat >> {remote}"), Some(&mut source), &mut |_| Ok(()));
        if let Some(stopped) = source.stopped.take() {
            return Err(stopped);
        }
        let (code, problems) = outcome?;
        ensure(code == 0, || format!("The phone stopped writing: {problems}"))?;
        // Android's own clock tool; failure only loses the original date, never data.
        let _ = self.phone.run(&format!("touch -d @{} {remote}", modified / 1_000_000_000), b"");
        Ok(())
    }

    /// Continues an interrupted receive. `local` must be positioned at `offset`.
    pub fn receive_rest(&self, root: &str, relative: &str, offset: u64, local: &mut File, tick: Tick) -> Result<()> {
        let remote = quote(&format!("{root}/{relative}"));
        let (code, problems) = self.phone.script(&format!("tail -c +{} {remote}", offset + 1), None, &mut |bytes| {
            local.write_all(bytes)?;
            tick(bytes.len() as u64)
        })?;
        ensure(code == 0, || format!("The phone stopped reading: {problems}"))
    }
}

/// Reports progress while the shell protocol drains a file.
struct Counted<'a> {
    file: &'a mut File,
    tick: Tick<'a>,
    stopped: Option<Fail>,
}
impl Read for Counted<'_> {
    fn read(&mut self, out: &mut [u8]) -> std::io::Result<usize> {
        let n = self.file.read(out)?;
        if n > 0
            && let Err(stop) = (self.tick)(n as u64)
        {
            self.stopped = Some(stop);
            return Err(std::io::Error::other("stopped"));
        }
        Ok(n)
    }
}

fn fill(file: &mut File, out: &mut [u8]) -> Result<usize> {
    let mut used = 0;
    while used < out.len() {
        match file.read(&mut out[used..])? {
            0 => break,
            n => used += n,
        }
    }
    Ok(used)
}
fn finish(stream: &mut TcpStream) -> Result<()> {
    let mut head = [0; 8];
    stream.read_exact(&mut head).map_err(gone)?;
    let size = u32::from_le_bytes(head[4..8].try_into().unwrap()) as usize;
    match &head[..4] {
        b"OKAY" => Ok(()),
        b"FAIL" => refused(stream, size),
        _ => fail("The phone sent an answer Castling doesn't understand."),
    }
}
fn refused(stream: &mut TcpStream, size: usize) -> Result<()> {
    ensure(size <= CHUNK, || "The phone sent an oversized answer.".into())?;
    let mut text = vec![0; size];
    stream.read_exact(&mut text).map_err(gone)?;
    fail(format!("The phone said: {}", String::from_utf8_lossy(&text)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn device_lists_are_understood() {
        let list = "R5CX   device product:e3q model:SM_S948W device:e3q transport_id:4\nABC  unauthorized transport_id:5\n";
        let found = parse_devices(list);
        assert_eq!(found[0].model, "SM S948W");
        assert_eq!(found[0].state, State::Ready);
        assert_eq!(found[1].state, State::Locked);
        assert!(Device { serial: "192.168.1.4:5555".into(), ..found[0].clone() }.wireless());
    }
    #[test]
    fn link_speeds_are_optional() {
        let text = "device {\n serial: \"R5CX\"\n max_speed: 10000\n negotiated_speed: 5000\n}\ndevice {\n serial: \"ABC\"\n negotiated_speed: 0\n}";
        assert_eq!(parse_links(text), [("R5CX".to_owned(), 5000)]);
    }
    #[test]
    fn quoting_survives_apostrophes() {
        assert_eq!(quote("a'b"), r"'a'\''b'");
    }
}
