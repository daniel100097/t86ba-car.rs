//! Updates from a local web server, which uses another TLS library than the
//! display and stands in for GitHub.
#![expect(deprecated, reason = "a second TLS library, only for tests")]
use car_projection::{https::Client, place, update};
use rustls::{
    RootCertStore, ServerConfig, ServerConnection, StreamOwned,
    pki_types::{CertificateDer, PrivateKeyDer, pem::PemObject},
};
use std::{
    fs,
    io::{BufRead, BufReader, Read, Write},
    net::TcpListener,
    path::PathBuf,
    process::Command,
    sync::Arc,
    thread,
};
use update::{Source, Version};

/// Private key and certificate of the server, then the root.
const EC: &[u8] = include_bytes!("data/server-ec.pem");
const RSA: &[u8] = include_bytes!("data/server-rsa.pem");

/// Path, status with headers, and content.
type Answers = Vec<(&'static str, String, Vec<u8>)>;

fn root(pem: &[u8]) -> RootCertStore {
    let mut roots = RootCertStore::empty();
    let last = CertificateDer::pem_slice_iter(pem).last();
    roots.add(last.unwrap().unwrap()).unwrap();
    roots
}

/// Serves these paths until the test ends. HOST in a header is this server.
fn serve(pem: &'static [u8], answers: Answers) -> Source {
    let mut chain: Vec<_> = CertificateDer::pem_slice_iter(pem)
        .map(Result::unwrap)
        .collect();
    chain.truncate(1);
    let mut provider = rustls::crypto::ring::default_provider();
    if pem == EC {
        // BeaconDB insists on this curve.
        provider.kx_groups = vec![rustls::crypto::ring::kx_group::SECP384R1];
    }
    let config = ServerConfig::builder_with_provider(Arc::new(provider))
        .with_safe_default_protocol_versions()
        .unwrap()
        .with_no_client_auth()
        .with_single_cert(chain, PrivateKeyDer::from_pem_slice(pem).unwrap());
    let config = Arc::new(config.unwrap());
    let listener = TcpListener::bind("localhost:0").unwrap();
    let host = format!("localhost:{}", listener.local_addr().unwrap().port());
    let releases = format!("https://{host}/releases");
    thread::spawn(move || {
        for stream in listener.incoming() {
            let tls = ServerConnection::new(Arc::clone(&config)).unwrap();
            let mut stream = BufReader::new(StreamOwned::new(tls, stream.unwrap()));
            let mut request = String::new();
            // Refused certificates end here.
            if stream.read_line(&mut request).is_err() {
                continue;
            }
            let (mut line, mut length) = (String::new(), 0);
            while stream.read_line(&mut line).is_ok_and(|n| n > 2) {
                if let Some(value) = line.strip_prefix("Content-Length: ") {
                    length = value.trim().parse().unwrap();
                }
                line.clear();
            }
            let mut body = vec![0; length];
            stream.read_exact(&mut body).unwrap();
            // A question counts as part of the path.
            let path = request.split(' ').nth(1).unwrap_or_default();
            let path = path.to_owned() + str::from_utf8(&body).unwrap();
            let found = answers.iter().find(|(p, ..)| *p == path);
            let missing = ("", "404 Not Found\r\n".into(), Vec::new());
            let (_, head, body) = found.unwrap_or(&missing);
            let head = head.replace("HOST", &host);
            let stream = stream.get_mut();
            write!(
                stream,
                "HTTP/1.1 {head}Content-Length: {}\r\n\r\n",
                body.len()
            )
            .and_then(|()| stream.write_all(body))
            .and_then(|()| {
                stream.conn.send_close_notify();
                stream.flush()
            })
            .unwrap_or_default();
        }
    });
    Source {
        client: Client::new(root(pem)).unwrap(),
        releases,
    }
}

fn image() -> Vec<u8> {
    (0..200_000_u32)
        .flat_map(|n| (n * 7).to_le_bytes())
        .collect()
}

fn description() -> String {
    format!("t86ba 0.7 {}\n", image().len())
}

const LATEST: &str = "/releases/latest/download/update.txt";
const FILE: &str = "/releases/download/v0.7/update.txt";
const IMAGE: &str = "/releases/download/v0.7/system.img";

/// Redirects like GitHub does.
fn release(text: String, image: Vec<u8>) -> Answers {
    let to = |path| format!("302 Found\r\nLocation: https://HOST{path}\r\n");
    vec![
        (LATEST, to(FILE), Vec::new()),
        (FILE, "200 OK\r\n".into(), text.into()),
        (IMAGE, to("/elsewhere?a=b%2F"), Vec::new()),
        ("/elsewhere?a=b%2F", "200 OK\r\n".into(), image),
    ]
}

#[test]
fn fetches_a_release() {
    for pem in [EC, RSA] {
        let source = serve(pem, release(description(), image()));
        let latest = source.latest().unwrap();
        assert_eq!(latest.version, Version(0, 7));
        let mut arrived = 0;
        let found = source.image(&latest, |n| {
            assert!(n > arrived);
            arrived = n;
        });
        assert!(found.unwrap() == image());
        assert_eq!(arrived, 800_000);
    }
}

#[test]
fn refuses_descriptions_that_make_no_sense() {
    let texts = [
        (description().replace("t86ba", "other"), "another display"),
        (description().replace("0.7", "7"), "invalid"),
        ("t86ba 0.7".into(), "invalid"),
        (String::new(), "invalid"),
    ];
    for (text, expected) in texts {
        let source = serve(EC, release(text, image()));
        let e = source.latest().unwrap_err().to_string();
        assert!(e.contains(expected), "{expected}: {e}");
    }
}

#[test]
fn refuses_images_of_another_length() {
    let mut long = image();
    long.push(0);
    let short = image()[..799_999].to_vec();
    for image in [long, short, Vec::new()] {
        let source = serve(EC, release(description(), image));
        let latest = source.latest().unwrap();
        let e = source.image(&latest, |_| ()).unwrap_err().to_string();
        assert!(e.contains("not complete"), "{e}");
    }
}

#[test]
fn trusts_only_its_roots_and_encrypted_addresses() {
    let mut source = serve(EC, release(description(), image()));
    source.client = Client::new(root(RSA)).unwrap();
    let e = source.latest().unwrap_err().to_string();
    assert!(e.contains("certificate"), "{e}");
    let answers = [
        ("302 Found\r\nLocation: http://HOST/\r\n", "unusable"),
        ("302 Found\r\nLocation: https://HOST/loop\r\n", "too many"),
        ("302 Found\r\n", "answers 302"),
        ("404 Not Found\r\n", "answers 404"),
    ];
    for (head, expected) in answers {
        let looping = "302 Found\r\nLocation: https://HOST/loop\r\n".into();
        let source = serve(
            EC,
            vec![
                (LATEST, head.into(), Vec::new()),
                ("/loop", looping, Vec::new()),
            ],
        );
        let e = source.latest().unwrap_err().to_string();
        assert!(e.contains(expected), "{expected}: {e}");
    }
}

#[test]
fn hands_the_image_over_and_reports_progress() {
    let copy = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("written.img");
    let run = |script: &str| {
        let mut program = Command::new("sh");
        program.args(["-c", script, "sh"]).arg(&copy);
        let mut blocks = 0;
        update::write(&image(), program, |n| blocks = n).map(|()| blocks)
    };
    assert_eq!(run("cat > \"$1\"; printf ... >&2").unwrap(), 3);
    assert!(fs::read(&copy).unwrap() == image());
    // Fails without reading the image.
    let e = run("echo cannot open flash >&2; exit 1").unwrap_err();
    assert_eq!(e.to_string(), "cannot open flash");
}

#[test]
fn asks_where_the_nearby_networks_are() {
    const SCAN: &str = "bssid / frequency / signal level / flags / ssid\n\
        02:00:00:00:00:01\t5180\t-48\t[WPA2-PSK-CCMP][ESS]\tHome \"1\"\n\
        02:00:00:00:00:02\t2412\t-71\t[ESS]\t\n\
        02:00:00:00:00:03\t2437\t-60\t[ESS]\tPrivate_nomap\n\
        02:00:00:00:00\"}\t2437\t-60\t[ESS]\tBroken\n";
    const KNOWN: &str = "/where{\"wifiAccessPoints\":[\
        {\"macAddress\":\"02:00:00:00:00:01\",\"signalStrength\":-48},\
        {\"macAddress\":\"02:00:00:00:00:02\",\"signalStrength\":-71}]}";
    const UNKNOWN: &str = "/where{\"wifiAccessPoints\":[]}";
    let ok = || "200 OK\r\n".to_owned();
    let near = br#"{"accuracy":30,"location":{"lat":-33.86,"lng":151.2}}"#;
    let source = serve(
        EC,
        vec![
            (KNOWN, ok(), near.to_vec()),
            (
                UNKNOWN,
                ok(),
                br#"{"location":{"lat":91.0,"lng":0}}"#.to_vec(),
            ),
        ],
    );
    let service = source.releases.replace("/releases", "/where");
    let found = place::locate(&source.client, &service, SCAN).unwrap();
    assert_eq!(found, (-33.86, 151.2));
    for (service, networks) in [(&*service, ""), (&source.releases, SCAN)] {
        assert!(place::locate(&source.client, service, networks).is_err());
    }
}
