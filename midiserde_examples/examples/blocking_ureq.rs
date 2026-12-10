//! Post JSON with `midiserde::blocking::ureq`.
//!
//! A real client normally keeps ureq's default features, including TLS. This
//! example turns them off because it only talks to `127.0.0.1`.
//!
//! Run: `cargo run -p midiserde_examples --example blocking_ureq`

use std::io::{Read, Write};
use std::net::TcpListener;
use std::thread;

use midiserde::blocking::ureq::RequestBuilderExt;
use midiserde::{Deserialize, Serialize};

#[derive(Serialize, Deserialize)]
struct Item {
    id: u32,
    name: String,
}

fn catalog() -> Vec<Item> {
    (0..3)
        .map(|id| Item {
            id,
            name: format!("item-{id}"),
        })
        .collect()
}

fn main() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let server = thread::spawn(move || {
        for _ in 0..2 {
            let (mut stream, _) = listener.accept().unwrap();
            read_request(&mut stream);
            stream
                .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok")
                .unwrap();
        }
    });

    let agent: ureq::Agent = ureq::Agent::config_builder().build().into();
    let url = format!("http://{addr}/items");
    let items = catalog();

    // ANCHOR: send
    let chunked = agent.post(&url).send_json_stream(&items).unwrap();
    let sized = agent.post(&url).send_json_stream_sized(&items).unwrap();
    // ANCHOR_END: send

    println!("{} {}", chunked.status(), sized.status());
    server.join().unwrap();
}

/// Read one request, headers and body, before the socket is closed.
///
/// Closing with unread bytes can reset the connection, and ureq then fails
/// mid-upload. The body is chunked or sized, matching the two sends above.
fn read_request(stream: &mut std::net::TcpStream) {
    let mut buf = Vec::new();
    let mut tmp = [0u8; 1024];
    let headers_end = loop {
        let n = stream.read(&mut tmp).unwrap();
        assert_ne!(n, 0, "connection closed before the headers");
        buf.extend_from_slice(&tmp[..n]);
        if let Some(end) = find(&buf, b"\r\n\r\n") {
            break end + 4;
        }
    };
    let head = String::from_utf8_lossy(&buf[..headers_end]);
    if let Some(len) = content_length(&head) {
        while buf.len() < headers_end + len {
            let n = stream.read(&mut tmp).unwrap();
            assert_ne!(n, 0, "connection closed before the body");
            buf.extend_from_slice(&tmp[..n]);
        }
        return;
    }
    if is_chunked(&head) {
        read_chunked(stream, &mut buf, &mut tmp, headers_end);
    }
}

fn is_chunked(head: &str) -> bool {
    head.lines().any(|line| {
        let Some((name, value)) = line.split_once(':') else {
            return false;
        };
        name.trim().eq_ignore_ascii_case("transfer-encoding")
            && value.to_ascii_lowercase().contains("chunked")
    })
}

fn content_length(head: &str) -> Option<usize> {
    head.lines().find_map(|line| {
        let (name, value) = line.split_once(':')?;
        if name.trim().eq_ignore_ascii_case("content-length") {
            value.trim().parse().ok()
        } else {
            None
        }
    })
}

fn read_chunked(
    stream: &mut std::net::TcpStream,
    buf: &mut Vec<u8>,
    tmp: &mut [u8],
    mut pos: usize,
) {
    loop {
        let line_end = read_line(stream, buf, tmp, pos);
        let line = std::str::from_utf8(&buf[pos..line_end - 2]).unwrap();
        let size_token = line.split(';').next().unwrap_or(line).trim();
        let size = usize::from_str_radix(size_token, 16).unwrap();
        pos = line_end;
        if size == 0 {
            loop {
                let end = read_line(stream, buf, tmp, pos);
                let blank = buf[pos..end] == *b"\r\n";
                pos = end;
                if blank {
                    return;
                }
            }
        }
        let need = pos + size + 2;
        while buf.len() < need {
            let n = stream.read(tmp).unwrap();
            assert_ne!(n, 0, "connection closed inside a chunk");
            buf.extend_from_slice(&tmp[..n]);
        }
        pos = need;
    }
}

fn read_line(
    stream: &mut std::net::TcpStream,
    buf: &mut Vec<u8>,
    tmp: &mut [u8],
    pos: usize,
) -> usize {
    loop {
        if let Some(i) = buf[pos..].windows(2).position(|window| window == b"\r\n") {
            return pos + i + 2;
        }
        let n = stream.read(tmp).unwrap();
        assert_ne!(n, 0, "connection closed inside a chunk header");
        buf.extend_from_slice(&tmp[..n]);
    }
}

fn find(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack
        .windows(needle.len())
        .position(|window| window == needle)
}
