//! Finds, checks and starts new versions of SDK Sweep. The only part that goes online.
//!
//! Each release on GitHub has a small text, [`FILE`], next to the installer. It names the version
//! and the checksum of the installer and is signed with a key that only the maker has. Whoever
//! gets into the GitHub account can therefore not pass off another program as an update.
//!
//! - Nothing in the text is used before its signature was checked.
//! - Only versions above the running one are offered, so nobody is led back to an old one.
//! - The installer is checked while nobody can change it, and started right then.
//! - Requests carry nothing about the user or the PC.
#[cfg(windows)]
use std::ffi::OsString;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};

use ed25519_dalek::{Signature, VerifyingKey};
use sha2::{Digest, Sha256};

#[cfg(windows)]
mod http;

/// The signed text about the newest version.
pub const FILE: &str = "update-windows.txt";
const FIRST_LINE: &str = "SDK Sweep update for Windows";
/// Far more than either will ever need.
const MOST_TEXT: u64 = 4 * 1024;
const MOST_INSTALLER: u64 = 200 * 1024 * 1024;

pub type Key = [u8; 32];
/// Belongs to the private key that signs the releases, see `examples/sign.rs`.
pub const KEY: Key = hex_key("cd8906571d8d29485f68d03973083ac58795fb48a4eaca1abf48a503079a61b6");

/// Where updates come from and who has to have signed them.
#[derive(Clone, Debug)]
pub struct Source {
    pub address: String,
    pub key: Key,
}

impl Source {
    pub fn official() -> Self {
        Self { address: "https://github.com/alifmufthi91/sdk-sweep/releases".into(), key: KEY }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Version(pub [u32; 3]);

impl Version {
    pub fn parse(text: &str) -> Option<Self> {
        let mut parts = text.split('.').map(|p| {
            let plain = !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit()) && (p == "0" || !p.starts_with('0'));
            plain.then(|| p.parse().ok()).flatten()
        });
        let version = Self([parts.next()??, parts.next()??, parts.next()??]);
        parts.next().is_none().then_some(version)
    }
}

impl std::fmt::Display for Version {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        let [a, b, c] = self.0;
        write!(f, "{a}.{b}.{c}")
    }
}

/// A version whose signature was checked.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Release {
    pub version: Version,
    size: u64,
    sha256: [u8; 32],
}

impl Release {
    /// The text to sign for an installer.
    pub fn describe(version: Version, installer: &Path) -> io::Result<String> {
        let (size, sha256) = sum(&mut File::open(installer)?)?;
        Ok(format!("{FIRST_LINE}\nversion: {version}\nsize: {size}\nsha256: {}\n", hex(&sha256)))
    }

    /// Reads a signed text. `Err` with the reason if it isn't signed or doesn't make sense.
    pub fn read(text: &str, key: &Key) -> Result<Self, String> {
        const UNSIGNED: &str = "The information about the update isn't signed by the maker of SDK Sweep.";
        const UNCLEAR: &str = "The information about the update can't be read.";
        let (signed, signature) = text.split_once("signature: ").ok_or(UNSIGNED)?;
        let signature: [u8; 64] = unhex(signature.trim_end()).ok_or(UNSIGNED)?;
        let key = VerifyingKey::from_bytes(key).map_err(|_| UNSIGNED)?;
        key.verify_strict(signed.as_bytes(), &Signature::from_bytes(&signature)).map_err(|_| UNSIGNED)?;
        let lines: Vec<&str> = signed.lines().collect();
        let [FIRST_LINE, version, size, sha256] = lines[..] else { return Err(UNCLEAR.into()) };
        let field = |line: &str, name: &str| line.strip_prefix(name).map(str::to_string).ok_or(UNCLEAR);
        Ok(Self {
            version: Version::parse(&field(version, "version: ")?).ok_or(UNCLEAR)?,
            size: field(size, "size: ")?.parse().ok().filter(|s| *s <= MOST_INSTALLER).ok_or(UNCLEAR)?,
            sha256: unhex(&field(sha256, "sha256: ")?).ok_or(UNCLEAR)?,
        })
    }

    fn installer(&self) -> String {
        format!("SDK-Sweep-Setup-{}.exe", self.version)
    }

    /// Downloads the installer into a folder of its own and checks it. `got` counts the bytes.
    pub fn download(&self, source: &Source, folder: &Path, got: &AtomicU64) -> Result<PathBuf, String> {
        let address = format!("{}/download/v{}/{}", source.address, self.version, self.installer());
        let wrong = |e: io::Error| format!("The update could not be saved: {e}");
        fs::create_dir_all(folder).map_err(wrong)?;
        let path = folder.join(self.installer());
        let mut file = File::create(&path).map_err(wrong)?;
        let result = get(&address, self.size, &mut |part| {
            got.fetch_add(part.len() as u64, Relaxed);
            file.write_all(part)
        })
        .and_then(|()| file.sync_all().map_err(wrong));
        drop(file);
        let result = result.and_then(|()| self.open(&path).map(drop));
        if let Err(e) = result {
            let _ = fs::remove_file(&path);
            return Err(e);
        }
        Ok(path)
    }

    pub fn share(&self, got: u64) -> f32 {
        (got as f32 / self.size.max(1) as f32).min(1.)
    }

    /// Opens the installer if it is the right one. Nobody can change it while it stays open.
    fn open(&self, installer: &Path) -> Result<File, String> {
        let mut options = OpenOptions::new();
        options.read(true);
        #[cfg(windows)]
        {
            use std::os::windows::fs::OpenOptionsExt;
            const SHARE_READ: u32 = 1;
            options.share_mode(SHARE_READ);
        }
        let mut file = options.open(installer).map_err(|e| format!("The update can't be opened: {e}"))?;
        match sum(&mut file) {
            Ok(found) if found == (self.size, self.sha256) => Ok(file),
            Ok(_) => Err("The downloaded update is damaged or not the right one, so it was not installed.".into()),
            Err(e) => Err(format!("The update can't be read: {e}")),
        }
    }

    /// Starts the installer, which waits until SDK Sweep is closed, replaces it in the folder `to`
    /// and opens it again.
    pub fn install(&self, installer: &Path, to: &Path) -> Result<(), String> {
        let _open = self.open(installer)?;
        let mut command = std::process::Command::new(installer);
        command.args(["/S", "/UPDATE"]);
        // The installer wants this last and without quotes, even with spaces in it.
        #[cfg(windows)]
        {
            let mut place = OsString::from("/D=");
            place.push(to);
            std::os::windows::process::CommandExt::raw_arg(&mut command, place);
        }
        #[cfg(not(windows))]
        let _ = to;
        command
            .current_dir(installer.parent().unwrap_or(installer))
            .spawn()
            .map(drop)
            .map_err(|e| format!("The update could not be started: {e}"))
    }
}

/// Downloads the signed text about the newest version.
pub fn latest(source: &Source) -> Result<String, String> {
    let mut text = Vec::new();
    get(&format!("{}/latest/download/{FILE}", source.address), MOST_TEXT, &mut |part| {
        text.extend_from_slice(part);
        Ok(())
    })?;
    let text = String::from_utf8(text).map_err(|_| "The information about the update can't be read.")?;
    Release::read(&text, &source.key).map(|_| text)
}

/// Removes installers that earlier updates left. Only files with exactly such a name.
pub fn tidy(folder: &Path) {
    for entry in fs::read_dir(folder).into_iter().flatten().flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        let version = name.strip_prefix("SDK-Sweep-Setup-").and_then(|n| n.strip_suffix(".exe"));
        if version.and_then(Version::parse).is_some() && entry.file_type().is_ok_and(|t| t.is_file()) {
            let _ = fs::remove_file(entry.path());
        }
    }
    // Fails if anything else is in it, which is fine.
    let _ = fs::remove_dir(folder);
}

fn get(address: &str, most: u64, each: &mut dyn FnMut(&[u8]) -> io::Result<()>) -> Result<(), String> {
    #[cfg(windows)]
    return http::get(address, most, each);
    #[cfg(not(windows))]
    {
        let _ = (address, most, each);
        Err("Updates aren't available on this system yet.".into())
    }
}

fn sum(file: &mut File) -> io::Result<(u64, [u8; 32])> {
    let (mut hash, mut size, mut buffer) = (Sha256::new(), 0, vec![0; 64 * 1024]);
    loop {
        match file.read(&mut buffer)? {
            0 => return Ok((size, hash.finalize().into())),
            n => {
                hash.update(&buffer[..n]);
                size += n as u64;
            }
        }
    }
}

pub fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

pub fn unhex<const N: usize>(text: &str) -> Option<[u8; N]> {
    let mut out = [0; N];
    if text.len() != 2 * N || !text.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    for (n, byte) in out.iter_mut().enumerate() {
        *byte = u8::from_str_radix(&text[2 * n..2 * n + 2], 16).ok()?;
    }
    Some(out)
}

/// Like [`unhex`], but while compiling.
const fn hex_key(text: &str) -> Key {
    const fn digit(b: u8) -> u8 {
        match b {
            b'0'..=b'9' => b - b'0',
            b'a'..=b'f' => b - b'a' + 10,
            _ => panic!("not a hex digit"),
        }
    }
    let (text, mut key, mut n) = (text.as_bytes(), [0; 32], 0);
    assert!(text.len() == 64);
    while n < 32 {
        key[n] = digit(text[2 * n]) << 4 | digit(text[2 * n + 1]);
        n += 1;
    }
    key
}

#[cfg(test)]
mod tests {
    use super::*;
    use ed25519_dalek::{Signer, SigningKey};

    fn signed(text: &str, seed: u8) -> (String, Key) {
        let key = SigningKey::from_bytes(&[seed; 32]);
        let signature = hex(&key.sign(text.as_bytes()).to_bytes());
        (format!("{text}signature: {signature}\n"), key.verifying_key().to_bytes())
    }

    fn text(version: &str, content: &[u8]) -> String {
        let sum = hex(&Sha256::digest(content));
        format!("{FIRST_LINE}\nversion: {version}\nsize: {}\nsha256: {sum}\n", content.len())
    }

    fn folder(name: &str) -> PathBuf {
        let folder = std::env::temp_dir().join(format!("sweep-update-{name}-{}", std::process::id()));
        fs::create_dir_all(&folder).unwrap();
        folder
    }

    #[test]
    fn versions_compare_by_number() {
        let v = |t: &str| Version::parse(t).unwrap();
        assert!(v("2.10.0") > v("2.9.9") && v("3.0.0") > v("2.99.99") && v("2.3.0") == v("2.3.0"));
        for wrong in ["", "2", "2.3", "2.3.0.1", "2.3.x", "2.3.-1", "2.3.+1", "02.3.0", "2.3.99999999999", "2.3.0 ", "../2.3.0"] {
            assert_eq!(Version::parse(wrong), None, "{wrong}");
        }
    }

    #[test]
    fn only_a_text_with_the_right_signature_counts() {
        let (good, key) = signed(&text("2.4.0", b"setup"), 1);
        assert_eq!(Release::read(&good, &key).unwrap().version, Version([2, 4, 0]));
        assert!(Release::read(&good, &signed("", 2).1).is_err(), "another key");
        assert!(Release::read(&good, &KEY).is_err(), "the real key");
        for (from, to) in [("2.4.0", "9.9.9"), ("size: 5", "size: 6"), ("sha256: ", "sha256: 0"), ("version", "Version")] {
            assert!(good.contains(from));
            assert!(Release::read(&good.replacen(from, to, 1), &key).is_err(), "{from}");
        }
        assert!(Release::read(&text("2.4.0", b"setup"), &key).is_err(), "no signature");
        assert!(Release::read("", &key).is_err());
        assert!(Release::read(&format!("extra\n{good}"), &key).is_err());
    }

    #[test]
    fn a_signed_text_still_has_to_make_sense() {
        let good = text("2.4.0", b"setup");
        for wrong in [
            good.replace("Windows", "macOS"),
            good.replace("2.4.0", "2.4"),
            good.replace("size: 5", "size: 99999999999"),
            format!("{good}more: 1\n"),
            String::new(),
        ] {
            let (wrong, key) = signed(&wrong, 1);
            assert!(Release::read(&wrong, &key).is_err(), "{wrong}");
        }
    }

    #[test]
    fn the_real_key_is_usable() {
        assert!(VerifyingKey::from_bytes(&KEY).is_ok_and(|k| !k.is_weak()));
    }

    #[test]
    fn only_old_installers_are_tidied_up() {
        let folder = folder("tidy");
        for name in ["SDK-Sweep-Setup-2.4.0.exe", "SDK-Sweep-Setup-mine.exe", "SDK-Sweep-Setup-2.4.0.exe.txt", "other.exe"] {
            fs::write(folder.join(name), "x").unwrap();
        }
        tidy(&folder);
        assert!(!folder.join("SDK-Sweep-Setup-2.4.0.exe").exists());
        assert_eq!(fs::read_dir(&folder).unwrap().count(), 3);
        fs::remove_dir_all(folder).unwrap();
    }

    /// Answers requests on this PC, each path with its content.
    #[cfg(windows)]
    fn serve(files: Vec<(&'static str, Vec<u8>)>) -> String {
        use std::io::BufRead;
        let server = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let address = format!("http://{}", server.local_addr().unwrap());
        std::thread::spawn(move || {
            for stream in server.incoming() {
                let mut stream = stream.unwrap();
                let mut asked = String::new();
                let mut reader = io::BufReader::new(stream.try_clone().unwrap());
                reader.read_line(&mut asked).unwrap();
                let mut line = String::new();
                while reader.read_line(&mut line).unwrap() > 2 {
                    line.clear();
                }
                let path = asked.split(' ').nth(1).unwrap();
                let found = files.iter().find(|f| f.0 == path);
                let status = if found.is_some() { "200 OK" } else { "404 Not Found" };
                let body = found.map_or(&[][..], |f| &f.1);
                let _ = write!(stream, "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", body.len());
                let _ = stream.write_all(body);
            }
        });
        address
    }

    #[cfg(windows)]
    #[test]
    fn a_download_is_kept_only_if_it_is_the_signed_one() {
        const LATEST: &str = "/latest/download/update-windows.txt";
        const SETUP: &str = "/download/v2.4.0/SDK-Sweep-Setup-2.4.0.exe";
        let content = vec![7u8; 300_000];
        let (good, key) = signed(&text("2.4.0", &content), 1);
        let folder = folder("download");
        let attempt = |files| {
            let source = Source { address: serve(files), key };
            let release = Release::read(&latest(&source)?, &key)?;
            let got = AtomicU64::new(0);
            release.download(&source, &folder, &got).map(|p| (release, p, got.into_inner()))
        };
        let text = || (LATEST, good.clone().into_bytes());
        let (release, path, got) = attempt(vec![text(), (SETUP, content.clone())]).unwrap();
        assert_eq!((fs::read(&path).unwrap(), got), (content.clone(), 300_000));
        // While it is open to be started, nobody can change or replace it.
        let open = release.open(&path).unwrap();
        assert!(fs::write(&path, "bad").is_err() && fs::remove_file(&path).is_err());
        drop(open);
        // Changed after the download.
        fs::write(&path, "bad").unwrap();
        assert!(release.install(&path, &folder).unwrap_err().contains("damaged"));

        let mut changed = content.clone();
        changed[200_000] = 8;
        let longer = [content.clone(), vec![0]].concat();
        let shorter = content[1..].to_vec();
        for (why, wrong) in [("damaged", changed), ("larger", longer), ("damaged", shorter)] {
            let e = attempt(vec![text(), (SETUP, wrong)]).unwrap_err();
            assert!(e.contains(why), "{e}");
            assert!(!path.exists());
        }
        assert!(attempt(vec![text()]).unwrap_err().contains("no update"));
        assert!(attempt(vec![(LATEST, signed(&text_of_other(), 2).0.into_bytes())]).unwrap_err().contains("isn't signed"));
        assert!(attempt(vec![(LATEST, vec![b'x'; 10_000])]).unwrap_err().contains("larger"));
        assert!(attempt(vec![]).is_err());
        let nobody = Source { address: "http://127.0.0.1:1".into(), key };
        assert!(latest(&nobody).unwrap_err().contains("reached"));
        assert!(latest(&Source { address: "file:///C:/x".into(), key }).is_err());
        fs::remove_dir_all(folder).unwrap();
    }

    /// `cargo test -p sweep-update -- --ignored`
    #[cfg(windows)]
    #[test]
    #[ignore = "downloads the first public release from GitHub"]
    fn a_real_release_can_be_downloaded() {
        let sha256 = unhex("be748a9c9b5a24186cbf6ba0f57dabfa7ca5956df21cc86a99823ee1543a5a1f").unwrap();
        let mut release = Release { version: Version([2, 2, 1]), size: MOST_INSTALLER, sha256 };
        let (folder, got) = (folder("github"), AtomicU64::new(0));
        // The size isn't known here, so the first attempt only finds it out.
        assert!(release.download(&Source::official(), &folder, &got).unwrap_err().contains("damaged"));
        release.size = got.into_inner();
        release.download(&Source::official(), &folder, &AtomicU64::new(0)).unwrap();
        fs::remove_dir_all(folder).unwrap();
    }

    #[cfg(windows)]
    fn text_of_other() -> String {
        text("9.0.0", b"other")
    }
}
