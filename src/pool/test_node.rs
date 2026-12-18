//! A JSON-RPC node for pool tests, answering each call through a closure and
//! keeping every call it was given.

use std::net::SocketAddr;
use std::sync::{Arc, Mutex};

use serde_json::{json, Value};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};

use crate::config::NodeConfig;
use crate::node::NodeClient;

/// What the node answers a call with: its result, or its error object.
pub type Answer = Result<Value, Value>;

/// An error answer that makes the node never answer at all, as a long poll
/// on a quiet chain does.
pub const HANG: &str = "test node: hang";

/// Every call the node was given: method and params.
pub type Calls = Arc<Mutex<Vec<(String, Value)>>>;

/// Starts a node answering each call with `answer(method, params)`, and
/// returns a client for it and the calls it receives.
pub async fn start<F>(answer: F) -> (NodeClient, Calls)
where
    F: Fn(&str, &Value) -> Answer + Send + Sync + 'static,
{
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let calls: Calls = Arc::default();
    let answer = Arc::new(answer);

    let recorded = calls.clone();
    tokio::spawn(async move {
        while let Ok((stream, _)) = listener.accept().await {
            tokio::spawn(serve(stream, recorded.clone(), answer.clone()));
        }
    });

    (client(addr), calls)
}

/// The calls of `method` so far, their params.
pub fn calls_of(calls: &Calls, method: &str) -> Vec<Value> {
    calls
        .lock()
        .unwrap()
        .iter()
        .filter(|(m, _)| m == method)
        .map(|(_, params)| params.clone())
        .collect()
}

fn client(addr: SocketAddr) -> NodeClient {
    NodeClient::new(&NodeConfig {
        rpc_url: format!("http://{addr}"),
        rpc_user: Some("zecnero".to_string()),
        rpc_password: Some("test".to_string()),
        timeout_secs: 5,
        ..NodeConfig::default()
    })
    .expect("a user and a password are credentials")
}

async fn serve<F>(mut stream: TcpStream, calls: Calls, answer: Arc<F>)
where
    F: Fn(&str, &Value) -> Answer + Send + Sync + 'static,
{
    while let Some(request) = read_request(&mut stream).await {
        let method = request["method"].as_str().unwrap_or_default().to_string();
        let params = request["params"].clone();
        calls.lock().unwrap().push((method.clone(), params.clone()));

        let (result, error) = match answer(&method, &params) {
            Err(Value::String(hang)) if hang == HANG => return std::future::pending().await,
            Ok(result) => (result, Value::Null),
            Err(error) => (Value::Null, error),
        };
        let body = json!({ "jsonrpc": "2.0", "id": request["id"], "result": result, "error": error })
            .to_string();
        let response = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}",
            body.len(),
        );

        if stream.write_all(response.as_bytes()).await.is_err() {
            return;
        }
    }
}

async fn read_request(stream: &mut TcpStream) -> Option<Value> {
    let mut buffer = Vec::new();

    let headers_end = loop {
        if let Some(at) = buffer.windows(4).position(|w| w == b"\r\n\r\n") {
            break at + 4;
        }
        let mut chunk = [0u8; 4096];
        let read = stream.read(&mut chunk).await.ok()?;
        if read == 0 {
            return None;
        }
        buffer.extend_from_slice(&chunk[..read]);
    };

    let headers = String::from_utf8_lossy(&buffer[..headers_end]).to_lowercase();
    let length: usize = headers
        .split("content-length:")
        .nth(1)?
        .split("\r\n")
        .next()?
        .trim()
        .parse()
        .ok()?;

    while buffer.len() < headers_end + length {
        let mut chunk = [0u8; 4096];
        let read = stream.read(&mut chunk).await.ok()?;
        if read == 0 {
            return None;
        }
        buffer.extend_from_slice(&chunk[..read]);
    }

    serde_json::from_slice(&buffer[headers_end..headers_end + length]).ok()
}
