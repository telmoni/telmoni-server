//! A provider on this machine for the provider crates' tests: an HTTP/1.1
//! server on 127.0.0.1 that answers each request from a closure and keeps
//! every request it answers. Tests only, never a dev or deployed transport.

use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
    time::Duration,
};

use serde_json::Value;
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream},
    sync::Notify,
};

/// One request as it arrived.
#[derive(Debug, Clone)]
pub struct Request {
    pub method: String,
    /// The path and query, as sent.
    pub path: String,
    /// Names in lower case.
    pub headers: Vec<(String, String)>,
    pub body: String,
}

impl Request {
    /// The path without its query.
    #[must_use]
    pub fn route(&self) -> &str {
        self.path
            .split_once('?')
            .map_or(self.path.as_str(), |(route, _)| route)
    }

    /// The query's pairs, decoded.
    #[must_use]
    pub fn query(&self) -> Vec<(String, String)> {
        self.path
            .split_once('?')
            .map_or_default(|(_, query)| decode(query).collect())
    }

    #[must_use]
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(key, _)| key.eq_ignore_ascii_case(name))
            .map(|(_, value)| value.as_str())
    }

    /// The body as a form, decoded.
    #[must_use]
    pub fn form(&self) -> HashMap<String, String> {
        decode(&self.body).collect()
    }

    /// The body as JSON; `Null` when it is not JSON.
    #[must_use]
    pub fn json(&self) -> Value {
        serde_json::from_str(&self.body).unwrap_or(Value::Null)
    }
}

fn decode(pairs: &str) -> impl Iterator<Item = (String, String)> {
    form_urlencoded::parse(pairs.as_bytes()).into_owned()
}

/// When a reply goes out.
#[derive(Debug, Clone, Default)]
pub enum Hold {
    #[default]
    Ready,
    Delay(Duration),
    /// Once the request is kept, `arrived` is told, and the reply waits for
    /// `release`: a race staged a step at a time.
    Until {
        arrived: Arc<Notify>,
        release: Arc<Notify>,
    },
}

impl Hold {
    /// [`Hold::Until`], with the two signals its test keeps: one told when
    /// the request is kept, one that releases its reply.
    #[must_use]
    pub fn until() -> (Self, Arc<Notify>, Arc<Notify>) {
        let (arrived, release) = (Arc::new(Notify::new()), Arc::new(Notify::new()));
        let hold = Self::Until {
            arrived: arrived.clone(),
            release: release.clone(),
        };
        (hold, arrived, release)
    }
}

/// An answer, JSON unless its content type is overridden.
#[derive(Debug, Clone)]
pub struct Reply {
    status: u16,
    body: String,
    headers: Vec<(String, String)>,
    hold: Hold,
}

impl Reply {
    #[must_use]
    pub fn json(status: u16, body: &Value) -> Self {
        Self::raw(status, body.to_string())
    }

    /// A body as given, JSON or not.
    #[must_use]
    pub fn raw(status: u16, body: impl Into<String>) -> Self {
        Self {
            status,
            body: body.into(),
            headers: vec![("content-type".into(), "application/json".into())],
            hold: Hold::Ready,
        }
    }

    #[must_use]
    pub fn header(mut self, name: &str, value: &str) -> Self {
        self.headers
            .retain(|(key, _)| !key.eq_ignore_ascii_case(name));
        self.headers.push((name.to_owned(), value.to_owned()));
        self
    }

    #[must_use]
    pub fn hold(mut self, hold: Hold) -> Self {
        self.hold = hold;
        self
    }
}

/// The server: where it listens, and what it was asked.
pub struct Fake {
    /// `http://127.0.0.1:<port>`.
    pub base: String,
    /// Every request answered or being answered, oldest first.
    pub seen: Arc<Mutex<Vec<Request>>>,
}

impl Fake {
    /// Answer with `answer` until the test's runtime ends. A request cut off
    /// early ends its connection, unanswered and unkept.
    ///
    /// # Panics
    /// When no loopback port can be bound.
    pub async fn start(answer: impl Fn(&Request) -> Reply + Send + Sync + 'static) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0")
            .await
            .expect("a loopback port");
        let base = format!("http://{}", listener.local_addr().expect("its address"));
        let seen = Arc::new(Mutex::new(Vec::new()));
        let (answer, kept) = (Arc::new(answer), seen.clone());
        tokio::spawn(async move {
            while let Ok((socket, _)) = listener.accept().await {
                tokio::spawn(serve(socket, answer.clone(), kept.clone()));
            }
        });
        Self { base, seen }
    }

    /// The one request it was asked.
    ///
    /// # Panics
    /// Unless there was exactly one.
    pub fn only(&self) -> Request {
        let seen = self.seen.lock().expect("the log");
        assert_eq!(seen.len(), 1, "one request, not {}", seen.len());
        seen[0].clone()
    }
}

async fn serve(
    mut socket: TcpStream,
    answer: Arc<impl Fn(&Request) -> Reply>,
    seen: Arc<Mutex<Vec<Request>>>,
) {
    let Some(request) = read(&mut socket).await else {
        return;
    };
    // The answer is taken before the hold, so a held reply keeps the state it saw.
    let reply = answer(&request);
    seen.lock().expect("the log").push(request);
    match reply.hold {
        Hold::Ready => {}
        Hold::Delay(delay) => tokio::time::sleep(delay).await,
        Hold::Until { arrived, release } => {
            arrived.notify_one();
            release.notified().await;
        }
    }
    let headers: String = reply
        .headers
        .iter()
        .map(|(name, value)| format!("{name}: {value}\r\n"))
        .collect();
    let head = format!(
        "HTTP/1.1 {} X\r\ncontent-length: {}\r\n{headers}connection: close\r\n\r\n",
        reply.status,
        reply.body.len()
    );
    let _ = socket.write_all(head.as_bytes()).await;
    let _ = socket.write_all(reply.body.as_bytes()).await;
}

/// A whole request: its head, then as much body as `content-length` says.
/// `None` when the connection ends first.
async fn read(socket: &mut TcpStream) -> Option<Request> {
    let mut buf = Vec::new();
    let mut chunk = [0u8; 4096];
    let end = loop {
        if let Some(end) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
            break end;
        }
        let n = socket.read(&mut chunk).await.ok()?;
        if n == 0 {
            return None;
        }
        buf.extend_from_slice(&chunk[..n]);
    };
    let head = String::from_utf8_lossy(&buf[..end]).into_owned();
    let mut lines = head.lines();
    let mut first = lines.next()?.split(' ');
    let (method, path) = (first.next()?.to_owned(), first.next()?.to_owned());
    let headers: Vec<(String, String)> = lines
        .filter_map(|line| line.split_once(':'))
        .map(|(name, value)| (name.trim().to_ascii_lowercase(), value.trim().to_owned()))
        .collect();
    let length = headers
        .iter()
        .find(|(name, _)| name == "content-length")
        .and_then(|(_, value)| value.parse::<usize>().ok())
        .unwrap_or(0);
    let mut body = buf.split_off(end + 4);
    while body.len() < length {
        let n = socket.read(&mut chunk).await.ok()?;
        if n == 0 {
            return None;
        }
        body.extend_from_slice(&chunk[..n]);
    }
    Some(Request {
        method,
        path,
        headers,
        body: String::from_utf8_lossy(&body).into_owned(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A request cut off early ends its connection unkept, never hangs it.
    #[tokio::test]
    async fn a_cut_off_request_ends_its_connection() {
        let fake = Fake::start(|_| Reply::raw(200, "{}")).await;
        for cut in [
            &b"POST /x HTTP/1.1\r\ncontent-le"[..],
            &b"POST /x HTTP/1.1\r\ncontent-length: 10\r\n\r\nab"[..],
        ] {
            let mut socket = TcpStream::connect(fake.base.trim_start_matches("http://"))
                .await
                .unwrap();
            socket.write_all(cut).await.unwrap();
            socket.shutdown().await.unwrap();
            let mut rest = Vec::new();
            tokio::time::timeout(Duration::from_secs(2), socket.read_to_end(&mut rest))
                .await
                .expect("the fake ended the connection instead of waiting forever")
                .unwrap();
            assert!(rest.is_empty(), "unanswered");
        }
        assert!(fake.seen.lock().unwrap().is_empty(), "unkept");
    }

    /// The request is kept as sent, and the reply goes out as built.
    #[tokio::test]
    async fn requests_are_kept_and_replies_built() {
        let fake = Fake::start(|request| {
            Reply::raw(201, request.route().to_owned()).header("location", "/elsewhere")
        })
        .await;
        let mut socket = TcpStream::connect(fake.base.trim_start_matches("http://"))
            .await
            .unwrap();
        socket
            .write_all(b"POST /v1/x?expand%5B%5D=a&b=c+d HTTP/1.1\r\nContent-Type: application/x-www-form-urlencoded\r\nContent-Length: 13\r\n\r\nk=v%26w&n=%31")
            .await
            .unwrap();
        let mut reply = String::new();
        socket.read_to_string(&mut reply).await.unwrap();
        assert!(reply.starts_with("HTTP/1.1 201 "), "{reply}");
        assert!(reply.contains("\r\nlocation: /elsewhere\r\n"), "{reply}");
        assert!(reply.ends_with("\r\n\r\n/v1/x"), "{reply}");
        let seen = fake.only();
        assert_eq!(
            (seen.method.as_str(), seen.path.as_str()),
            ("POST", "/v1/x?expand%5B%5D=a&b=c+d")
        );
        assert_eq!(
            seen.query(),
            vec![
                ("expand[]".to_owned(), "a".to_owned()),
                ("b".to_owned(), "c d".to_owned())
            ]
        );
        assert_eq!(
            seen.header("content-type"),
            Some("application/x-www-form-urlencoded")
        );
        assert_eq!(seen.form()["k"], "v&w");
        assert_eq!(seen.form()["n"], "1");
        assert_eq!(seen.json(), Value::Null);
    }
}
