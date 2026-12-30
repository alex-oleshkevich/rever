use std::path::Path;
use std::thread;

use rever_testkit::{Answer, FakeGitLab, Request, build_mr_origin, good};

fn main() {
    let mut args = std::env::args().skip(1);
    let port: u16 = args
        .next()
        .expect("usage: fake_gitlab <port> [tls] [dir]")
        .parse()
        .expect("port");
    let tls = args.next().as_deref() == Some("tls");
    let origin = args.next().map(|dir| build_mr_origin(Path::new(&dir)));
    let fixture = origin
        .as_ref()
        .map(|origin| (origin.answer("good"), origin.answer("many")));
    let server = FakeGitLab::start_on(port, tls, move |request| {
        let sent = request.authorization.as_deref();
        match &fixture {
            Some((_, many)) if sent == Some("Bearer many") => {
                if lists_all(&request.path) {
                    hundred()
                } else {
                    many(request)
                }
            }
            Some((good, _)) if sent != Some("Bearer slow") => good(request),
            _ => answer(request),
        }
    });
    if let Some(origin) = &origin {
        origin.set_origin(&format!("{}/acme/api.git", server.url));
    }
    println!("{}", server.url);
    loop {
        thread::park();
    }
}

fn lists_all(path: &str) -> bool {
    path.contains("/merge_requests?") && !path.contains("reviewer_id=") && !path.contains("scope=")
}

fn hundred() -> Answer {
    let list: Vec<String> = (1000..1100)
        .rev()
        .map(|iid| {
            format!(
                r#"{{"iid":{iid},"title":"Change number {iid}","state":"opened","author":{{"id":9,"username":"devbot","name":"devbot"}},"description":"","updated_at":"2026-01-06T00:00:00Z"}}"#
            )
        })
        .collect();
    Answer {
        status: 200,
        headers: vec![("Content-Type".into(), "application/json".into())],
        body: format!("[{}]", list.join(",")).into_bytes(),
    }
}

fn answer(request: &Request) -> Answer {
    match request.authorization.as_deref() {
        Some("Bearer good") => good(request),
        Some("Bearer slow") => loop {
            thread::park();
        },
        _ => Answer {
            status: 401,
            headers: Vec::new(),
            body: r#"{"message":"401 Unauthorized"}"#.into(),
        },
    }
}
