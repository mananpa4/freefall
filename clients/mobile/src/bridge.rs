//! The queue to the app, and the answers the app owes.

use std::collections::{HashMap, VecDeque};
use std::io::{self, Read};
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use freefall_brain::http::{Http, Request, Response};
use serde_json::{Map, Value, json};

#[derive(Default)]
pub struct Bridge {
    queue: Mutex<VecDeque<Value>>,
    filled: Condvar,
    waiting: Mutex<HashMap<u64, Sender<Value>>>,
    ids: AtomicU64,
}

impl Bridge {
    pub fn push(&self, v: Value) {
        self.queue.lock().unwrap().push_back(v);
        self.filled.notify_one();
    }

    pub fn next(&self, timeout: Duration) -> Option<Value> {
        let q = self.queue.lock().unwrap();
        let (mut q, _) = self.filled.wait_timeout_while(q, timeout, |q| q.is_empty()).unwrap();
        q.pop_front()
    }

    /// Ask the app for something; its answers arrive at the receiver.
    pub fn ask(&self, mut v: Value) -> (u64, Receiver<Value>) {
        let id = self.ids.fetch_add(1, Relaxed) + 1;
        let (tx, rx) = channel();
        self.waiting.lock().unwrap().insert(id, tx);
        v["id"] = id.into();
        self.push(v);
        (id, rx)
    }

    pub fn answer(&self, v: Value) {
        let Some(id) = v["id"].as_u64() else { return };
        if let Some(tx) = self.waiting.lock().unwrap().get(&id) {
            let _ = tx.send(v);
        }
    }

    pub fn forget(&self, id: u64) {
        self.waiting.lock().unwrap().remove(&id);
    }
}

/// Requests go out through the app's own networking.
pub struct HostHttp(pub Arc<Bridge>);

impl Http for HostHttp {
    fn post(&self, req: &Request) -> Result<Response, String> {
        let headers = req.headers.iter().map(|(k, v)| (k.clone(), v.clone().into()));
        let (id, rx) = self.0.ask(json!({
            "op": "http",
            "url": req.url,
            "headers": headers.collect::<Map<String, Value>>(),
            "body": req.body,
            "timeout_ms": req.timeout.as_millis() as u64,
        }));
        let mut body = Body {
            bridge: self.0.clone(),
            id,
            rx,
            end: Instant::now() + req.timeout,
            left: VecDeque::new(),
            over: false,
        };
        let head = body.answer().map_err(|e| e.to_string())?;
        let Some(status) = head["status"].as_u64().and_then(|s| u16::try_from(s).ok()) else {
            body.over = true;
            return Err(head["error"].as_str().unwrap_or("the request failed").into());
        };
        Ok(Response {
            status,
            content_type: head["type"].as_str().unwrap_or("").into(),
            body: Box::new(body),
        })
    }
}

struct Body {
    bridge: Arc<Bridge>,
    id: u64,
    rx: Receiver<Value>,
    end: Instant,
    left: VecDeque<u8>,
    over: bool,
}

impl Body {
    fn answer(&mut self) -> io::Result<Value> {
        let left = self.end.saturating_duration_since(Instant::now());
        self.rx.recv_timeout(left).map_err(|e| match e {
            RecvTimeoutError::Timeout => io::Error::new(io::ErrorKind::TimedOut, "timed out"),
            RecvTimeoutError::Disconnected => io::Error::other("the request was dropped"),
        })
    }
}

impl Read for Body {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        while self.left.is_empty() && !self.over {
            let v = self.answer()?;
            self.over = v["end"] == true;
            if let Some(e) = v["error"].as_str() {
                return Err(io::Error::other(e.to_string()));
            }
            self.left.extend(v["data"].as_str().unwrap_or("").as_bytes());
        }
        self.left.read(buf)
    }
}

impl Drop for Body {
    fn drop(&mut self) {
        self.bridge.forget(self.id);
        if !self.over {
            self.bridge.push(json!({"op": "http_cancel", "id": self.id}));
        }
    }
}
