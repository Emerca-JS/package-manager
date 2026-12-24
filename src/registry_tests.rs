use super::*;
use crate::registry::{MetadataProvider, RegistryClient, resolve_registry};
use serde_json::json;
use sha2::{Digest, Sha512};
use std::{
    fs,
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering::SeqCst},
    },
    time::{Duration, Instant},
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpListener,
    runtime::Runtime,
    time::sleep,
};
use tokio_rustls::{
    TlsAcceptor,
    rustls::{ServerConfig, pki_types::PrivatePkcs8KeyDer},
};

#[derive(Default)]
struct Counts {
    requests: AtomicUsize,
    connections: AtomicUsize,
    active: AtomicUsize,
    peak: AtomicUsize,
}

struct Reply {
    status: &'static str,
    body: Arc<[u8]>,
    delay: u64,
    extra: usize,
}
fn ok(body: impl Into<Arc<[u8]>>) -> Reply {
    Reply {
        status: "200 OK",
        body: body.into(),
        delay: 0,
        extra: 0,
    }
}
fn status(status: &'static str) -> Reply {
    Reply {
        status,
        ..ok("error".as_bytes())
    }
}

async fn server(
    handler: impl Fn(&str, usize) -> Reply + Send + Sync + 'static,
) -> (RegistryClient, Arc<Counts>) {
    let host = "registry.npmjs.org";
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let identity = rcgen::generate_simple_self_signed(vec![host.into()]).unwrap();
    let cert = identity.cert.der().clone();
    let key = PrivatePkcs8KeyDer::from(identity.key_pair.serialize_der());
    #[allow(
        deprecated,
        reason = "Match reqwest ring backend for disposable loopback certificates"
    )]
    let config = ServerConfig::builder_with_provider(Arc::new(
        tokio_rustls::rustls::crypto::ring::default_provider(),
    ))
    .with_safe_default_protocol_versions()
    .unwrap()
    .with_no_client_auth()
    .with_single_cert(vec![cert.clone()], key.into())
    .unwrap();
    let tls = TlsAcceptor::from(Arc::new(config));
    let http = registry::builder()
        .resolve(host, listener.local_addr().unwrap())
        .add_root_certificate(reqwest::Certificate::from_der(&cert).unwrap())
        .read_timeout(Duration::from_secs(2))
        .build()
        .unwrap();
    let counts = Arc::new(Counts::default());
    let stats = counts.clone();
    let handler = Arc::new(handler);
    tokio::spawn(async move {
        while let Ok((stream, _)) = listener.accept().await {
            let tls = tls.clone();
            let handler = handler.clone();
            let c = stats.clone();
            c.connections.fetch_add(1, SeqCst);
            tokio::spawn(async move {
                let Ok(mut stream) = tls.accept(stream).await else {
                    return;
                };
                loop {
                    let mut request = Vec::new();
                    while !request.ends_with(b"\r\n\r\n") {
                        let Ok(b) = stream.read_u8().await else {
                            return;
                        };
                        request.push(b);
                    }
                    let text = String::from_utf8(request).unwrap();
                    let path = text.split_whitespace().nth(1).unwrap();
                    let r = handler(path, c.requests.fetch_add(1, SeqCst));
                    c.peak.fetch_max(c.active.fetch_add(1, SeqCst) + 1, SeqCst);
                    if r.status.starts_with("206") {
                        let lower = text.to_ascii_lowercase();
                        assert!(lower.contains("range: bytes=3-\r\n"));
                        assert!(lower.contains("if-range: \"v1\"\r\n"));
                    }
                    let headers = format!(
                        "HTTP/1.1 {}\r\nContent-Length: {}\r\n\r\n",
                        r.status,
                        r.body.len() + r.extra
                    );
                    if stream.write_all(headers.as_bytes()).await.is_err()
                        || stream.flush().await.is_err()
                    {
                        return;
                    }
                    if r.delay != 0 {
                        sleep(Duration::from_millis(r.delay)).await
                    }
                    c.active.fetch_sub(1, SeqCst);
                    if stream.write_all(&r.body).await.is_err()
                        || stream.flush().await.is_err()
                        || r.extra != 0
                    {
                        return;
                    }
                }
            });
        }
    });
    (
        RegistryClient {
            http,
            flights: Default::default(),
            progress: Arc::new(|_| {}),
        },
        counts,
    )
}

fn record(name: &str, data: &[u8]) -> serde_json::Value {
    json!({"name":name,"version":"1.0.0","dist":{"tarball":format!("{ORIGIN}/{name}.tgz"),"integrity":format!("sha512-{}",STANDARD.encode(Sha512::digest(data)))}})
}
fn graph(data: &[&[u8]]) -> Graph {
    let mut root = json!({"dependencies":{}});
    let mut records = vec![];
    for (i, bytes) in data.iter().enumerate() {
        let n = format!("p{i}");
        root["dependencies"][&n] = json!("1");
        records.push(record(&n, bytes));
    }
    resolve(
        root.to_string().as_bytes(),
        json!(records).to_string().as_bytes(),
    )
    .unwrap()
}
#[test]
fn scoped_packument_redirect_retry_and_replay() {
    let rt = Runtime::new().unwrap();
    let (client, c) = rt.block_on(server(|path, i| {
        assert!(matches!(path, "/@org%2fp" | "/pack"));
        match i {
            0 => status("302 Found\r\nLocation: /pack"),
            1 => status("429 Busy\r\nRetry-After: 0"),
            _ => {
                let mut v = record("@org/p", b"tar");
                v["dist"]["shasum"] = json!("ignored");
                ok(
                    json!({"name":"@org/p","dist-tags":{"latest":"1.0.0"},"versions":{"1.0.0":v}})
                        .to_string()
                        .into_bytes(),
                )
            }
        }
    }));
    let root = br#"{"dependencies":{"@org/p":"1.0.0"}}"#;
    let g = resolve_registry(root, &client, &rt).unwrap();
    assert_eq!(g, replay(root, &g.bytes().unwrap()).unwrap());
    assert_eq!(c.requests.load(SeqCst), 3);
    assert!(resolve_registry(br#"{"dependencies":{"@org/p":"2"}}"#, &client, &rt).is_err());
}
#[test]
fn missing_or_malformed() {
    let rt = Runtime::new().unwrap();
    for response in [
        None,
        Some("{"),
        Some(r#"{"name":"a","name":"a"}"#),
        Some(r#"{"name":"b","versions":{}}"#),
    ] {
        let (client, _) = rt.block_on(server(move |_, _| {
            response.map_or_else(|| status("404 Missing"), |s| ok(s.as_bytes()))
        }));
        assert!(resolve_registry(br#"{"dependencies":{"a":"1"}}"#, &client, &rt).is_err());
    }
}
#[tokio::test]
async fn exact_metadata_and_shared_client() {
    let (client, c) = server(|path, _| match path {
        "/@scope%2fp/1.0.0" => ok(record("@scope/p", b"x").to_string().into_bytes()),
        "/p0.tgz" => Reply {
            delay: 30,
            ..ok(&b"x"[..])
        },
        _ => status("404 Missing"),
    })
    .await;
    assert!(client.exact("@scope/p", "1.0.0").await.unwrap().is_some());
    assert!(client.exact("@scope/p", "2.0.0").await.unwrap().is_none());
    let dir = tempfile::tempdir().unwrap();
    let g = graph(&[b"x"]);
    let run = || client.acquire(&g, dir.path().into(), 1, false);
    let (a, b) = tokio::join!(run(), run());
    a.unwrap();
    b.unwrap();
    assert_eq!(c.requests.load(SeqCst), 3);
}
#[tokio::test]
async fn http_policy() {
    for code in [
        "302 Found\r\nLocation: http://registry.npmjs.org/a",
        "302 Found\r\nLocation: https://example.com",
        "302 Found\r\nLocation: /x?secret",
        "403 Denied",
        "429 Busy\r\nRetry-After: 100",
        "200 OK\r\nContent-Encoding: gzip",
    ] {
        let (client, c) = server(move |_, _| status(code)).await;
        assert!(client.metadata("a").await.is_err());
        assert_eq!(c.requests.load(SeqCst), 1);
    }
    let (client, c) = server(|_, _| status("503 Busy")).await;
    assert!(client.metadata("a").await.is_err());
    assert_eq!(c.requests.load(SeqCst), 3);
    let (client, _) = server(|_, _| Reply {
        delay: 5000,
        ..ok(&b"x"[..])
    })
    .await;
    assert!(client.metadata("a").await.unwrap_err().chain().any(|e| {
        e.downcast_ref::<reqwest::Error>()
            .is_some_and(reqwest::Error::is_timeout)
    }));
}
#[tokio::test]
async fn concurrency_dedup_offline_and_quarantine() {
    let (client, c) = server(|path, _| Reply {
        delay: 50,
        ..ok(path.as_bytes().to_vec())
    })
    .await;
    let g = graph(&[b"/p0.tgz", b"/p1.tgz", b"/p0.tgz", b"/p3.tgz"]);
    let dir = tempfile::tempdir().unwrap();
    let run = |offline| client.acquire(&g, dir.path().into(), 2, offline);
    assert!(format!("{:#}", run(true).await.unwrap_err()).contains("offline cache miss"));
    run(false).await.unwrap();
    run(true).await.unwrap();
    run(false).await.unwrap();
    assert_eq!(c.requests.load(SeqCst), 3);
    assert_eq!(c.peak.load(SeqCst), 2);
    assert_eq!(c.connections.load(SeqCst), 2);
    let key = hex::encode(Sha512::digest(b"/p0.tgz"));
    let blob = dir.path().join("sha512").join(&key[..2]).join(&key[2..]);
    fs::write(&blob, b"changed").unwrap();
    assert!(format!("{:#}", run(true).await.unwrap_err()).contains("quarantined"));
    assert!(!blob.exists());
    run(false).await.unwrap();
    assert_eq!(fs::read(blob).unwrap(), b"/p0.tgz");
}
#[tokio::test]
async fn interrupted_mismatch_and_oversize() {
    for extra in [0, 10, store::MAX] {
        let (client, _) = server(move |_, _| Reply {
            extra,
            ..ok(&b"wrong"[..])
        })
        .await;
        let dir = tempfile::tempdir().unwrap();
        let g = graph(&[b"right"]);
        let run = |offline| client.acquire(&g, dir.path().into(), 1, offline);
        let error = run(false).await.unwrap_err();
        if extra == 0 {
            assert!(format!("{error:#}").contains("SHA-512 mismatch"))
        }
        assert!(run(true).await.is_err());
        assert_eq!(dir.path().join("sha512").read_dir().unwrap().count(), 0);
    }
}
#[tokio::test]
async fn cancellation_recovery_and_writers() {
    let (client, c) = server(|_, i| Reply {
        delay: if i == 0 { 5000 } else { 30 },
        ..ok(&b"data"[..])
    })
    .await;
    let dir = tempfile::tempdir().unwrap();
    let tmp = dir.path().join("tmp");
    fs::create_dir(&tmp).unwrap();
    fs::write(tmp.join("part-stale"), b"partial").unwrap();
    let g = graph(&[b"data"]);
    let run = |offline| client.acquire(&g, dir.path().into(), 1, offline);
    let staged = async {
        while !tmp
            .read_dir()
            .unwrap()
            .any(|e| e.unwrap().file_name() != "part-stale")
        {
            tokio::task::yield_now().await;
        }
    };
    tokio::select! {
        r=run(false)=>panic!("{r:?}"),
        result=tokio::time::timeout(Duration::from_secs(3),staged)=>result.unwrap(),
    }
    assert_eq!(c.requests.load(SeqCst), 1);
    assert!(!tmp.join("part-stale").exists());
    assert!(run(true).await.is_err());
    let independent = RegistryClient {
        flights: Default::default(),
        ..client.clone()
    };
    let (a, b) = tokio::join!(
        run(false),
        independent.acquire(&g, dir.path().into(), 1, false)
    );
    a.unwrap();
    b.unwrap();
    run(true).await.unwrap();
    assert_eq!(tmp.read_dir().unwrap().count(), 0);
}

#[test]
#[ignore = "explicit public npm smoke test"]
fn npm_smoke() {
    let rt = Runtime::new().unwrap();
    let client = RegistryClient::new(Arc::new(|_| {})).unwrap();
    assert!(
        rt.block_on(client.exact("lodash", "4.17.21"))
            .unwrap()
            .is_some()
    );
    let graph =
        resolve_registry(br#"{"dependencies":{"lodash":"4.17.21"}}"#, &client, &rt).unwrap();
    let dir = tempfile::tempdir().unwrap();
    for offline in [false, true] {
        rt.block_on(client.acquire(&graph, dir.path().into(), 2, offline))
            .unwrap();
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "local HTTPS release benchmark"]
async fn acquisition_bench() {
    let parts: Vec<Arc<[u8]>> = (0..8).map(|i| vec![i; 524288].into()).collect();
    let g = graph(&parts.iter().map(AsRef::as_ref).collect::<Vec<_>>());
    let repeated = graph(&[parts[0].as_ref(); 8]);
    let (client, counts) = server(move |path, _| {
        let i = path[2..3].parse::<usize>().unwrap();
        Reply {
            delay: 8,
            ..ok(parts[i].clone())
        }
    })
    .await;
    let seed = tempfile::tempdir().unwrap();
    client
        .acquire(&g, seed.path().into(), 4, false)
        .await
        .unwrap();
    let data = vec![27u8; 4194304];
    let mut samples = [const { Vec::new() }; 6];
    let mut rng = fastrand::Rng::with_seed(42);
    for block in 0..33 {
        let mut order = [0, 1, 2, 3, 4, 5];
        rng.shuffle(&mut order);
        for i in order {
            let dir = tempfile::tempdir().unwrap();
            let path = if i == 2 { seed.path() } else { dir.path() };
            let before = counts.requests.load(SeqCst);
            let start = Instant::now();
            match i {
                4 => {
                    std::hint::black_box(Sha512::digest(&data));
                }
                5 => {
                    use std::io::Write;
                    let mut file = tempfile::tempfile_in(path).unwrap();
                    for chunk in data.chunks(65536) {
                        file.write_all(chunk).unwrap();
                    }
                    file.sync_all().unwrap();
                }
                _ => client
                    .acquire(
                        if i == 3 { &repeated } else { &g },
                        path.into(),
                        if i == 0 { 1 } else { 4 },
                        i == 2,
                    )
                    .await
                    .unwrap(),
            }
            let us = start.elapsed().as_micros();
            assert_eq!(counts.requests.load(SeqCst) - before, [8, 8, 0, 1, 0, 0][i]);
            if block >= 3 {
                samples[i].push(us);
            }
        }
    }
    for (label, mut rows) in [
        "serial",
        "parallel",
        "offline",
        "duplicates",
        "sha512",
        "disk",
    ]
    .into_iter()
    .zip(samples)
    {
        println!("{label} us {rows:?}");
        rows.sort_unstable();
        println!(
            "{label} median={} p95={}",
            (rows[14] + rows[15]) / 2,
            rows[28]
        );
    }
    println!(
        "requests={} connections={}",
        counts.requests.load(SeqCst),
        counts.connections.load(SeqCst)
    );
}

#[tokio::test]
async fn resume_after_disconnect() {
    for (reply, count) in [
        (
            "206 Partial Content\r\nETag: \"v1\"\r\nContent-Range: bytes 3-5/6",
            2,
        ),
        (
            "206 Partial Content\r\nETag: \"v2\"\r\nContent-Range: bytes 3-5/6",
            3,
        ),
        (
            "206 Partial Content\r\nETag: \"v1\"\r\nContent-Range: bytes 2-4/6",
            3,
        ),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let g = graph(&[b"abcdef"]);
        let (client, _) = server(|_, _| Reply {
            status: "200 OK\r\nETag: \"v1\"",
            extra: 3,
            ..ok(&b"abc"[..])
        })
        .await;
        assert!(
            client
                .acquire(&g, dir.path().into(), 1, false)
                .await
                .is_err()
        );
        drop(client);
        let (next, c) = server(move |_, i| {
            if i == 0 {
                Reply {
                    status: reply,
                    ..ok(&b"def"[..])
                }
            } else {
                ok(&b"abcdef"[..])
            }
        })
        .await;
        next.acquire(&g, dir.path().into(), 1, false).await.unwrap();
        assert_eq!(c.requests.load(SeqCst), count - 1);
        next.acquire(&g, dir.path().into(), 1, true).await.unwrap();
    }
}
