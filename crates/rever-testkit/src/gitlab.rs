use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};

use rustls::pki_types::pem::PemObject;
use rustls::pki_types::{CertificateDer, PrivateKeyDer};
use rustls::{ServerConfig, ServerConnection, StreamOwned};

#[derive(Clone)]
pub struct Request {
    pub method: String,
    pub path: String,
    pub authorization: Option<String>,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}

pub struct Answer {
    // 0 closes the connection without a byte
    pub status: u16,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}

type Answerer = dyn Fn(&Request) -> Answer + Send + Sync;

pub struct FakeGitLab {
    pub url: String,
    requests: Arc<Mutex<Vec<Request>>>,
    stopped: Arc<AtomicBool>,
    listening: Mutex<Option<JoinHandle<()>>>,
}

impl FakeGitLab {
    pub fn start(answer: impl Fn(&Request) -> Answer + Send + Sync + 'static) -> FakeGitLab {
        FakeGitLab::start_on(0, false, answer)
    }

    pub fn start_on(
        port: u16,
        tls: bool,
        answer: impl Fn(&Request) -> Answer + Send + Sync + 'static,
    ) -> FakeGitLab {
        let listener = TcpListener::bind(("127.0.0.1", port)).expect("bind the fake GitLab");
        let port = listener.local_addr().expect("fake GitLab address").port();
        let scheme = if tls { "https" } else { "http" };
        let url = format!("{scheme}://127.0.0.1:{port}");
        let config = tls.then(tls_config);
        let answer: Arc<Answerer> = Arc::new(answer);
        let requests = Arc::new(Mutex::new(Vec::new()));
        let log = Arc::clone(&requests);
        let stopped = Arc::new(AtomicBool::new(false));
        let stop = Arc::clone(&stopped);
        let listening = thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                if stop.load(Ordering::SeqCst) {
                    break;
                }
                let (config, answer, log) = (config.clone(), Arc::clone(&answer), Arc::clone(&log));
                thread::spawn(move || serve(stream, config, &log, &*answer));
            }
        });
        FakeGitLab {
            url,
            requests,
            stopped,
            listening: Mutex::new(Some(listening)),
        }
    }

    // closes the port: a later connection is refused
    pub fn stop(&self) {
        self.stopped.store(true, Ordering::SeqCst);
        let (_, address) = self.url.split_once("://").expect("fake GitLab address");
        TcpStream::connect(address).expect("wake the fake GitLab");
        if let Some(listening) = self.listening.lock().expect("listener").take() {
            listening.join().expect("stop the fake GitLab");
        }
    }

    pub fn requests(&self) -> Vec<Request> {
        self.requests.lock().expect("request log").clone()
    }
}

pub fn good(request: &Request) -> Answer {
    let (status, body) = if request.path.ends_with("/personal_access_tokens/self") {
        (200, r#"{"scopes":["api"]}"#)
    } else if request.path.ends_with("/metadata") {
        (200, r#"{"version":"19.6.2-ee"}"#)
    } else {
        (404, "")
    };
    json(status, body)
}

pub(crate) fn json(status: u16, body: &str) -> Answer {
    Answer {
        status,
        headers: vec![("Content-Type".into(), "application/json".into())],
        body: body.into(),
    }
}

pub fn tls_ca() -> PathBuf {
    tls_dir().join("ca.pem")
}

fn tls_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("fixtures/tls")
}

fn tls_config() -> Arc<ServerConfig> {
    let chain = CertificateDer::pem_file_iter(tls_dir().join("server.pem"))
        .expect("server certificate")
        .collect::<Result<Vec<_>, _>>()
        .expect("server certificate");
    let key = PrivateKeyDer::from_pem_file(tls_dir().join("server.key")).expect("server key");
    let config = ServerConfig::builder()
        .with_no_client_auth()
        .with_single_cert(chain, key)
        .expect("server certificate and key");
    Arc::new(config)
}

fn serve(
    stream: TcpStream,
    config: Option<Arc<ServerConfig>>,
    log: &Mutex<Vec<Request>>,
    answer: &Answerer,
) {
    match config {
        None => respond(stream, log, answer),
        Some(config) => {
            let conn = ServerConnection::new(config).expect("TLS connection");
            respond(StreamOwned::new(conn, stream), log, answer);
        }
    }
}

fn respond(mut stream: impl Read + Write, log: &Mutex<Vec<Request>>, answer: &Answerer) {
    let Some(request) = read_request(&mut stream) else {
        return;
    };
    log.lock().expect("request log").push(request.clone());
    let reply = answer(&request);
    if reply.status == 0 {
        return;
    }
    let _ = stream.write_all(&render(&reply));
    let _ = stream.flush();
}

fn read_request(stream: impl Read) -> Option<Request> {
    let mut reader = BufReader::new(stream);
    let mut line = String::new();
    reader.read_line(&mut line).ok()?;
    let mut words = line.split_whitespace();
    let method = words.next()?.to_owned();
    let path = words.next()?.to_owned();
    let mut authorization = None;
    let mut headers = Vec::new();
    let mut length = 0;
    loop {
        line.clear();
        reader.read_line(&mut line).ok()?;
        let header = line.trim_end();
        if header.is_empty() {
            let mut body = vec![0; length];
            reader.read_exact(&mut body).ok()?;
            return Some(Request {
                method,
                path,
                authorization,
                headers,
                body,
            });
        }
        let Some((name, value)) = header.split_once(':') else {
            continue;
        };
        if name.eq_ignore_ascii_case("authorization") {
            authorization = Some(value.trim().to_owned());
        }
        if name.eq_ignore_ascii_case("content-length") {
            length = value.trim().parse().ok()?;
        }
        headers.push((name.to_ascii_lowercase(), value.trim().to_owned()));
    }
}

fn render(reply: &Answer) -> Vec<u8> {
    let headers: String = reply
        .headers
        .iter()
        .map(|(name, value)| format!("{name}: {value}\r\n"))
        .collect();
    let head = format!(
        "HTTP/1.1 {}\r\n{headers}Content-Length: {}\r\nConnection: close\r\n\r\n",
        reply.status,
        reply.body.len()
    );
    [head.as_bytes(), &reply.body].concat()
}
