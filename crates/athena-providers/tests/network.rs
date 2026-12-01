use athena_core::network::NetworkPolicy;
use athena_providers::network::{
    build_client_with_timeout, proxy_response_error, proxy_transport_error,
};
use base64::{engine::general_purpose::STANDARD, Engine as _};
use reqwest::{Client, StatusCode};
use rustls::{
    pki_types::{pem::PemObject, CertificateDer, PrivateKeyDer},
    ServerConfig, ServerConnection, StreamOwned,
};
use std::{
    fs,
    io::{self, BufRead, BufReader, Read, Write},
    net::{Shutdown, SocketAddr, TcpListener, TcpStream},
    path::PathBuf,
    sync::Arc,
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

const TIMEOUT: Duration = Duration::from_secs(3);

fn tcp_fixture<T: Send + 'static>(
    serve: impl FnOnce(TcpStream) -> T + Send + 'static,
) -> (SocketAddr, JoinHandle<T>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    listener.set_nonblocking(true).unwrap();
    let worker = thread::spawn(move || {
        let deadline = Instant::now() + TIMEOUT;
        let stream = loop {
            match listener.accept() {
                Ok((stream, _)) => break stream,
                Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                    assert!(Instant::now() < deadline, "fixture connection timed out");
                    thread::sleep(Duration::from_millis(5));
                }
                Err(error) => panic!("fixture accept failed: {error}"),
            }
        };
        stream.set_nonblocking(false).unwrap();
        stream.set_read_timeout(Some(TIMEOUT)).unwrap();
        stream.set_write_timeout(Some(TIMEOUT)).unwrap();
        serve(stream)
    });
    (address, worker)
}

fn read_headers(stream: &mut impl Read) -> io::Result<Vec<String>> {
    let mut reader = BufReader::new(stream);
    let mut lines = Vec::new();
    for _ in 0..32 {
        let mut line = String::new();
        if reader.read_line(&mut line)? == 0 {
            return Err(io::ErrorKind::UnexpectedEof.into());
        }
        if line == "\r\n" {
            return Ok(lines);
        }
        lines.push(line.trim_end().to_owned());
    }
    Err(io::ErrorKind::InvalidData.into())
}

fn fixture(response: impl Into<String>) -> (SocketAddr, JoinHandle<Vec<String>>) {
    let response = response.into();
    tcp_fixture(move |mut stream| {
        let lines = read_headers(&mut stream).unwrap();
        stream.write_all(response.as_bytes()).unwrap();
        lines
    })
}

fn client(address: SocketAddr) -> Client {
    client_with_ca(address, Vec::new())
}

fn client_with_ca(address: SocketAddr, extra_ca_cert_paths: Vec<PathBuf>) -> Client {
    let proxy = format!("http://relay-user:relay-pass@{address}");
    let policy = NetworkPolicy::new(Some(&proxy), Some(&proxy), None, extra_ca_cert_paths).unwrap();
    build_client_with_timeout(&policy, TIMEOUT).unwrap()
}

fn header_value<'a>(lines: &'a [String], name: &str) -> Option<&'a str> {
    lines.iter().find_map(|line| {
        let (field, value) = line.split_once(':')?;
        field.eq_ignore_ascii_case(name).then(|| value.trim())
    })
}

fn assert_proxy_basic(request: &[String]) {
    let expected = format!("Basic {}", STANDARD.encode("relay-user:relay-pass"));
    assert!(header_value(request, "Proxy-Authorization") == Some(&expected));
}

#[tokio::test]
async fn http_forward_proxy_uses_absolute_form_and_reports_unsupported_schemes() {
    for challenge in ["nTlM", "Negotiate"] {
        let (address, worker) = fixture(format!(
            "HTTP/1.1 407 Proxy Authentication Required\r\nProxy-Authenticate: Basic realm=\"fixture\"\r\nProxy-Authenticate: {challenge}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
        ));
        let mut http_target = reqwest::Url::parse("https://origin.invalid/test").unwrap();
        http_target
            .set_scheme("http")
            .expect("switch test fixture URL to plain HTTP for forward proxy wire test");
        let response = client(address)
            .get(http_target)
            .bearer_auth("fixture-origin-token")
            .send()
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::PROXY_AUTHENTICATION_REQUIRED);
        let error = proxy_response_error(&response).unwrap();
        assert_eq!(error.code, "proxy_auth_unsupported");
        assert_eq!(error.message, "Kerberos/SPNEGO and NTLM proxy authentication are unsupported in native Athena; use an explicit HTTP/HTTPS proxy with Basic auth or direct connectivity.");
        let request = worker.join().unwrap();
        assert_eq!(request[0], "GET http://origin.invalid/test HTTP/1.1");
        assert_proxy_basic(&request);
        assert_eq!(
            header_value(&request, "Authorization"),
            Some("Bearer fixture-origin-token")
        );
    }
}

#[tokio::test]
async fn https_connect_reports_auth_required_when_challenge_is_hidden() {
    for challenge in ["Basic realm=\"fixture\"", "Negotiate"] {
        let (address, worker) = fixture(format!(
            "HTTP/1.1 407 Proxy Authentication Required\r\nProxy-Authenticate: {challenge}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
        ));
        let error = client(address)
            .get("https://origin.invalid/test")
            .bearer_auth("fixture-origin-token")
            .send()
            .await
            .unwrap_err();
        assert_eq!(
            proxy_transport_error(&error).unwrap().code,
            "proxy_auth_required"
        );
        let request = worker.join().unwrap();
        assert_eq!(request[0], "CONNECT origin.invalid:443 HTTP/1.1");
        assert_proxy_basic(&request);
        assert!(header_value(&request, "Authorization").is_none());
    }
}

fn tls_origin() -> (SocketAddr, JoinHandle<io::Result<Vec<String>>>) {
    let cert =
        CertificateDer::from_pem_slice(include_bytes!("fixtures/network-origin-cert.pem")).unwrap();
    // The key and CA are generated for this local fixture and have no production use.
    let key = PrivateKeyDer::from_pem_slice(include_bytes!("fixtures/network-origin-test-key.pem"))
        .unwrap();
    let config = ServerConfig::builder()
        .with_no_client_auth()
        .with_single_cert(vec![cert], key)
        .unwrap();
    tcp_fixture(move |stream| {
        let conn = ServerConnection::new(Arc::new(config)).unwrap();
        let mut tls = StreamOwned::new(conn, stream);
        let request = read_headers(&mut tls)?;
        tls.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok")?;
        tls.conn.send_close_notify();
        tls.flush()?;
        Ok(request)
    })
}

fn tunnel(origin: SocketAddr) -> (SocketAddr, JoinHandle<Vec<String>>) {
    tcp_fixture(move |mut proxy| {
        let request = read_headers(&mut proxy).unwrap();
        let mut origin = TcpStream::connect_timeout(&origin, TIMEOUT).unwrap();
        origin.set_read_timeout(Some(TIMEOUT)).unwrap();
        origin.set_write_timeout(Some(TIMEOUT)).unwrap();
        proxy
            .write_all(b"HTTP/1.1 200 Connection Established\r\n\r\n")
            .unwrap();
        let mut from_client = proxy.try_clone().unwrap();
        let mut to_origin = origin.try_clone().unwrap();
        let inbound = thread::spawn(move || {
            let _ = io::copy(&mut from_client, &mut to_origin);
            let _ = to_origin.shutdown(Shutdown::Write);
        });
        let _ = io::copy(&mut origin, &mut proxy);
        let _ = proxy.shutdown(Shutdown::Write);
        inbound.join().unwrap();
        request
    })
}

#[tokio::test]
async fn connect_tunnel_keeps_credentials_separate_and_verifies_origin_tls() {
    let ca = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/network-ca.pem");
    for (host, trust_ca, succeeds) in [
        ("origin.invalid", true, true),
        ("origin.invalid", false, false),
        ("different.invalid", true, false),
    ] {
        let (origin_address, origin_worker) = tls_origin();
        let (proxy_address, proxy_worker) = tunnel(origin_address);
        let roots = if trust_ca { vec![ca.clone()] } else { vec![] };
        let response = client_with_ca(proxy_address, roots)
            .get(format!("https://{host}/test"))
            .bearer_auth("fixture-origin-token")
            .send()
            .await;
        let response = match response {
            Ok(response) => {
                let status = response.status();
                response.text().await.map(|body| (status, body))
            }
            Err(error) => Err(error),
        };
        let origin_result = origin_worker.join().unwrap();
        let request = proxy_worker.join().unwrap();
        assert_eq!(request[0], format!("CONNECT {host}:443 HTTP/1.1"));
        assert_proxy_basic(&request);
        assert!(header_value(&request, "Authorization").is_none());
        if succeeds {
            let request = origin_result.unwrap();
            let (status, body) = response.unwrap();
            assert_eq!(status, StatusCode::OK);
            assert_eq!(body, "ok");
            assert_eq!(request[0], "GET /test HTTP/1.1");
            assert_eq!(
                header_value(&request, "Authorization"),
                Some("Bearer fixture-origin-token")
            );
            assert!(header_value(&request, "Proxy-Authorization").is_none());
        } else {
            assert!(response.unwrap_err().is_connect());
            assert_eq!(
                origin_result.unwrap_err().kind(),
                io::ErrorKind::InvalidData
            );
        }
    }
}

#[tokio::test]
async fn loopback_connects_directly_and_never_gets_proxy_auth() {
    let (address, worker) = fixture("HTTP/1.1 200 OK\r\nContent-Length: 0\r\n\r\n");
    let unused_proxy = TcpListener::bind("127.0.0.1:0").unwrap();
    let response = client(unused_proxy.local_addr().unwrap())
        .get(format!("http://{address}/test"))
        .bearer_auth("fixture-origin-token")
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let request = worker.join().unwrap();
    assert_eq!(request[0], "GET /test HTTP/1.1");
    assert_eq!(
        header_value(&request, "Authorization"),
        Some("Bearer fixture-origin-token")
    );
    assert!(header_value(&request, "Proxy-Authorization").is_none());
}

#[test]
fn extra_ca_files_validate_pem_der_and_size() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("extra-ca");
    let pem = include_str!("fixtures/network-ca.pem");
    let der = STANDARD
        .decode(
            pem.lines()
                .filter(|line| !line.starts_with("-----"))
                .collect::<String>(),
        )
        .unwrap();
    for bytes in [pem.as_bytes(), der.as_slice()] {
        fs::write(&path, bytes).unwrap();
        let policy = NetworkPolicy::new(None, None, None, vec![path.clone()]).unwrap();
        assert!(build_client_with_timeout(&policy, TIMEOUT).is_ok());
    }
    for malformed in [
        b"not a certificate".as_slice(),
        b"-----BEGIN CERTIFICATE-----\naaaa\n-----END CERTIFICATE-----\n".as_slice(),
    ] {
        fs::write(&path, malformed).unwrap();
        let policy = NetworkPolicy::new(None, None, None, vec![path.clone()]).unwrap();
        assert_eq!(
            build_client_with_timeout(&policy, TIMEOUT)
                .unwrap_err()
                .code,
            "invalid_extra_ca"
        );
    }
    fs::File::options()
        .write(true)
        .open(&path)
        .unwrap()
        .set_len(4 * 1024 * 1024 + 1)
        .unwrap();
    for invalid in [path, dir.path().to_owned(), dir.path().join("missing")] {
        assert_eq!(
            NetworkPolicy::new(None, None, None, vec![invalid])
                .unwrap_err()
                .code,
            "invalid_extra_ca"
        );
    }
}
