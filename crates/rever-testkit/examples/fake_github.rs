use std::path::Path;
use std::thread;

use rever_testkit::{Answer, FakeGitLab, Request, build_mr_origin, good_github};

fn main() {
    let mut args = std::env::args().skip(1);
    let port: u16 = args
        .next()
        .expect("usage: fake_github <port> [tls] [dir]")
        .parse()
        .expect("port");
    let tls = args.next().as_deref() == Some("tls");
    let origin = args.next().map(|dir| build_mr_origin(Path::new(&dir)));
    let fixture = origin.as_ref().map(|origin| origin.github_answer("good"));
    let server = FakeGitLab::start_on(port, tls, move |request| {
        let sent = request.authorization.as_deref();
        match &fixture {
            Some(good) if sent != Some("Bearer slow") => good(request),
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

fn answer(request: &Request) -> Answer {
    match request.authorization.as_deref() {
        Some("Bearer good") => good_github(request),
        Some("Bearer slow") => loop {
            thread::park();
        },
        _ => Answer {
            status: 401,
            headers: Vec::new(),
            body: r#"{"message":"Bad credentials"}"#.into(),
        },
    }
}
