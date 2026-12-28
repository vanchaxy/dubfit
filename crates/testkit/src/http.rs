//! A small local HTTP/1.1 server for installer and chat-completions tests:
//! canned routes (or a sequence of answers per path), extra headers (a
//! redirect's `Location`), a wrong announced length (a cut connection),
//! slow chunks (cancel), hit counts, and the requests received (headers and
//! body). It binds 127.0.0.1 on a free port and stops when dropped.

use std::collections::HashMap;
use std::io::{BufRead, BufReader, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

#[derive(Clone, Default)]
pub struct Route {
    pub status: u16,
    pub body: Vec<u8>,
    /// Announce this length instead of the body's.
    pub announce: Option<usize>,
    /// Send the body in chunks of this size with this pause between them.
    pub slow: Option<(usize, Duration)>,
    /// Extra response headers.
    pub headers: Vec<(String, String)>,
}

/// One request the server received.
#[derive(Clone, Debug, Default)]
pub struct Request {
    pub method: String,
    /// Header lines as sent (`Name: value`).
    pub headers: Vec<String>,
    pub body: Vec<u8>,
}

impl Request {
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers.iter().find_map(|h| {
            let (k, v) = h.split_once(':')?;
            k.trim().eq_ignore_ascii_case(name).then(|| v.trim())
        })
    }

    pub fn body_text(&self) -> String {
        String::from_utf8_lossy(&self.body).into_owned()
    }
}

type Routes = Arc<Mutex<HashMap<String, Vec<Route>>>>;
type Requests = Arc<Mutex<HashMap<String, Vec<Request>>>>;

impl Route {
    /// A `status` answer with a JSON body.
    pub fn json(status: u16, body: &str) -> Route {
        Route {
            status,
            body: body.as_bytes().to_vec(),
            headers: vec![("Content-Type".into(), "application/json".into())],
            ..Default::default()
        }
    }
}

pub struct Server {
    pub port: u16,
    routes: Routes,
    requests: Requests,
    hits: Arc<Mutex<HashMap<String, u32>>>,
    stop: Arc<AtomicBool>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl Server {
    pub fn start() -> Server {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = l.local_addr().unwrap().port();
        let routes: Routes = Arc::default();
        let requests: Requests = Arc::default();
        let hits: Arc<Mutex<HashMap<String, u32>>> = Arc::default();
        let stop = Arc::new(AtomicBool::new(false));
        let (r, q, h, s) = (routes.clone(), requests.clone(), hits.clone(), stop.clone());
        let thread = std::thread::spawn(move || {
            for conn in l.incoming() {
                if s.load(Ordering::SeqCst) {
                    break;
                }
                let Ok(conn) = conn else { continue };
                let (r, q, h) = (r.clone(), q.clone(), h.clone());
                std::thread::spawn(move || serve(conn, &r, &q, &h));
            }
        });
        Server {
            port,
            routes,
            requests,
            hits,
            stop,
            thread: Some(thread),
        }
    }

    pub fn url(&self, path: &str) -> String {
        format!("http://127.0.0.1:{}{path}", self.port)
    }

    pub fn route(&self, path: &str, r: Route) {
        self.routes.lock().unwrap().insert(path.into(), vec![r]);
    }

    /// Answers `path` with these routes in turn; the last one repeats.
    pub fn route_seq(&self, path: &str, rs: Vec<Route>) {
        assert!(!rs.is_empty());
        self.routes.lock().unwrap().insert(path.into(), rs);
    }

    /// A `status` answer with a JSON body.
    pub fn json(&self, path: &str, status: u16, body: &str) {
        self.route(path, Route::json(status, body));
    }

    /// The requests received on `path`, oldest first.
    pub fn requests(&self, path: &str) -> Vec<Request> {
        self.requests
            .lock()
            .unwrap()
            .get(path)
            .cloned()
            .unwrap_or_default()
    }

    pub fn file(&self, path: &str, body: Vec<u8>) {
        self.route(
            path,
            Route {
                status: 200,
                body,
                ..Default::default()
            },
        );
    }

    /// A `301 Moved Permanently` to `location`.
    pub fn redirect(&self, path: &str, location: &str) {
        self.route(
            path,
            Route {
                status: 301,
                headers: vec![("Location".into(), location.into())],
                ..Default::default()
            },
        );
    }

    pub fn hits(&self, path: &str) -> u32 {
        self.hits.lock().unwrap().get(path).copied().unwrap_or(0)
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        let _ = TcpStream::connect(("127.0.0.1", self.port));
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

fn serve(
    mut conn: TcpStream,
    routes: &Mutex<HashMap<String, Vec<Route>>>,
    requests: &Mutex<HashMap<String, Vec<Request>>>,
    hits: &Mutex<HashMap<String, u32>>,
) {
    let mut rd = BufReader::new(conn.try_clone().unwrap());
    let mut line = String::new();
    if rd.read_line(&mut line).is_err() {
        return;
    }
    let method = line.split_whitespace().next().unwrap_or("GET").to_string();
    let path = line.split_whitespace().nth(1).unwrap_or("/").to_string();
    let mut req = Request {
        method,
        ..Default::default()
    };
    loop {
        let mut h = String::new();
        if rd.read_line(&mut h).is_err() || h.trim().is_empty() {
            break;
        }
        req.headers.push(h.trim_end().to_string());
    }
    let len: usize = req
        .header("content-length")
        .and_then(|v| v.parse().ok())
        .unwrap_or(0);
    if len > 0 {
        let mut body = vec![0u8; len];
        if std::io::Read::read_exact(&mut rd, &mut body).is_err() {
            return;
        }
        req.body = body;
    }
    requests
        .lock()
        .unwrap()
        .entry(path.clone())
        .or_default()
        .push(req);
    *hits.lock().unwrap().entry(path.clone()).or_default() += 1;
    let route = {
        let mut rs = routes.lock().unwrap();
        match rs.get_mut(&path) {
            Some(v) if v.len() > 1 => v.remove(0),
            Some(v) => v[0].clone(),
            None => Route {
                status: 404,
                body: b"not found".to_vec(),
                ..Default::default()
            },
        }
    };
    let len = route.announce.unwrap_or(route.body.len());
    let extra: String = route
        .headers
        .iter()
        .map(|(k, v)| format!("{k}: {v}\r\n"))
        .collect();
    let head = format!(
        "HTTP/1.1 {} X\r\nContent-Length: {len}\r\n{extra}Connection: close\r\n\r\n",
        route.status
    );
    if conn.write_all(head.as_bytes()).is_err() {
        return;
    }
    match route.slow {
        None => {
            let _ = conn.write_all(&route.body);
        }
        Some((chunk, pause)) => {
            for c in route.body.chunks(chunk) {
                if conn.write_all(c).is_err() {
                    return;
                }
                let _ = conn.flush();
                std::thread::sleep(pause);
            }
        }
    }
    let _ = conn.flush();
    let _ = conn.shutdown(std::net::Shutdown::Both);
}
