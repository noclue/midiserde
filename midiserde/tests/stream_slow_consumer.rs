//! 50 MiB stream into a slow loopback peer. Output buffering stays flat.
//!
//! Run: `cargo test -p midiserde --all-features --test stream_slow_consumer -- --nocapture`

#![cfg(all(feature = "stream", feature = "macros"))]

use std::alloc::{GlobalAlloc, Layout, System};
use std::io::{self, Write};
use std::net::SocketAddr;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use http_body::Body as _;
use midiserde::stream::{BodySerializer, JsonBody};
use midiserde::Shared;
use socket2::{Domain, Protocol, Socket, Type};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;

const FNV_OFFSET: u64 = 0xcbf29ce484222325;
const FNV_PRIME: u64 = 0x100000001b3;
const RECORDS: usize = 50_000;
const NOTE_LEN: usize = 1_100;
const PACE_EVERY: usize = 256 * 1024;
const RECV_BUF: usize = 16 * 1024;
const STACK_BUF: usize = 8192;

struct TrackingAllocator;

static LIVE: AtomicUsize = AtomicUsize::new(0);
static PEAK: AtomicUsize = AtomicUsize::new(0);

unsafe impl GlobalAlloc for TrackingAllocator {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        let ptr = unsafe { System.alloc(layout) };
        if !ptr.is_null() {
            let now = LIVE.fetch_add(layout.size(), Ordering::Relaxed) + layout.size();
            let mut peak = PEAK.load(Ordering::Relaxed);
            while now > peak {
                match PEAK.compare_exchange_weak(peak, now, Ordering::Relaxed, Ordering::Relaxed) {
                    Ok(_) => break,
                    Err(current) => peak = current,
                }
            }
        }
        ptr
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        unsafe { System.dealloc(ptr, layout) };
        let mut live = LIVE.load(Ordering::Relaxed);
        loop {
            let next = live.saturating_sub(layout.size());
            match LIVE.compare_exchange_weak(live, next, Ordering::Relaxed, Ordering::Relaxed) {
                Ok(_) => break,
                Err(current) => live = current,
            }
        }
    }
}

#[global_allocator]
static ALLOC: TrackingAllocator = TrackingAllocator;

fn live_bytes() -> usize {
    LIVE.load(Ordering::Relaxed)
}

fn peak_live_bytes() -> usize {
    PEAK.load(Ordering::Relaxed)
}

fn reset_peak_to_current() {
    PEAK.store(live_bytes(), Ordering::Relaxed);
}

struct Fnv {
    state: u64,
    len: u64,
}

impl Fnv {
    const fn new() -> Self {
        Self {
            state: FNV_OFFSET,
            len: 0,
        }
    }

    fn absorb(&mut self, bytes: &[u8]) {
        for &byte in bytes {
            self.state ^= u64::from(byte);
            self.state = self.state.wrapping_mul(FNV_PRIME);
        }
        self.len += bytes.len() as u64;
    }
}

impl Write for Fnv {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.absorb(buf);
        Ok(buf.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

#[derive(Clone, midiserde::Serialize, serde::Serialize)]
struct RecordMeta {
    source: String,
    flags: u32,
}

#[derive(Clone, midiserde::Serialize, serde::Serialize)]
struct Record {
    id: u64,
    name: String,
    note: String,
    meta: RecordMeta,
    scores: Vec<f64>,
    ids: Vec<u64>,
}

#[derive(Clone, midiserde::Serialize, serde::Serialize)]
struct Dataset {
    records: Vec<Record>,
}

fn note_for(index: u64) -> String {
    let mut note = String::with_capacity(NOTE_LEN + 16);
    while note.len() < NOTE_LEN {
        note.push_str("note ");
        note.push('"');
        note.push('\\');
        note.push('\n');
        note.push('\u{0001}');
        note.push(char::from(b'0' + ((index / 1000) % 10) as u8));
        note.push(char::from(b'0' + ((index / 100) % 10) as u8));
        note.push(char::from(b'0' + ((index / 10) % 10) as u8));
        note.push(char::from(b'0' + (index % 10) as u8));
    }
    note
}

fn sample_record(index: u64) -> Record {
    let mut ids = Vec::with_capacity(24);
    for slot in 0..24u64 {
        ids.push(index.wrapping_mul(24).wrapping_add(slot));
    }
    Record {
        id: index,
        name: format!("rec-{index}"),
        note: note_for(index),
        meta: RecordMeta {
            source: "synth".into(),
            flags: (index as u32) % 7,
        },
        scores: vec![0.5, 1.25, -42.875, 0.0, 2.0, 10.0, 100.5, -0.5],
        ids,
    }
}

fn build_dataset() -> Dataset {
    let mut records = Vec::with_capacity(RECORDS);
    for index in 0..RECORDS as u64 {
        records.push(sample_record(index));
    }
    Dataset { records }
}

struct Window {
    data: [u8; STACK_BUF],
    start: usize,
    end: usize,
}

impl Window {
    fn rest(&self) -> &[u8] {
        &self.data[self.start..self.end]
    }

    fn consume(&mut self, n: usize) {
        self.start += n;
    }

    async fn fill(&mut self, sock: &mut TcpStream) -> io::Result<usize> {
        if self.start == self.end {
            self.start = 0;
            self.end = 0;
        } else if self.start > 0 && self.end == self.data.len() {
            self.data.copy_within(self.start..self.end, 0);
            self.end -= self.start;
            self.start = 0;
        }
        if self.end == self.data.len() {
            return Ok(0);
        }
        let n = sock.read(&mut self.data[self.end..]).await?;
        self.end += n;
        Ok(n)
    }
}

fn header_end(buf: &[u8]) -> Option<usize> {
    buf.windows(4).position(|w| w == b"\r\n\r\n").map(|i| i + 4)
}

fn header_value<'a>(headers: &'a [u8], name: &[u8]) -> Option<&'a [u8]> {
    let mut rest = headers;
    while let Some(rel) = rest.windows(2).position(|w| w == b"\r\n") {
        let line = &rest[..rel];
        if line.len() > name.len()
            && line[..name.len()].eq_ignore_ascii_case(name)
            && line[name.len()] == b':'
        {
            let mut value = &line[name.len() + 1..];
            while matches!(value.first(), Some(b' ' | b'\t')) {
                value = &value[1..];
            }
            while matches!(value.last(), Some(b' ' | b'\t')) {
                value = &value[..value.len() - 1];
            }
            return Some(value);
        }
        let next = rel + 2;
        if next > rest.len() {
            break;
        }
        rest = &rest[next..];
    }
    None
}

fn is_chunked(headers: &[u8]) -> bool {
    header_value(headers, b"transfer-encoding").is_some_and(|value| {
        value
            .windows(7)
            .any(|window| window.eq_ignore_ascii_case(b"chunked"))
    })
}

fn content_length(headers: &[u8]) -> Option<usize> {
    let value = header_value(headers, b"content-length")?;
    if value.is_empty() || !value.iter().all(u8::is_ascii_digit) {
        return None;
    }
    let mut n = 0usize;
    for &byte in value {
        n = n
            .saturating_mul(10)
            .saturating_add(usize::from(byte - b'0'));
    }
    Some(n)
}

async fn wait_headers(sock: &mut TcpStream, win: &mut Window) -> io::Result<usize> {
    loop {
        if let Some(end) = header_end(win.rest()) {
            return Ok(end);
        }
        if win.rest().len() == win.data.len() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "request headers do not fit in the stack buffer",
            ));
        }
        let n = win.fill(sock).await?;
        if n == 0 {
            return Err(io::Error::new(
                io::ErrorKind::UnexpectedEof,
                "eof in headers",
            ));
        }
    }
}

struct Line {
    bytes: [u8; 64],
    len: usize,
}

impl Line {
    fn as_bytes(&self) -> &[u8] {
        &self.bytes[..self.len]
    }
}

async fn read_line(sock: &mut TcpStream, win: &mut Window) -> io::Result<Line> {
    let mut line = Line {
        bytes: [0; 64],
        len: 0,
    };
    loop {
        let rest = win.rest();
        if let Some(i) = rest.iter().position(|byte| *byte == b'\n') {
            let take = i + 1;
            if line.len + take > line.bytes.len() {
                return Err(io::Error::new(io::ErrorKind::InvalidData, "line too long"));
            }
            line.bytes[line.len..line.len + take].copy_from_slice(&rest[..take]);
            line.len += take;
            win.consume(take);
            return Ok(line);
        }
        if rest.len() >= line.bytes.len() {
            return Err(io::Error::new(io::ErrorKind::InvalidData, "line too long"));
        }
        let n = win.fill(sock).await?;
        if n == 0 {
            return Err(io::Error::new(io::ErrorKind::UnexpectedEof, "eof in line"));
        }
    }
}

async fn read_exact(sock: &mut TcpStream, win: &mut Window, out: &mut [u8]) -> io::Result<()> {
    let mut filled = 0;
    while filled < out.len() {
        if win.rest().is_empty() {
            let n = win.fill(sock).await?;
            if n == 0 {
                return Err(io::Error::new(io::ErrorKind::UnexpectedEof, "eof in body"));
            }
            continue;
        }
        let take = (out.len() - filled).min(win.rest().len());
        out[filled..filled + take].copy_from_slice(&win.rest()[..take]);
        win.consume(take);
        filled += take;
    }
    Ok(())
}

async fn discard_body_exact(
    sock: &mut TcpStream,
    win: &mut Window,
    mut left: usize,
) -> io::Result<()> {
    while left > 0 {
        if win.rest().is_empty() {
            let n = win.fill(sock).await?;
            if n == 0 {
                return Err(io::Error::new(io::ErrorKind::UnexpectedEof, "eof in body"));
            }
            continue;
        }
        let take = left.min(win.rest().len());
        win.consume(take);
        left -= take;
    }
    Ok(())
}

fn parse_hex(line: &[u8]) -> io::Result<usize> {
    let mut n = 0usize;
    let mut digits = 0usize;
    for &byte in line {
        if matches!(byte, b'\r' | b'\n' | b';' | b' ') {
            break;
        }
        let digit = match byte {
            b'0'..=b'9' => byte - b'0',
            b'a'..=b'f' => byte - b'a' + 10,
            b'A'..=b'F' => byte - b'A' + 10,
            _ => return Err(io::Error::new(io::ErrorKind::InvalidData, "bad chunk size")),
        };
        digits += 1;
        n = n.saturating_mul(16).saturating_add(usize::from(digit));
    }
    if digits == 0 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "empty chunk size",
        ));
    }
    Ok(n)
}

struct Pace {
    expected_len: u64,
    samples: [usize; 5],
    ticks: usize,
    since_sleep: usize,
    next_sample: usize,
}

impl Pace {
    fn new(expected_len: u64) -> Self {
        Self {
            expected_len,
            samples: [0; 5],
            ticks: 0,
            since_sleep: 0,
            next_sample: 0,
        }
    }

    fn observe(&mut self, payload: u64) {
        const PERCENT: [u64; 5] = [10, 25, 50, 75, 95];
        while self.next_sample < PERCENT.len()
            && payload.saturating_mul(100)
                >= self.expected_len.saturating_mul(PERCENT[self.next_sample])
        {
            self.samples[self.next_sample] = live_bytes();
            self.next_sample += 1;
        }
    }

    async fn add(&mut self, payload: u64, just: usize) {
        self.since_sleep += just;
        self.observe(payload);
        while self.since_sleep >= PACE_EVERY {
            self.since_sleep -= PACE_EVERY;
            self.ticks += 1;
            tokio::time::sleep(Duration::from_millis(2)).await;
        }
    }
}

async fn read_chunked(
    sock: &mut TcpStream,
    win: &mut Window,
    mut hash: Option<&mut Fnv>,
    mut pace: Option<&mut Pace>,
) -> io::Result<u64> {
    let mut payload = 0u64;
    loop {
        let line = read_line(sock, win).await?;
        let size = parse_hex(line.as_bytes())?;
        if size == 0 {
            loop {
                let trailer = read_line(sock, win).await?;
                if trailer.as_bytes() == b"\r\n" || trailer.as_bytes() == b"\n" {
                    break;
                }
            }
            break;
        }
        let mut left = size;
        while left > 0 {
            if win.rest().is_empty() {
                let n = win.fill(sock).await?;
                if n == 0 {
                    return Err(io::Error::new(io::ErrorKind::UnexpectedEof, "eof in chunk"));
                }
                continue;
            }
            let take = left.min(win.rest().len());
            if let Some(hasher) = hash.as_mut() {
                hasher.absorb(&win.rest()[..take]);
            }
            win.consume(take);
            left -= take;
            payload += take as u64;
            if let Some(pacer) = pace.as_mut() {
                pacer.add(payload, take).await;
            }
        }
        let mut crlf = [0u8; 2];
        read_exact(sock, win, &mut crlf).await?;
        if &crlf != b"\r\n" {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "chunk missing CRLF",
            ));
        }
    }
    Ok(payload)
}

const KEEPALIVE: &[u8] = b"HTTP/1.1 200 OK\r\nContent-Length: 0\r\nConnection: keep-alive\r\n\r\n";
const CLOSE: &[u8] = b"HTTP/1.1 200 OK\r\nContent-Length: 0\r\nConnection: close\r\n\r\n";

struct Report {
    hash: u64,
    len: u64,
    ticks: usize,
    samples: [usize; 5],
}

fn shrink_recv(sock: TcpStream) -> TcpStream {
    let std_stream = sock.into_std().expect("tcp stream");
    let socket = Socket::from(std_stream);
    socket
        .set_recv_buffer_size(RECV_BUF)
        .expect("SO_RCVBUF on accepted socket");
    socket.set_nonblocking(true).expect("nonblocking");
    let std_stream: std::net::TcpStream = socket.into();
    let sock = TcpStream::from_std(std_stream).expect("tokio stream");
    sock.set_nodelay(true).ok();
    sock
}

async fn serve(mut sock: TcpStream, expected_len: u64) -> io::Result<Report> {
    sock = shrink_recv(sock);
    let mut win = Window {
        data: [0; STACK_BUF],
        start: 0,
        end: 0,
    };

    let header_len = wait_headers(&mut sock, &mut win).await?;
    let chunked = is_chunked(&win.rest()[..header_len]);
    let length = content_length(&win.rest()[..header_len]);
    win.consume(header_len);
    if chunked {
        read_chunked(&mut sock, &mut win, None, None).await?;
    } else {
        discard_body_exact(&mut sock, &mut win, length.unwrap_or(0)).await?;
    }
    sock.write_all(KEEPALIVE).await?;

    let header_len = wait_headers(&mut sock, &mut win).await?;
    let chunked = is_chunked(&win.rest()[..header_len]);
    win.consume(header_len);
    if !chunked {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "payload request was not chunked",
        ));
    }
    let mut hasher = Fnv::new();
    let mut pace = Pace::new(expected_len);
    let len = read_chunked(&mut sock, &mut win, Some(&mut hasher), Some(&mut pace)).await?;
    sock.write_all(CLOSE).await?;
    Ok(Report {
        hash: hasher.state,
        len,
        ticks: pace.ticks,
        samples: pace.samples,
    })
}

fn block_on<F: std::future::Future>(fut: F) -> F::Output {
    struct Park {
        thread: std::thread::Thread,
        woke: AtomicBool,
    }
    impl std::task::Wake for Park {
        fn wake(self: Arc<Self>) {
            self.woke.store(true, Ordering::SeqCst);
            self.thread.unpark();
        }
    }
    let park = Arc::new(Park {
        thread: std::thread::current(),
        woke: AtomicBool::new(false),
    });
    let waker = std::task::Waker::from(Arc::clone(&park));
    let mut cx = std::task::Context::from_waker(&waker);
    let mut fut = std::pin::pin!(fut);
    loop {
        park.woke.store(false, Ordering::SeqCst);
        match fut.as_mut().poll(&mut cx) {
            std::task::Poll::Ready(value) => return value,
            std::task::Poll::Pending => {
                let deadline = Instant::now() + Duration::from_secs(5);
                loop {
                    if park.woke.swap(false, Ordering::SeqCst) {
                        break;
                    }
                    let now = Instant::now();
                    if now >= deadline {
                        panic!("timed out waiting for the warmup body");
                    }
                    std::thread::park_timeout(deadline - now);
                }
            }
        }
    }
}

/// Run one small body to completion on `serializer`'s worker, off the Tokio
/// thread and without opening a connection.
fn warm_worker(serializer: &BodySerializer) {
    let body = serializer.to_body(sample_record(0));
    std::thread::scope(|scope| {
        scope.spawn(move || drain_body(body));
    });
}

fn drain_body(mut body: JsonBody) {
    block_on(async move {
        loop {
            match std::future::poll_fn(|cx| std::pin::Pin::new(&mut body).poll_frame(cx)).await {
                None => break,
                Some(Ok(_frame)) => {}
                Some(Err(err)) => panic!("warmup body failed: {err}"),
            }
        }
    });
}

fn listen_small() -> (tokio::net::TcpListener, String) {
    let socket = Socket::new(Domain::IPV4, Type::STREAM, Some(Protocol::TCP)).unwrap();
    socket.set_recv_buffer_size(RECV_BUF).unwrap();
    socket.set_reuse_address(true).unwrap();
    let addr: SocketAddr = "127.0.0.1:0".parse().unwrap();
    socket.bind(&addr.into()).unwrap();
    socket.listen(128).unwrap();
    socket.set_nonblocking(true).unwrap();
    let std_listener: std::net::TcpListener = socket.into();
    let listener = tokio::net::TcpListener::from_std(std_listener).unwrap();
    let url = format!("http://{}/", listener.local_addr().unwrap());
    (listener, url)
}

// This test does not prove the chunk limit applied backpressure. The
// `pending > 0` assertion did that, and it was removed on purpose.
// `each_body_is_limited_to_buffer_count` covers the limit.
#[tokio::test(flavor = "current_thread")]
async fn fifty_mib_stream_keeps_a_flat_heap() {
    let probe = sample_record(0);
    let mid = midiserde::json::to_string(&probe);
    let ser = serde_json::to_string(&probe).unwrap();
    assert_eq!(
        mid, ser,
        "one record must match serde_json before the 50 MiB run"
    );

    let dataset = Arc::new(build_dataset());
    let mut reference = Fnv::new();
    serde_json::to_writer(&mut reference, dataset.as_ref()).unwrap();
    assert!(
        reference.len >= 50 * 1024 * 1024,
        "fixture serialized to {} bytes, want at least 50 MiB",
        reference.len
    );

    let (listener, url) = listen_small();
    let expected_len = reference.len;
    let (release_tx, release_rx) = tokio::sync::oneshot::channel::<()>();
    let server = tokio::spawn(async move {
        let (sock, _) = listener.accept().await.expect("accept");
        let report = serve(sock, expected_len).await.expect("slow server");
        let _ = release_rx.await;
        report
    });

    let client = reqwest::Client::builder()
        .no_proxy()
        .http1_only()
        .tcp_nodelay(true)
        .timeout(Duration::from_secs(60))
        .build()
        .unwrap();
    // One buffer per body: it returns `Pending` before a frame exists, so hyper
    // flushes each chunk, and the body cannot acquire again until the
    // transport has dropped the previous frame.
    let serializer = BodySerializer::builder()
        .worker_count(1)
        .buffer_count(1)
        .build();
    let warmup = client
        .post(&url)
        .body("{\"warmup\":true}")
        .send()
        .await
        .unwrap();
    assert!(warmup.bytes().await.unwrap().is_empty());
    warm_worker(&serializer);

    let idle_baseline = live_bytes();
    reset_peak_to_current();
    let response = client
        .post(&url)
        .header(reqwest::header::CONTENT_TYPE, "application/json")
        .body(reqwest::Body::wrap(
            serializer.to_body(Shared(Arc::clone(&dataset))),
        ))
        .send()
        .await
        .unwrap();
    drop(response);
    let drop_deadline = Instant::now() + Duration::from_secs(5);
    while Arc::strong_count(&dataset) != 1 {
        if Instant::now() >= drop_deadline {
            panic!(
                "dataset was not dropped, strong_count={}",
                Arc::strong_count(&dataset)
            );
        }
        tokio::time::sleep(Duration::from_millis(1)).await;
    }

    let peak = peak_live_bytes();
    let live = live_bytes();
    release_tx.send(()).ok();
    let report = tokio::time::timeout(Duration::from_secs(5), server)
        .await
        .expect("server did not finish")
        .unwrap();

    let peak_delta = peak.saturating_sub(idle_baseline);
    let live_delta = live.saturating_sub(idle_baseline);
    let sample_min = report.samples.into_iter().min().unwrap_or(0);
    let sample_max = report.samples.into_iter().max().unwrap_or(0);
    eprintln!(
        "slow consumer: bytes={} ticks={} peak_delta={peak_delta} live_delta={live_delta} samples={:?}",
        report.len, report.ticks, report.samples
    );

    assert_eq!(report.len, reference.len);
    assert_eq!(report.hash, reference.state);
    assert!(report.ticks >= 150, "pacing ticks {}", report.ticks);
    assert!(
        sample_max.saturating_sub(sample_min) < 64 * 1024,
        "progress samples are not flat: {:?}",
        report.samples
    );
    assert!(
        peak_delta < 128 * 1024,
        "peak heap grew by {peak_delta} bytes over the idle baseline"
    );
    assert!(
        live_delta < 32 * 1024,
        "live heap grew by {live_delta} bytes after the request"
    );
}
