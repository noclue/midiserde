//! A hyper server that accepts `POST` and forwards each request body.
//!
//! Included from integration tests that enable the `stream` feature. The
//! caller owns the runtime: this function runs until the listener fails.

use std::net::SocketAddr;
use std::sync::mpsc::Sender;

use http_body_util::BodyExt;

pub async fn hyper_server(addr_tx: Sender<SocketAddr>, body_tx: Sender<Vec<u8>>) {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    addr_tx
        .send(listener.local_addr().unwrap())
        .expect("test waiting for the address");
    loop {
        let (sock, _) = match listener.accept().await {
            Ok(pair) => pair,
            Err(_) => break,
        };
        let body_tx = body_tx.clone();
        let io = hyper_util::rt::TokioIo::new(sock);
        tokio::spawn(async move {
            let service =
                hyper::service::service_fn(move |req: hyper::Request<hyper::body::Incoming>| {
                    let body_tx = body_tx.clone();
                    async move {
                        let collected = req.into_body().collect().await.expect("request body");
                        body_tx
                            .send(collected.to_bytes().to_vec())
                            .expect("test still listening");
                        Ok::<_, std::convert::Infallible>(hyper::Response::new(
                            http_body_util::Full::new(bytes::Bytes::from_static(b"ok")),
                        ))
                    }
                });
            let _ = hyper::server::conn::http1::Builder::new()
                .serve_connection(io, service)
                .await;
        });
    }
}
