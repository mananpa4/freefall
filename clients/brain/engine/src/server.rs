//! The WebSocket server: `ws://127.0.0.1:<port>/v1/session`, loopback only.
//! Port of `freefall/server/__init__.py` without its MCP control channel.

use std::net::{Ipv4Addr, SocketAddr, TcpListener, TcpStream};
use std::sync::Arc;
use std::sync::mpsc::{Receiver, channel};
use std::time::{Duration, Instant};

use freefall_protocol::SESSION_PATH;
use tungstenite::handshake::server::{ErrorResponse, Request, Response};
use tungstenite::http::StatusCode;
use tungstenite::protocol::frame::coding::CloseCode;
use tungstenite::protocol::{CloseFrame, WebSocketConfig};
use tungstenite::{Error, Message, WebSocket, accept_hdr_with_config};

use crate::config::Config;
use crate::session::{Host, Session};

const MAX_MESSAGE: usize = 8 << 20;
const HELLO: Duration = Duration::from_secs(10);
/// The socket has one owner, which reads at most this long before it looks
/// for something to send.
const TICK: Duration = Duration::from_millis(4);

pub struct Server {
    listener: TcpListener,
    cfg: Config,
    host: Host,
    owner_token: Option<String>,
}

/// The token of the app that starts this brain. Out of the environment at
/// once, so nothing this process starts inherits it.
pub fn take_owner_token() -> Option<String> {
    let name = "FREEFALL_OWNER_TOKEN";
    let token = std::env::var(name).ok();
    // SAFETY: called first in `main`, before any other thread exists.
    unsafe { std::env::remove_var(name) };
    token.filter(|t| t.len() >= 32)
}

impl Server {
    pub fn bind(port: u16, cfg: Config, host: Host, owner_token: Option<String>) -> Result<Server, String> {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, port)).map_err(|e| match e.kind() {
            std::io::ErrorKind::AddrInUse => {
                format!("port {port} is already in use: another Freefall brain may be running. Stop it, or use --port")
            }
            _ => format!("cannot listen on port {port}: {e}"),
        })?;
        Ok(Server {
            listener,
            cfg,
            host,
            owner_token,
        })
    }

    pub fn addr(&self) -> SocketAddr {
        self.listener.local_addr().expect("a bound socket has an address")
    }

    /// Serve until the process ends: one thread per client.
    pub fn run(self) {
        let me = Arc::new(self);
        for stream in me.listener.incoming() {
            match stream {
                Ok(stream) => {
                    let me = me.clone();
                    std::thread::spawn(move || me.client(stream));
                }
                Err(_) => std::thread::sleep(Duration::from_millis(50)),
            }
        }
    }

    fn client(&self, stream: TcpStream) {
        let _ = stream.set_nodelay(true);
        let _ = stream.set_read_timeout(Some(HELLO));
        let _ = stream.set_write_timeout(Some(HELLO));
        let mut path_ok = false;
        // Any web page can open a WebSocket to this port. Only a browser sends
        // an Origin, and no Freefall client is one.
        #[allow(clippy::result_large_err)] // tungstenite's own signature
        let check = |req: &Request, res: Response| -> Result<Response, ErrorResponse> {
            path_ok = req.uri().path() == SESSION_PATH;
            if req.headers().contains_key("origin") {
                let mut no = ErrorResponse::new(Some("no browser origins".into()));
                *no.status_mut() = StatusCode::FORBIDDEN;
                return Err(no);
            }
            Ok(res)
        };
        let limits = WebSocketConfig::default()
            .max_message_size(Some(MAX_MESSAGE))
            .max_frame_size(Some(MAX_MESSAGE));
        let Ok(mut ws) = accept_hdr_with_config(stream, check, Some(limits)) else {
            return; // a port check, or a browser
        };
        if !path_ok {
            return refuse(&mut ws, "expected /v1/session");
        }
        let (tx, rx) = channel();
        let out = Box::new(move |text| {
            let _ = tx.send(text);
        });
        let session = Session::new(self.cfg.clone(), self.host.clone(), out);
        let hello = match ws.read() {
            Ok(Message::Text(t)) => session.create(&t, self.owner_token.as_deref()),
            _ => Err("no session.create".into()),
        };
        match hello {
            Ok(()) => talk(&mut ws, &session, &rx),
            Err(_) => refuse(&mut ws, "invalid session.create or missing consent"),
        }
        session.close();
    }
}

fn refuse(ws: &mut WebSocket<TcpStream>, why: &str) {
    let _ = ws.close(Some(CloseFrame {
        code: CloseCode::Policy,
        reason: why.to_string().into(),
    }));
    // Let the close frame arrive before the socket goes.
    let end = Instant::now() + Duration::from_secs(1);
    let _ = ws.get_ref().set_read_timeout(Some(Duration::from_millis(100)));
    while Instant::now() < end && !matches!(ws.read(), Err(Error::ConnectionClosed | Error::AlreadyClosed)) {}
}

fn talk(ws: &mut WebSocket<TcpStream>, session: &Arc<Session>, rx: &Receiver<String>) {
    let _ = ws.get_ref().set_read_timeout(Some(TICK));
    loop {
        for text in rx.try_iter() {
            if ws.send(Message::text(text)).is_err() {
                return;
            }
        }
        let r = match ws.read() {
            Ok(Message::Text(t)) => session.receive(&t),
            Ok(Message::Binary(b)) => session.media(&b),
            Ok(Message::Close(_)) => return,
            Ok(_) => Ok(()),
            Err(Error::Io(e))
                if matches!(
                    e.kind(),
                    std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut | std::io::ErrorKind::Interrupted
                ) =>
            {
                Ok(())
            }
            Err(_) => return,
        };
        if let Err(f) = r {
            session.fault(&f);
        }
    }
}
