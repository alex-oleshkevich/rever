use std::thread;

use rever_testkit::{Answer, FakeGitLab, Request, good};

fn main() {
    let mut args = std::env::args().skip(1);
    let port: u16 = args
        .next()
        .expect("usage: fake_gitlab <port> [tls]")
        .parse()
        .expect("port");
    let tls = args.next().as_deref() == Some("tls");
    let server = FakeGitLab::start_on(port, tls, answer);
    println!("{}", server.url);
    loop {
        thread::park();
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
