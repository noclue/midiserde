//! Blocking HTTP/1 reader and a one-request server for the integration tests.
#![allow(dead_code)]

use std::io::{self, BufRead, BufReader, Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::thread::{self, JoinHandle};
use std::time::Duration;

#[derive(Clone, Debug)]
pub struct HttpMessage {
    pub prelude: String,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
    /// `true` when a `Content-Length` body ended before that many bytes.
    pub ended_early: bool,
}

impl HttpMessage {
    pub fn header_values(&self, name: &str) -> Vec<&str> {
        self.headers
            .iter()
            .filter(|(key, _)| key.eq_ignore_ascii_case(name))
            .map(|(_, value)| value.as_str())
            .collect()
    }

    pub fn header(&self, name: &str) -> Option<&str> {
        let values = self.header_values(name);
        match values.as_slice() {
            [] => None,
            [value] => Some(*value),
            _ => panic!("more than one {name} header: {values:?}"),
        }
    }
}

pub fn read_http(stream: &mut TcpStream) -> io::Result<HttpMessage> {
    stream.set_read_timeout(Some(Duration::from_secs(2)))?;
    let mut reader = BufReader::new(stream);
    read_buffered(&mut reader)
}

fn read_buffered(reader: &mut BufReader<&mut TcpStream>) -> io::Result<HttpMessage> {
    let mut prelude = String::new();
    if reader.read_line(&mut prelude)? == 0 {
        return Err(io::Error::new(
            io::ErrorKind::UnexpectedEof,
            "connection closed before a response",
        ));
    }
    let mut headers = Vec::new();
    loop {
        let mut line = String::new();
        let n = reader.read_line(&mut line)?;
        if n == 0 || line == "\r\n" || line == "\n" {
            break;
        }
        let line = line.trim_end_matches(['\r', '\n']);
        let Some((name, value)) = line.split_once(':') else {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!("header without a colon: {line}"),
            ));
        };
        headers.push((name.trim().to_string(), value.trim().to_string()));
    }
    let (body, ended_early) = read_body(reader, &headers)?;
    Ok(HttpMessage {
        prelude,
        headers,
        body,
        ended_early,
    })
}

fn read_body(
    reader: &mut BufReader<&mut TcpStream>,
    headers: &[(String, String)],
) -> io::Result<(Vec<u8>, bool)> {
    let chunked = headers.iter().any(|(name, value)| {
        name.eq_ignore_ascii_case("transfer-encoding")
            && value.to_ascii_lowercase().contains("chunked")
    });
    if chunked {
        return Ok((read_chunked(reader)?, false));
    }
    if let Some((_, value)) = headers
        .iter()
        .find(|(name, _)| name.eq_ignore_ascii_case("content-length"))
    {
        let len: usize = value.parse().map_err(|err| {
            io::Error::new(io::ErrorKind::InvalidData, format!("content-length: {err}"))
        })?;
        return read_capped(reader, len);
    }
    let mut body = Vec::new();
    match reader.read_to_end(&mut body) {
        Ok(_) => Ok((body, false)),
        Err(err)
            if err.kind() == io::ErrorKind::TimedOut || err.kind() == io::ErrorKind::WouldBlock =>
        {
            Ok((body, true))
        }
        Err(err) => Err(err),
    }
}

fn read_capped(reader: &mut impl Read, len: usize) -> io::Result<(Vec<u8>, bool)> {
    let mut buf = vec![0u8; len];
    let mut filled = 0;
    while filled < len {
        match reader.read(&mut buf[filled..]) {
            Ok(0) => return Ok((buf[..filled].to_vec(), true)),
            Ok(n) => filled += n,
            Err(err) if err.kind() == io::ErrorKind::Interrupted => continue,
            Err(err)
                if err.kind() == io::ErrorKind::TimedOut
                    || err.kind() == io::ErrorKind::WouldBlock =>
            {
                return Ok((buf[..filled].to_vec(), true));
            }
            Err(err) => return Err(err),
        }
    }
    Ok((buf, false))
}

fn read_chunked(reader: &mut BufReader<&mut TcpStream>) -> io::Result<Vec<u8>> {
    let mut body = Vec::new();
    loop {
        let mut line = String::new();
        if reader.read_line(&mut line)? == 0 {
            return Err(io::Error::new(
                io::ErrorKind::UnexpectedEof,
                "chunk size missing",
            ));
        }
        let size_token = line.trim_end_matches(['\r', '\n']);
        let size_token = size_token.split(';').next().unwrap_or(size_token).trim();
        let size = usize::from_str_radix(size_token, 16).map_err(|err| {
            io::Error::new(io::ErrorKind::InvalidData, format!("chunk size: {err}"))
        })?;
        if size == 0 {
            loop {
                let mut trailer = String::new();
                let n = reader.read_line(&mut trailer)?;
                if n == 0 || trailer == "\r\n" || trailer == "\n" {
                    break;
                }
            }
            return Ok(body);
        }
        let (chunk, early) = read_capped(reader, size)?;
        if early {
            return Err(io::Error::new(
                io::ErrorKind::UnexpectedEof,
                "chunk ended early",
            ));
        }
        body.extend_from_slice(&chunk);
        let mut crlf = [0u8; 2];
        reader.read_exact(&mut crlf)?;
        if &crlf != b"\r\n" {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "chunk missing CRLF",
            ));
        }
    }
}

pub fn write_response(
    stream: &mut TcpStream,
    status: u16,
    reason: &str,
    extra: &str,
    body: &[u8],
) -> io::Result<()> {
    let head = format!(
        "HTTP/1.1 {status} {reason}\r\nContent-Length: {}\r\nConnection: close\r\n{extra}\r\n",
        body.len()
    );
    stream.write_all(head.as_bytes())?;
    stream.write_all(body)?;
    stream.flush()
}

/// Accept one connection and run `handle` with the parsed request.
pub fn serve_once(
    handle: impl FnOnce(&mut TcpStream, &HttpMessage) + Send + 'static,
) -> (SocketAddr, JoinHandle<()>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let thread = thread::spawn(move || {
        let (mut stream, _) = listener.accept().expect("accept");
        stream.set_nodelay(true).ok();
        let message = read_http(&mut stream).expect("read request");
        handle(&mut stream, &message);
    });
    (addr, thread)
}

pub fn url_for(addr: SocketAddr) -> String {
    format!("http://{addr}/")
}

/// Read a response, discarding the body into a stack buffer.
///
/// The returned message keeps the headers and records how many body bytes
/// arrived. It does not keep those bytes.
pub fn read_response_discarding_body(stream: &mut TcpStream) -> io::Result<(HttpMessage, usize)> {
    stream.set_read_timeout(Some(Duration::from_secs(2)))?;
    let mut reader = BufReader::new(stream);
    let mut message = read_headers_only(&mut reader)?;
    let mut scratch = [0u8; 8192];
    let mut total = 0usize;
    if message.headers.iter().any(|(name, value)| {
        name.eq_ignore_ascii_case("transfer-encoding")
            && value.to_ascii_lowercase().contains("chunked")
    }) {
        let body = read_chunked(&mut reader)?;
        total = body.len();
    } else if let Some(value) = message.header("content-length").map(|v| v.to_owned()) {
        let len: usize = value.parse().map_err(|err| {
            io::Error::new(io::ErrorKind::InvalidData, format!("content-length: {err}"))
        })?;
        let mut filled = 0;
        while filled < len {
            let n = reader.read(&mut scratch)?;
            if n == 0 {
                message.ended_early = true;
                break;
            }
            filled += n;
            total += n;
        }
    } else {
        loop {
            match reader.read(&mut scratch) {
                Ok(0) => break,
                Ok(n) => total += n,
                Err(err)
                    if err.kind() == io::ErrorKind::TimedOut
                        || err.kind() == io::ErrorKind::WouldBlock =>
                {
                    message.ended_early = true;
                    break;
                }
                Err(err) => return Err(err),
            }
        }
    }
    Ok((message, total))
}

/// Headers of one message, including the prelude line. The body is left unread.
pub fn read_headers(stream: &mut TcpStream) -> io::Result<HttpMessage> {
    stream.set_read_timeout(Some(Duration::from_secs(2)))?;
    let mut reader = BufReader::new(stream);
    read_headers_only(&mut reader)
}

fn read_headers_only(reader: &mut BufReader<&mut TcpStream>) -> io::Result<HttpMessage> {
    let mut prelude = String::new();
    if reader.read_line(&mut prelude)? == 0 {
        return Err(io::Error::new(
            io::ErrorKind::UnexpectedEof,
            "connection closed before headers",
        ));
    }
    let mut headers = Vec::new();
    loop {
        let mut line = String::new();
        let n = reader.read_line(&mut line)?;
        if n == 0 || line == "\r\n" || line == "\n" {
            break;
        }
        let line = line.trim_end_matches(['\r', '\n']);
        let Some((name, value)) = line.split_once(':') else {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!("header without a colon: {line}"),
            ));
        };
        headers.push((name.trim().to_string(), value.trim().to_string()));
    }
    Ok(HttpMessage {
        prelude,
        headers,
        body: Vec::new(),
        ended_early: false,
    })
}
