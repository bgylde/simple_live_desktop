use super::*;
use rustls::{
    ServerConfig, ServerConnection, StreamOwned,
    pki_types::{CertificateDer, PrivatePkcs8KeyDer},
};
use std::process::Command;

// 仅测试进程内信任，DER 和临时私钥经匿名管道传递，不写入磁盘、证书库或日志。
const CERT: &str = r#"
using namespace System.Security.Cryptography
using namespace System.Security.Cryptography.X509Certificates
$ErrorActionPreference='Stop'
$key = [ECDsa]::Create([ECCurve+NamedCurves]::nistP256)
$req = [CertificateRequest]::new('CN=fixture.invalid',$key,[HashAlgorithmName]::SHA256)
$san = [SubjectAlternativeNameBuilder]::new()
$san.AddIpAddress([Net.IPAddress]::Parse($env:SIMPLE_LIVE_DESKTOP_TEST_IP))
$san.AddDnsName('live.fixture.invalid')
$san.AddDnsName('authorized.fixture.invalid')
$san.AddDnsName('edge.fixture.invalid')
$req.CertificateExtensions.Add($san.Build())
$cert = $req.CreateSelfSigned([DateTimeOffset]::UtcNow.AddMinutes(-2),[DateTimeOffset]::UtcNow.AddMinutes(10))
$pipe = [IO.BinaryWriter]::new([Console]::OpenStandardOutput())
$pipe.Write([int]$cert.RawData.Length)
$pipe.Write($cert.RawData)
$pipe.Write($key.ExportPkcs8PrivateKey())
$pipe.Dispose()
$cert.Dispose()
$key.Dispose()
"#;

fn local_cert(ip: &str) -> (reqwest::Certificate, Arc<ServerConfig>) {
    let output = Command::new("pwsh")
        .args(["-NoProfile", "-NonInteractive", "-Command", CERT])
        .env("SIMPLE_LIVE_DESKTOP_TEST_IP", ip)
        .output()
        .unwrap();
    assert!(output.status.success(), "pwsh 生成临时证书失败");
    let len = u32::from_le_bytes(output.stdout[..4].try_into().unwrap()) as usize;
    let (cert, key) = output.stdout[4..].split_at(len);
    let trusted = reqwest::Certificate::from_der(cert).unwrap();
    #[expect(
        deprecated,
        reason = "仅测试服务器，与 reqwest 0.12 的 ring 配置一致，不要求后量子 TLS"
    )]
    let provider = rustls::crypto::ring::default_provider();
    let config = ServerConfig::builder_with_provider(provider.into())
        .with_safe_default_protocol_versions()
        .unwrap()
        .with_no_client_auth()
        .with_single_cert(
            vec![CertificateDer::from(cert.to_vec())],
            PrivatePkcs8KeyDer::from(key.to_vec()).into(),
        )
        .unwrap();
    (trusted, Arc::new(config))
}

fn handshake(
    server: Arc<ServerConfig>,
    cert: Option<reqwest::Certificate>,
) -> Result<(), NetError> {
    let socket = listener();
    let source =
        LiveStream::parse(&format!("https://{}/tls.flv", socket.local_addr().unwrap())).unwrap();
    let task = thread::spawn(move || {
        let mut peer = StreamOwned::new(ServerConnection::new(server).unwrap(), accept(&socket));
        let accepted = headers(&mut peer).is_ok();
        if accepted {
            peer.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 3\r\n\r\nFLV")
                .unwrap();
            peer.flush().unwrap();
        }
        accepted
    });
    let result = if let Some(root) = cert {
        Stream::connect(
            &source,
            Arc::default(),
            Instant::now() + OPEN,
            Client::builder().add_root_certificate(root),
        )
    } else {
        Stream::open(&source, Arc::default())
    };
    assert_eq!(task.join().unwrap(), result.is_ok());
    let mut stream = result?;
    let mut buf = [0; 3];
    let mut len = 0;
    while len < buf.len() {
        let n = stream.read(&mut buf[len..])?;
        assert_ne!(n, 0);
        len += n;
    }
    assert_eq!(&buf, b"FLV");
    Ok(())
}

#[test]
#[ignore = "需 PowerShell 7，为三个仅在测试客户端中指向回环的 HTTPS 主机签发临时证书"]
fn site_redirect_chain_sends_only_allowed_headers_over_tls() {
    let (root, server) = local_cert("127.0.0.1");
    let socket = listener();
    let mut client = Client::builder().add_root_certificate(root);
    for host in [
        "live.fixture.invalid",
        "authorized.fixture.invalid",
        "edge.fixture.invalid",
    ] {
        client = client.resolve(host, socket.local_addr().unwrap());
    }
    let source = LiveStream::from_json(
        br#"{"url":"https://live.fixture.invalid/start.flv?source=fixture","headers":{
            "User-Agent":"App/1","Referer":"https://site.invalid/",
            "Cookie":"session=TEST_ONLY","Authorization":"Bearer TEST_ONLY"
        }}"#,
    )
    .unwrap()
    .with_site_redirects(&["authorized.fixture.invalid"])
    .unwrap();
    let task = thread::spawn(move || {
        for (i, next) in [
            "authorized.fixture.invalid",
            "edge.fixture.invalid",
            "live.fixture.invalid",
            "",
        ]
        .into_iter()
        .enumerate()
        {
            let mut peer = StreamOwned::new(
                ServerConnection::new(server.clone()).unwrap(),
                accept(&socket),
            );
            let req = headers(&mut peer).unwrap().to_ascii_lowercase();
            assert!(req.contains("user-agent: app/1"));
            assert!(req.contains("referer: https://site.invalid/"));
            assert_eq!(req.contains("cookie: session=test_only"), i < 2);
            assert_eq!(req.contains("authorization: bearer test_only"), i < 2);
            assert_eq!(req.contains("source=fixture"), i == 0);
            if next.is_empty() {
                peer.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 3\r\n\r\nFLV")
                    .unwrap();
            } else {
                write!(peer, "HTTP/1.1 302 Found\r\nLocation: https://{next}/live.flv\r\nContent-Length: 0\r\n\r\n").unwrap();
            }
            peer.flush().unwrap();
        }
    });
    let mut stream =
        Stream::connect(&source, Arc::default(), Instant::now() + OPEN, client).unwrap();
    let mut buf = [0; 3];
    assert_eq!(stream.read(&mut buf).unwrap(), 3);
    assert_eq!(&buf, b"FLV");
    task.join().unwrap();
}

#[test]
#[ignore = "需 PowerShell 7，为回环服务器签发临时证书"]
fn local_https_valid_untrusted_and_wrong_subject() {
    let (cert, server) = local_cert("127.0.0.1");
    handshake(server.clone(), Some(cert)).unwrap();
    let err = handshake(server, None).unwrap_err();
    assert_eq!(err.kind(), "tls");
    let (cert, server) = local_cert("127.0.0.2");
    let err = handshake(server, Some(cert)).unwrap_err();
    assert_eq!(err.kind(), "tls");
}

#[test]
#[ignore = "需 PowerShell 7 和 DevKit av.flv，全量对照经 TLS 传输的 FLV 数据"]
fn trusted_loopback_transfers_entire_fixture() {
    let fixture =
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/fixtures/av.flv");
    let (root, server) = local_cert("127.0.0.1");
    let socket = listener();
    let source = LiveStream::parse(&format!(
        "https://{}/live.flv",
        socket.local_addr().unwrap()
    ))
    .unwrap();
    let mut file = std::fs::File::open(&fixture).unwrap();
    let size = file.metadata().unwrap().len();
    let task = thread::spawn(move || {
        let mut peer = StreamOwned::new(ServerConnection::new(server).unwrap(), accept(&socket));
        assert!(headers(&mut peer).unwrap().starts_with("GET /live.flv "));
        write!(
            peer,
            "HTTP/1.1 200 OK\r\nContent-Type: video/x-flv\r\nContent-Length: {size}\r\n\r\n"
        )
        .unwrap();
        assert_eq!(std::io::copy(&mut file, &mut peer).unwrap(), size);
        peer.flush().unwrap();
    });
    let mut stream = Stream::connect(
        &source,
        Arc::default(),
        Instant::now() + OPEN,
        Client::builder().add_root_certificate(root),
    )
    .unwrap();
    let mut reference = std::io::BufReader::new(std::fs::File::open(fixture).unwrap());
    let mut expected = [0; 8192];
    let mut data = [0; 8192];
    let mut bytes = 0u64;
    loop {
        let n = stream.read(&mut data).unwrap();
        if n == 0 {
            break;
        }
        reference.read_exact(&mut expected[..n]).unwrap();
        assert!(data[..n] == expected[..n]);
        bytes += n as u64;
    }
    task.join().unwrap();
    assert_eq!(bytes, size);
    println!("trusted HTTPS FLV bytes={bytes}");
}
