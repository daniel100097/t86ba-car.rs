//! Just enough HTTP to talk to a public web server.
use crate::{Result, bad, crypto};
use rustls::{ClientConfig, ClientConnection, RootCertStore, StreamOwned, pki_types::ServerName};
use std::{
    io::{BufRead, BufReader, Error, Read, Write},
    net::{TcpStream, ToSocketAddrs},
    sync::Arc,
    time::Duration,
};

/// Tells operators which program asks.
const NAME: &str = concat!("car-projection/", env!("CARGO_PKG_VERSION"));
/// Longer than a slow phone network needs.
const PATIENCE: Duration = Duration::from_secs(20);
/// For all headers together. GitHub sends about 5 kB.
const HEADERS: u64 = 1 << 16;

/// Checks servers against these roots.
pub struct Client(Arc<ClientConfig>);

enum Answer {
    Found(Box<dyn Read>),
    Moved(String),
}

/// Host with an optional port, host alone, and path.
fn split(url: &str) -> Option<(&str, &str, u16, &str)> {
    let rest = url.strip_prefix("https://")?;
    let (host, _) = rest.split_once('/')?;
    let path = rest.strip_prefix(host)?;
    let (name, port) = match host.split_once(':') {
        Some((name, port)) => (name, port.parse().ok()?),
        None => (host, 443),
    };
    // Anything else could smuggle headers into the request.
    url.bytes()
        .all(|b| b.is_ascii_graphic())
        .then_some((host, name, port, path))
}

impl Client {
    /// For public servers, checked like in a browser.
    pub fn internet() -> Result<Self> {
        Self::new(webpki_roots::TLS_SERVER_ROOTS.iter().cloned().collect())
    }

    pub fn new(roots: RootCertStore) -> Result<Self> {
        let config = ClientConfig::builder_with_provider(Arc::new(crypto::internet()))
            .with_protocol_versions(&[&rustls::version::TLS12])
            .map_err(bad)?
            .with_root_certificates(roots)
            .with_no_client_auth();
        Ok(Self(Arc::new(config)))
    }

    /// The content of a file. Follows redirects, but only to encrypted addresses.
    pub fn get(&self, url: &str) -> Result<Box<dyn Read>> {
        let mut url = url.to_owned();
        for _ in 0..5 {
            match self.request(&url, None)? {
                Answer::Found(content) => return Ok(content),
                Answer::Moved(next) => url = next,
            }
        }
        Err(bad("too many redirects"))
    }

    /// The answer to a question in JSON.
    pub fn post(&self, url: &str, json: &str) -> Result<Box<dyn Read>> {
        match self.request(url, Some(json))? {
            Answer::Found(content) => Ok(content),
            Answer::Moved(_) => Err(bad("the service has moved")),
        }
    }

    fn connect(name: &str, port: u16) -> Result<TcpStream> {
        let explain = |e: Error| Error::new(e.kind(), format!("{name}: {e}"));
        let mut result = Err(bad("no address"));
        for address in (name, port).to_socket_addrs().map_err(explain)? {
            result = TcpStream::connect_timeout(&address, PATIENCE);
            if result.is_ok() {
                break;
            }
        }
        let stream = result.map_err(explain)?;
        stream.set_read_timeout(Some(PATIENCE))?;
        stream.set_write_timeout(Some(PATIENCE))?;
        Ok(stream)
    }

    fn request(&self, url: &str, json: Option<&str>) -> Result<Answer> {
        let (host, name, port, path) = split(url).ok_or_else(|| bad("unusable address"))?;
        let server = ServerName::try_from(name.to_owned()).map_err(bad)?;
        let tls = ClientConnection::new(Arc::clone(&self.0), server).map_err(bad)?;
        let mut stream = StreamOwned::new(tls, Self::connect(name, port)?);
        let (method, kind) = json.map_or(("GET", String::new()), |json| {
            let length = json.len();
            let kind = "Content-Type: application/json\r\nContent-Length: ";
            ("POST", format!("{kind}{length}\r\n"))
        });
        let json = json.unwrap_or_default();
        write!(
            stream,
            "{method} {path} HTTP/1.1\r\nHost: {host}\r\nUser-Agent: {NAME}\r\n\
             Accept: */*\r\nConnection: close\r\n{kind}\r\n{json}"
        )?;
        let mut reader = BufReader::new(stream).take(HEADERS);
        let mut line = String::new();
        reader.read_line(&mut line)?;
        let status = line.split(' ').nth(1).unwrap_or_default().to_owned();
        let (mut length, mut location) = (None, None);
        loop {
            line.clear();
            reader.read_line(&mut line)?;
            if !line.ends_with('\n') {
                return Err(bad("incomplete answer"));
            }
            let Some((key, value)) = line.trim_end().split_once(':') else {
                break;
            };
            match key.to_ascii_lowercase().as_str() {
                "content-length" => length = value.trim().parse().ok(),
                "location" => location = Some(value.trim().to_owned()),
                _ => {}
            }
        }
        match (status.as_str(), location, length) {
            ("200", _, Some(length)) => {
                reader.set_limit(length);
                Ok(Answer::Found(Box::new(reader)))
            }
            ("301" | "302" | "303" | "307" | "308", Some(next), _) => Ok(Answer::Moved(next)),
            _ => Err(bad(format!("{name} answers {status}"))),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn takes_apart_addresses() {
        assert_eq!(
            split("https://a.example/b/c?d"),
            Some(("a.example", "a.example", 443, "/b/c?d"))
        );
        assert_eq!(
            split("https://localhost:81/"),
            Some(("localhost:81", "localhost", 81, "/"))
        );
        for wrong in [
            "http://a.example/",
            "https://a.example",
            "https://a.example/b c",
            "https://a.example/\r\nHost:",
            "https://a.example:x/",
            "/b",
        ] {
            assert_eq!(split(wrong), None, "{wrong}");
        }
    }
}
