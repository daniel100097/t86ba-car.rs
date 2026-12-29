//! System updates from the releases of this project on GitHub.
//!
//! GitHub's certificate shows that a file comes from there. `car-rs --update`
//! checks the image and writes it into the slot that is not running.
use crate::{Result, bad, https::Client};
use std::{
    fmt, fs,
    io::{BufReader, Read, Write},
    process::{Command, Stdio},
};

const RELEASES: &str = "https://github.com/daniel100097/t86ba-car.rs/releases";
const RUNNING: &str = "/usr/lib/car/version";
const BOARD: &str = "t86ba";
/// The size of a slot.
const LARGEST: usize = 0x75_0000;
/// `car-rs --update` prints a dot for each.
const BLOCK: usize = 0x1_0000;

/// Where releases come from.
pub struct Source {
    pub client: Client,
    pub releases: String,
}

/// Such as 0.3. Compares by number, so 0.10 comes after 0.9.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Version(pub u32, pub u32);

impl Version {
    fn parse(text: &str) -> Option<Self> {
        let (major, minor) = text.split_once('.')?;
        Some(Self(major.parse().ok()?, minor.parse().ok()?))
    }

    /// The release that a build such as "v0.3" or "v0.3-2-g1234567" is based on.
    /// 0.0 comes before every release.
    fn of_build(text: &str) -> Self {
        let text = text.trim().strip_prefix('v').unwrap_or_default();
        let release = text.split('-').next().and_then(Self::parse);
        release.unwrap_or(Self(0, 0))
    }
}

impl fmt::Display for Version {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}.{}", self.0, self.1)
    }
}

#[derive(Debug, PartialEq, Eq)]
pub struct Release {
    pub version: Version,
    size: usize,
}

impl Release {
    /// Takes `BOARD VERSION SIZE`.
    fn parse(line: &str) -> Result<Self> {
        let invalid = || bad("the release description is invalid");
        let [board, version, size] = line.split_whitespace().collect::<Vec<_>>()[..] else {
            return Err(invalid());
        };
        if board != BOARD {
            return Err(bad("the release is for another display"));
        }
        Ok(Self {
            version: Version::parse(version).ok_or_else(invalid)?,
            size: size.parse().map_err(|_| invalid())?,
        })
    }
}

impl Source {
    fn github() -> Result<Self> {
        let roots = webpki_roots::TLS_SERVER_ROOTS.iter().cloned().collect();
        Ok(Self {
            client: Client::new(roots)?,
            releases: RELEASES.into(),
        })
    }

    pub fn latest(&self) -> Result<Release> {
        let url = format!("{}/latest/download/update.txt", self.releases);
        let mut text = String::new();
        let content = self.client.get(&url)?;
        content.take(1024).read_to_string(&mut text)?;
        Release::parse(&text)
    }

    /// The image of a release. Reports how many bytes have arrived.
    pub fn image(&self, release: &Release, mut arrived: impl FnMut(usize)) -> Result<Vec<u8>> {
        if release.size > LARGEST {
            return Err(bad("the release is too large"));
        }
        let url = format!("{}/download/v{}/system.img", self.releases, release.version);
        let mut reader = self.client.get(&url)?;
        let mut image = Vec::with_capacity(release.size);
        let mut part = [0; 0x4000];
        loop {
            let n = reader.read(&mut part)?;
            let part = part.get(..n).unwrap_or_default();
            if part.is_empty() {
                break;
            }
            image.extend_from_slice(part);
            if image.len() > release.size {
                break;
            }
            arrived(image.len());
        }
        if image.len() != release.size {
            return Err(bad("the image is not complete"));
        }
        Ok(image)
    }
}

/// Hands an image to the program that writes it. Reports how many blocks are in
/// flash.
pub fn write(image: &[u8], mut program: Command, mut written: impl FnMut(usize)) -> Result<()> {
    let mut child = program
        .stdin(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;
    // Dropping the input afterwards marks the end of the image.
    let sent = child.stdin.take().map(|mut input| input.write_all(image));
    let (mut said, mut blocks) = (Vec::new(), 0);
    if let Some(errors) = child.stderr.take() {
        for byte in BufReader::new(errors).bytes() {
            let byte = byte?;
            said.push(byte);
            if byte == b'.' {
                blocks += 1;
                written(blocks);
            }
        }
    }
    if child.wait()?.success() && matches!(sent, Some(Ok(()))) {
        return Ok(());
    }
    Err(bad(String::from_utf8_lossy(&said).trim().to_owned()))
}

fn newer(source: &Source) -> Result<Option<Release>> {
    let release = source.latest()?;
    let running = Version::of_build(&fs::read_to_string(RUNNING)?);
    Ok((release.version > running).then_some(release))
}

/// Prints the version of the latest release if this system is older.
pub fn check() -> Result<()> {
    if let Some(release) = newer(&source()?)? {
        println!("{}", release.version);
    }
    Ok(())
}

/// Prints how much is done, in percent. The first half is the transfer.
pub fn install() -> Result<()> {
    let source = source()?;
    let release = newer(&source)?.ok_or_else(|| bad("this system is up to date"))?;
    let mut last = 0;
    let mut progress = |done: usize, of: usize, from: usize| {
        let now = from + (done * 50 / of.max(1)).min(50);
        if now > last {
            last = now;
            println!("{now}");
        }
    };
    let image = source.image(&release, |bytes| progress(bytes, release.size, 0))?;
    let mut program = Command::new("/bin/car-rs");
    program.arg("--update");
    let blocks = image.len().div_ceil(BLOCK);
    write(&image, program, |block| progress(block, blocks, 50))
}

/// Test builds may take updates from elsewhere.
fn source() -> Result<Source> {
    #[cfg(feature = "mock")]
    if let Ok(releases) = std::env::var("CAR_UPDATE_RELEASES") {
        use rustls::pki_types::{CertificateDer, pem::PemObject};
        let root = fs::read(std::env::var("CAR_UPDATE_ROOT").map_err(bad)?)?;
        let mut roots = rustls::RootCertStore::empty();
        roots
            .add(CertificateDer::from_pem_slice(&root).map_err(bad)?)
            .map_err(bad)?;
        return Ok(Source {
            client: Client::new(roots)?,
            releases,
        });
    }
    Source::github()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builds_count_from_their_release() {
        assert_eq!(Version::of_build("v0.3\n"), Version(0, 3));
        assert_eq!(Version::of_build("v0.12-4-g25c7a01-dirty"), Version(0, 12));
        for none in ["", "25c7a01", "v", "v1", "vx.1", "dev", "v-1.0"] {
            assert_eq!(Version::of_build(none), Version(0, 0), "{none}");
        }
        assert!(Version(0, 10) > Version(0, 9) && Version(1, 0) > Version(0, 10));
        assert_eq!(Version(0, 10).to_string(), "0.10");
    }
}
