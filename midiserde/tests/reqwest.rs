//! Streaming body behavior and loopback HTTP framing.
//!
//! Run: `cargo test -p midiserde --features full --test reqwest`

#[cfg(not(all(feature = "reqwest", feature = "macros")))]
#[test]
fn reqwest_streaming_disabled() {}

#[cfg(all(feature = "reqwest", feature = "macros"))]
mod enabled {
    use std::borrow::Cow;
    use std::cell::Cell;
    use std::collections::BTreeMap;
    use std::io;
    use std::marker::PhantomData;
    use std::pin::Pin;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::Arc;
    use std::task::{Context, Poll, Wake, Waker};
    use std::thread;
    use std::time::{Duration, Instant};

    use http_body::Body as _;
    use midiserde::reqwest::{
        serialized_len, BodySerializer, JsonBody, RequestBuilderExt, StreamError,
    };
    use midiserde::{json, Shared};
    use miniserde::ser::{Fragment, Seq, Serialize};
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::{TcpListener, TcpStream};

    struct Park {
        thread: std::thread::Thread,
        woke: AtomicBool,
    }

    impl Wake for Park {
        fn wake(self: Arc<Self>) {
            self.woke.store(true, Ordering::SeqCst);
            self.thread.unpark();
        }
    }

    /// Park the thread until `fut` is ready. A lost wakeup fails after 5 seconds
    /// instead of hanging.
    fn block_on<F: std::future::Future>(fut: F) -> F::Output {
        let park = Arc::new(Park {
            thread: std::thread::current(),
            woke: AtomicBool::new(false),
        });
        let waker = Waker::from(Arc::clone(&park));
        let mut cx = Context::from_waker(&waker);
        let mut fut = std::pin::pin!(fut);
        loop {
            park.woke.store(false, Ordering::SeqCst);
            match fut.as_mut().poll(&mut cx) {
                Poll::Ready(value) => return value,
                Poll::Pending => {
                    let deadline = Instant::now() + Duration::from_secs(5);
                    loop {
                        if park.woke.swap(false, Ordering::SeqCst) {
                            break;
                        }
                        let now = Instant::now();
                        if now >= deadline {
                            panic!("timed out waiting for a streaming body");
                        }
                        std::thread::park_timeout(deadline - now);
                    }
                }
            }
        }
    }

    fn poll_frame(
        body: &mut JsonBody,
    ) -> Option<Result<http_body::Frame<bytes::Bytes>, StreamError>> {
        block_on(std::future::poll_fn(|cx| {
            Pin::new(&mut *body).poll_frame(cx)
        }))
    }

    fn drive(body: &mut JsonBody, buffer_size: usize) -> Result<Vec<u8>, StreamError> {
        let mut out = Vec::new();
        loop {
            match poll_frame(body) {
                None => return Ok(out),
                Some(Err(err)) => return Err(err),
                Some(Ok(frame)) => {
                    let bytes = frame.into_data().unwrap();
                    assert!(!bytes.is_empty(), "frame must carry bytes");
                    if !body.is_end_stream() {
                        assert_eq!(bytes.len(), buffer_size);
                    }
                    out.extend_from_slice(&bytes);
                }
            }
        }
    }

    fn assert_streamed<T>(value: T)
    where
        T: Serialize + Send + 'static,
    {
        let expected = json::to_string(&value);
        assert_eq!(serialized_len(&value), expected.len() as u64);
        let ser = BodySerializer::builder()
            .buffer_count(2)
            .buffer_size(1)
            .build();
        let mut body = ser.to_http_body(value);
        let got = drive(&mut body, 1).unwrap();
        assert_eq!(got, expected.as_bytes());
        assert!(poll_frame(&mut body).is_none());
    }

    #[test]
    fn output_matches_json_to_string() {
        assert_streamed(0u64);
        assert_streamed(());
        assert_streamed(true);
        assert_streamed(String::new());
        assert_streamed("héllo 🦀".to_owned());
        let mut controls = String::new();
        for b in 0u8..=0x1f {
            controls.push(b as char);
        }
        controls.push('"');
        controls.push('\\');
        assert_streamed(controls);
        assert_streamed(f64::NAN);
        assert_streamed(f64::INFINITY);
        assert_streamed(f64::NEG_INFINITY);
        assert_streamed(-0.0f64);
        assert_streamed(1e20f64);
        assert_streamed(f64::from_bits(1));
        assert_streamed(Vec::<u32>::new());
        assert_streamed(vec![1u32, 2, 3]);
        assert_streamed(BTreeMap::<String, u32>::new());

        #[derive(Clone, midiserde::Serialize)]
        struct Person {
            #[mini(rename = "full_name")]
            name: String,
            #[mini(skip_serializing_if = "Option::is_none")]
            nick: Option<String>,
            age: u32,
        }
        assert_streamed(Person {
            name: "Ada".into(),
            nick: None,
            age: 36,
        });
        assert_streamed(Person {
            name: "Ada".into(),
            nick: Some("A".into()),
            age: 36,
        });

        #[derive(Clone, midiserde::Serialize)]
        struct City {
            city: String,
        }
        #[derive(Clone, midiserde::Serialize)]
        struct Envelope {
            id: u32,
            #[mini(flatten)]
            city: City,
        }
        assert_streamed(Envelope {
            id: 7,
            city: City {
                city: "London".into(),
            },
        });

        #[derive(Clone, midiserde::Serialize)]
        enum Color {
            Red,
        }
        assert_streamed(Color::Red);
        assert_streamed(Shared(Arc::new(vec!["a".to_owned(), "b".to_owned()])));

        #[derive(midiserde::Serialize)]
        struct SkipParam<T> {
            #[mini(skip_serializing)]
            _skip: PhantomData<T>,
            n: u32,
        }
        assert_streamed(SkipParam::<Plain> {
            _skip: PhantomData,
            n: 4,
        });
    }

    struct Plain;
    impl Serialize for Plain {
        fn begin(&self) -> Fragment<'_> {
            Fragment::Null
        }
    }

    mod order {
        use miniserde::ser::{Fragment, Map, Serialize};
        use std::borrow::Cow;

        static ONE: u32 = 1;
        static TWO: u32 = 2;

        pub fn serialize<T>(_: &T) -> Fragment<'static> {
            struct Keys {
                i: u8,
            }
            impl Map for Keys {
                fn next(&mut self) -> Option<(Cow<'_, str>, &dyn Serialize)> {
                    let i = self.i;
                    self.i += 1;
                    match i {
                        0 => Some((Cow::Borrowed("z"), &ONE)),
                        1 => Some((Cow::Borrowed("a"), &TWO)),
                        _ => None,
                    }
                }
            }
            Fragment::Map(Box::new(Keys { i: 0 }))
        }
    }

    mod rcseq {
        use miniserde::ser::{Fragment, Seq, Serialize};
        use std::rc::Rc;

        pub fn serialize<T>(_: &T) -> Fragment<'static> {
            struct Iter {
                rc: Rc<u32>,
                n: u8,
            }
            impl Seq for Iter {
                fn next(&mut self) -> Option<&dyn Serialize> {
                    if self.n == 0 {
                        self.n = 1;
                        Some(self.rc.as_ref())
                    } else {
                        None
                    }
                }
            }
            Fragment::Seq(Box::new(Iter {
                rc: Rc::new(7),
                n: 0,
            }))
        }
    }

    #[test]
    fn map_order_and_rc_iterator() {
        #[derive(Clone, midiserde::Serialize)]
        struct Ordered {
            #[mini(with = "order")]
            field: u8,
        }
        #[derive(midiserde::Serialize)]
        struct HoldingRc {
            #[mini(with = "rcseq")]
            n: u8,
        }
        let ordered = Ordered { field: 0 };
        assert_eq!(json::to_string(&ordered), r#"{"field":{"z":1,"a":2}}"#);
        assert_streamed(ordered);

        let holding = HoldingRc { n: 0 };
        let rc_json = json::to_string(&holding);
        assert_eq!(rc_json, r#"{"n":[7]}"#);
        assert_streamed(holding);
    }

    #[cfg(feature = "base64")]
    #[test]
    fn base64_adapter_matches() {
        #[derive(Clone, midiserde::Serialize)]
        struct Blob {
            #[mini(with = "midiserde::with::base64")]
            raw: Vec<u8>,
        }
        assert_streamed(Blob {
            raw: b"Hello".to_vec(),
        });
    }

    #[cfg(feature = "time")]
    #[test]
    fn time_adapters_match() {
        #[derive(Clone, midiserde::Serialize)]
        struct Stamp {
            #[mini(with = "midiserde::with::time::rfc3339")]
            at: time::OffsetDateTime,
            #[mini(with = "midiserde::with::time::timestamp")]
            unix: time::OffsetDateTime,
            #[mini(with = "midiserde::with::time::duration")]
            span: time::Duration,
        }
        let at = time::OffsetDateTime::from_unix_timestamp(30).unwrap();
        assert_streamed(Stamp {
            at,
            unix: at,
            span: time::Duration::new(30, 0),
        });
    }

    #[cfg(feature = "jiff")]
    #[test]
    fn jiff_adapters_match() {
        #[derive(Clone, midiserde::Serialize)]
        struct Stamp {
            #[mini(with = "midiserde::with::jiff::rfc3339")]
            at: jiff::Timestamp,
            #[mini(with = "midiserde::with::jiff::timestamp")]
            unix: jiff::Timestamp,
            #[mini(with = "midiserde::with::jiff::signed_duration")]
            span: jiff::SignedDuration,
        }
        let at = jiff::Timestamp::from_second(30).unwrap();
        assert_streamed(Stamp {
            at,
            unix: at,
            span: jiff::SignedDuration::from_secs(30),
        });
    }

    struct Flip {
        long: AtomicBool,
    }
    impl Serialize for Flip {
        fn begin(&self) -> Fragment<'_> {
            if self.long.fetch_xor(true, Ordering::Relaxed) {
                Fragment::Str(Cow::Borrowed("hello"))
            } else {
                Fragment::Str(Cow::Borrowed("ab"))
            }
        }
    }
    struct Bomb;
    impl Serialize for Bomb {
        fn begin(&self) -> Fragment<'_> {
            panic!("must not serialize a failed builder");
        }
    }

    #[test]
    fn sized_length_mismatch_modes() {
        let underflow = BodySerializer::builder()
            .buffer_count(1)
            .buffer_size(32)
            .build();
        let mut body = underflow.to_sized_http_body(Flip {
            long: AtomicBool::new(true),
        });
        let err = drive(&mut body, 32).unwrap_err();
        assert!(body.is_end_stream());
        match err {
            StreamError::LengthMismatch { expected, actual } => {
                assert!(actual < expected);
                assert_eq!(expected, 7);
                assert_eq!(actual, 4);
            }
            other => panic!("{other:?}"),
        }

        let overflow = BodySerializer::builder()
            .buffer_count(1)
            .buffer_size(32)
            .build();
        let mut body = overflow.to_sized_http_body(Flip {
            long: AtomicBool::new(false),
        });
        let err = drive(&mut body, 32).unwrap_err();
        match err {
            StreamError::LengthMismatch { expected, actual } => {
                assert!(actual > expected);
                assert_eq!(expected, 4);
                assert_eq!(actual, 7);
            }
            other => panic!("{other:?}"),
        }

        let boundary = BodySerializer::builder()
            .buffer_count(1)
            .buffer_size(4)
            .build();
        let mut body = boundary.to_sized_http_body(Flip {
            long: AtomicBool::new(false),
        });
        match poll_frame(&mut body) {
            Some(Err(StreamError::LengthMismatch { expected, actual })) => {
                assert_eq!(expected, 4);
                assert_eq!(actual, 4);
                assert!(body.is_end_stream());
            }
            other => {
                panic!("exact-boundary mismatch should fail on the first chunk, got {other:?}")
            }
        }
        assert!(poll_frame(&mut body).is_none());
    }

    fn client() -> reqwest::Client {
        reqwest::Client::builder()
            .no_proxy()
            .timeout(Duration::from_secs(5))
            .build()
            .unwrap()
    }

    struct HttpReq {
        headers: Vec<(String, String)>,
        body: Vec<u8>,
    }

    impl HttpReq {
        fn header_values(&self, name: &str) -> Vec<&str> {
            self.headers
                .iter()
                .filter(|(key, _)| key.eq_ignore_ascii_case(name))
                .map(|(_, value)| value.as_str())
                .collect()
        }
    }

    struct Reader<'a> {
        sock: &'a mut TcpStream,
        buf: Vec<u8>,
        pos: usize,
    }

    impl Reader<'_> {
        fn rest(&self) -> &[u8] {
            &self.buf[self.pos..]
        }

        async fn fill(&mut self) -> io::Result<bool> {
            let mut tmp = [0u8; 4096];
            let n = self.sock.read(&mut tmp).await?;
            if n == 0 {
                return Ok(false);
            }
            if self.pos > 0 && self.pos == self.buf.len() {
                self.buf.clear();
                self.pos = 0;
            }
            self.buf.extend_from_slice(&tmp[..n]);
            Ok(true)
        }

        async fn read_headers(&mut self) -> io::Result<Vec<(String, String)>> {
            let header_len = loop {
                if let Some(i) = self.rest().windows(4).position(|w| w == b"\r\n\r\n") {
                    break i;
                }
                if !self.fill().await? {
                    return Err(io::Error::new(
                        io::ErrorKind::UnexpectedEof,
                        "eof in headers",
                    ));
                }
            };
            let text = String::from_utf8(self.rest()[..header_len].to_vec())
                .map_err(|err| io::Error::new(io::ErrorKind::InvalidData, err))?;
            self.pos += header_len + 4;
            let mut headers = Vec::new();
            for line in text.split("\r\n").skip(1) {
                if line.is_empty() {
                    continue;
                }
                let (name, value) = line.split_once(':').ok_or_else(|| {
                    io::Error::new(io::ErrorKind::InvalidData, "header without colon")
                })?;
                headers.push((name.trim().to_owned(), value.trim().to_owned()));
            }
            Ok(headers)
        }

        async fn read_exact(&mut self, n: usize) -> io::Result<Vec<u8>> {
            while self.rest().len() < n {
                if !self.fill().await? {
                    return Err(io::Error::new(io::ErrorKind::UnexpectedEof, "eof in body"));
                }
            }
            let out = self.rest()[..n].to_vec();
            self.pos += n;
            Ok(out)
        }

        async fn read_line(&mut self) -> io::Result<String> {
            loop {
                if let Some(i) = self.rest().windows(2).position(|w| w == b"\r\n") {
                    let line = String::from_utf8(self.rest()[..i].to_vec())
                        .map_err(|err| io::Error::new(io::ErrorKind::InvalidData, err))?;
                    self.pos += i + 2;
                    return Ok(line);
                }
                if !self.fill().await? {
                    return Err(io::Error::new(io::ErrorKind::UnexpectedEof, "eof in line"));
                }
            }
        }

        async fn read_body(&mut self, headers: &[(String, String)]) -> io::Result<Vec<u8>> {
            let chunked = headers.iter().any(|(name, value)| {
                name.eq_ignore_ascii_case("transfer-encoding")
                    && value.to_ascii_lowercase().contains("chunked")
            });
            if chunked {
                let mut body = Vec::new();
                loop {
                    let line = self.read_line().await?;
                    let size =
                        usize::from_str_radix(line.split(';').next().unwrap_or("").trim(), 16)
                            .map_err(|err| io::Error::new(io::ErrorKind::InvalidData, err))?;
                    if size == 0 {
                        loop {
                            if self.read_line().await?.is_empty() {
                                break;
                            }
                        }
                        break;
                    }
                    body.extend(self.read_exact(size).await?);
                    let crlf = self.read_exact(2).await?;
                    if crlf != b"\r\n" {
                        return Err(io::Error::new(
                            io::ErrorKind::InvalidData,
                            "chunk missing CRLF",
                        ));
                    }
                }
                return Ok(body);
            }
            let len = headers
                .iter()
                .find(|(name, _)| name.eq_ignore_ascii_case("content-length"))
                .map(|(_, value)| value.parse::<usize>())
                .transpose()
                .map_err(|err| io::Error::new(io::ErrorKind::InvalidData, err))?
                .unwrap_or(0);
            self.read_exact(len).await
        }
    }

    async fn read_http(sock: &mut TcpStream) -> io::Result<HttpReq> {
        let mut reader = Reader {
            sock,
            buf: Vec::new(),
            pos: 0,
        };
        let headers = reader.read_headers().await?;
        let body = reader.read_body(&headers).await?;
        Ok(HttpReq { headers, body })
    }

    async fn respond(sock: &mut TcpStream) -> io::Result<()> {
        sock.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
            .await
    }

    async fn serve_one() -> (String, tokio::task::JoinHandle<io::Result<HttpReq>>) {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}/", listener.local_addr().unwrap());
        let handle = tokio::spawn(async move {
            let (mut sock, _) = listener.accept().await?;
            let req = read_http(&mut sock).await?;
            respond(&mut sock).await?;
            Ok(req)
        });
        (url, handle)
    }

    async fn finish(handle: tokio::task::JoinHandle<io::Result<HttpReq>>) -> HttpReq {
        tokio::time::timeout(Duration::from_secs(5), handle)
            .await
            .expect("server timed out")
            .unwrap()
            .unwrap()
    }

    fn error_chain(err: &dyn std::error::Error) -> String {
        let mut out = err.to_string();
        let mut source = err.source();
        while let Some(current) = source {
            out.push_str(" | ");
            out.push_str(&current.to_string());
            source = current.source();
        }
        out
    }

    #[derive(Clone, midiserde::Serialize)]
    struct Msg {
        code: u32,
        message: String,
    }

    fn sample() -> Msg {
        Msg {
            code: 200,
            message: "reminiscent of Serde".into(),
        }
    }

    #[tokio::test(flavor = "current_thread")]
    async fn json_stream_is_chunked() {
        let (url, handle) = serve_one().await;
        let expected = json::to_string(&sample());
        client()
            .post(&url)
            .json_stream(sample())
            .send()
            .await
            .unwrap();
        let req = finish(handle).await;
        assert_eq!(
            req.header_values("content-type").as_slice(),
            ["application/json"].as_slice()
        );
        assert_eq!(
            req.header_values("transfer-encoding").as_slice(),
            ["chunked"].as_slice()
        );
        assert!(req.header_values("content-length").is_empty());
        assert_eq!(req.body, expected.as_bytes());
    }

    #[tokio::test(flavor = "current_thread")]
    async fn json_stream_sized_sets_content_length() {
        let (url, handle) = serve_one().await;
        let value = sample();
        let expected = json::to_string(&value);
        client()
            .post(&url)
            .json_stream_sized(value)
            .send()
            .await
            .unwrap();
        let req = finish(handle).await;
        assert_eq!(
            req.header_values("content-type").as_slice(),
            ["application/json"].as_slice()
        );
        assert!(req.header_values("transfer-encoding").is_empty());
        let lengths = req.header_values("content-length");
        assert_eq!(lengths.len(), 1);
        assert_eq!(lengths[0], expected.len().to_string());
        assert_eq!(req.body, expected.as_bytes());
    }

    #[tokio::test(flavor = "current_thread")]
    async fn stale_framing_headers_do_not_truncate() {
        let (url, handle) = serve_one().await;
        let value = sample();
        let expected = json::to_string(&value);
        // Same headers `.multipart()` leaves behind: a form content type plus
        // a content length that is shorter than the JSON that replaces it.
        client()
            .post(&url)
            .header(
                reqwest::header::CONTENT_TYPE,
                "multipart/form-data; boundary=abc",
            )
            .header(reqwest::header::CONTENT_LENGTH, "3")
            .header(reqwest::header::TRANSFER_ENCODING, "gzip")
            .json_stream(value)
            .send()
            .await
            .unwrap();
        let req = finish(handle).await;
        assert_eq!(
            req.header_values("content-type").as_slice(),
            ["application/json"].as_slice()
        );
        assert_eq!(
            req.header_values("transfer-encoding").as_slice(),
            ["chunked"].as_slice()
        );
        assert!(req.header_values("content-length").is_empty());
        assert_eq!(req.body, expected.as_bytes());
    }

    #[tokio::test(flavor = "current_thread")]
    async fn sized_stream_ignores_a_hand_set_content_length() {
        let (url, handle) = serve_one().await;
        let value = sample();
        let expected = json::to_string(&value);
        client()
            .post(&url)
            .header(
                reqwest::header::CONTENT_TYPE,
                "application/x-www-form-urlencoded",
            )
            .header(reqwest::header::CONTENT_LENGTH, "99999")
            .header(reqwest::header::TRANSFER_ENCODING, "chunked")
            .json_stream_sized(value)
            .send()
            .await
            .unwrap();
        let req = finish(handle).await;
        assert_eq!(
            req.header_values("content-type").as_slice(),
            ["application/json"].as_slice()
        );
        assert!(req.header_values("transfer-encoding").is_empty());
        let lengths = req.header_values("content-length");
        assert_eq!(lengths.len(), 1);
        assert_eq!(lengths[0], expected.len().to_string());
        assert_eq!(req.body, expected.as_bytes());
    }

    #[tokio::test(flavor = "current_thread")]
    async fn custom_content_type_is_preserved() {
        let (url, handle) = serve_one().await;
        client()
            .post(&url)
            .header(reqwest::header::CONTENT_TYPE, "application/vnd.custom+json")
            .json_stream(sample())
            .send()
            .await
            .unwrap();
        let req = finish(handle).await;
        assert_eq!(
            req.header_values("content-type").as_slice(),
            ["application/vnd.custom+json"].as_slice()
        );
    }

    #[tokio::test(flavor = "current_thread")]
    async fn previous_body_is_replaced() {
        let (url, handle) = serve_one().await;
        let expected = json::to_string(&sample());
        let old = BodySerializer::new().to_http_body(0u64);
        client()
            .post(&url)
            .body(reqwest::Body::wrap(old))
            .json_stream(sample())
            .send()
            .await
            .unwrap();
        let req = finish(handle).await;
        assert_eq!(req.body, expected.as_bytes());
    }

    #[tokio::test(flavor = "current_thread")]
    async fn invalid_url_keeps_the_builder_error() {
        let err = client()
            .post("not a url")
            .json_stream(Bomb)
            .send()
            .await
            .unwrap_err();
        assert!(err.is_builder(), "{err:?}");
        let err = client()
            .post("not a url")
            .json_stream_sized(Bomb)
            .send()
            .await
            .unwrap_err();
        assert!(err.is_builder(), "{err:?}");
    }

    async fn expect_http_mismatch(buffer_size: usize, long: bool) {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}/", listener.local_addr().unwrap());
        let server = tokio::spawn(async move {
            if let Ok((mut sock, _)) = listener.accept().await {
                let _ = read_http(&mut sock).await;
                let _ = respond(&mut sock).await;
            }
        });
        let ser = BodySerializer::builder()
            .buffer_count(1)
            .buffer_size(buffer_size)
            .build();
        let send = client().post(&url).json_stream_sized_with(
            Flip {
                long: AtomicBool::new(long),
            },
            &ser,
        );
        let timed = tokio::time::timeout(Duration::from_secs(3), send.send()).await;
        server.abort();
        let err = timed
            .expect("sized mismatch request timed out")
            .expect_err("sized mismatch must fail the request");
        let chain = error_chain(&err);
        assert!(
            chain.contains("JSON stream length mismatch"),
            "{err:?}\n{chain}"
        );
    }

    #[tokio::test(flavor = "current_thread")]
    async fn sized_http_mismatch_modes() {
        expect_http_mismatch(32, true).await;
        expect_http_mismatch(32, false).await;
        expect_http_mismatch(4, false).await;
    }

    #[tokio::test(flavor = "current_thread")]
    async fn pool_reused_sequentially_and_concurrently() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}/", listener.local_addr().unwrap());
        let server = tokio::spawn(async move {
            let mut bodies = Vec::new();
            for _ in 0..28 {
                let (mut sock, _) = listener.accept().await?;
                let req = read_http(&mut sock).await?;
                respond(&mut sock).await?;
                bodies.push(req.body);
            }
            Ok::<_, io::Error>(bodies)
        });

        let ser = BodySerializer::builder()
            .buffer_count(2)
            .buffer_size(4096)
            .build();
        assert_eq!(ser.__alloc_count(), 2);
        let http = client();
        for i in 0..20 {
            let value = Msg {
                code: i,
                message: "seq".into(),
            };
            http.post(&url)
                .json_stream_with(value, &ser)
                .send()
                .await
                .unwrap()
                .error_for_status()
                .unwrap();
        }
        let mut tasks = Vec::new();
        for i in 0..8 {
            let http = http.clone();
            let url = url.clone();
            let ser = ser.clone();
            tasks.push(tokio::spawn(async move {
                let value = Msg {
                    code: 100 + i,
                    message: "par".into(),
                };
                http.post(&url)
                    .json_stream_with(value, &ser)
                    .send()
                    .await
                    .unwrap()
                    .error_for_status()
                    .unwrap();
            }));
        }
        for task in tasks {
            task.await.unwrap();
        }
        let bodies = tokio::time::timeout(Duration::from_secs(5), server)
            .await
            .expect("server timed out")
            .unwrap()
            .unwrap();
        assert_eq!(bodies.len(), 28);
        assert_eq!(ser.__alloc_count(), 2);
    }

    mod local_rc {
        use miniserde::ser::{Fragment, Seq, Serialize};
        use std::rc::Rc;

        static SEVEN: u32 = 7;

        pub fn serialize<T>(_: &T) -> Fragment<'static> {
            struct Iter {
                rc: Rc<u8>,
                n: u8,
            }
            impl Seq for Iter {
                fn next(&mut self) -> Option<&dyn Serialize> {
                    let _ = Rc::as_ref(&self.rc);
                    if self.n == 0 {
                        self.n = 1;
                        Some(&SEVEN)
                    } else {
                        None
                    }
                }
            }
            Fragment::Seq(Box::new(Iter {
                rc: Rc::new(1),
                n: 0,
            }))
        }
    }

    struct SendWithLocalRc;

    impl Serialize for SendWithLocalRc {
        fn begin(&self) -> Fragment<'_> {
            local_rc::serialize(self)
        }
    }

    #[test]
    fn send_value_with_local_rc_iterator() {
        let expected = json::to_string(&SendWithLocalRc);
        assert_eq!(expected, "[7]");
        assert_streamed(SendWithLocalRc);

        #[derive(midiserde::Serialize)]
        struct ViaWith {
            #[mini(with = "local_rc")]
            n: u8,
        }
        let value = ViaWith { n: 0 };
        assert_eq!(json::to_string(&value), r#"{"n":[7]}"#);
        assert_streamed(value);
    }

    struct CellNum(Cell<u64>);

    impl Serialize for CellNum {
        fn begin(&self) -> Fragment<'_> {
            Fragment::U64(self.0.get())
        }
    }

    #[test]
    fn send_but_not_sync_streams() {
        fn assert_send<T: Send>() {}
        assert_send::<CellNum>();
        let value = CellNum(Cell::new(11));
        assert_eq!(json::to_string(&value), "11");
        assert_streamed(value);
    }

    fn drain_wrapped(body: &mut reqwest::Body) -> Vec<u8> {
        let mut out = Vec::new();
        loop {
            match block_on(std::future::poll_fn(|cx| {
                Pin::new(&mut *body).poll_frame(cx)
            })) {
                None => return out,
                Some(Err(err)) => panic!("body failed: {err}"),
                Some(Ok(frame)) => {
                    let bytes = frame.into_data().expect("data frame");
                    out.extend_from_slice(&bytes);
                }
            }
        }
    }

    #[test]
    fn to_body_works_outside_a_runtime() {
        let mut body = midiserde::reqwest::to_body(vec![1u32, 2, 3]);
        assert_eq!(drain_wrapped(&mut body), b"[1,2,3]");
    }

    #[test]
    fn body_completes_after_its_serializer_is_dropped() {
        let value = vec!["hello".to_owned(), "world".to_owned()];
        let expected = json::to_string(&value);
        let mut body = {
            let ser = BodySerializer::builder().worker_count(1).build();
            ser.to_http_body(value)
        };
        assert_eq!(drive(&mut body, 32 * 1024).unwrap(), expected.as_bytes());
    }

    #[test]
    fn stalled_bodies_leave_one_buffer_for_the_rest() {
        const STALLED: usize = 3;
        const OTHERS: usize = 8;
        let ser = BodySerializer::builder()
            .worker_count(1)
            .buffer_count(STALLED + 1)
            .buffer_size(8)
            .build();
        let payload = "x".repeat(64);
        let mut held = Vec::new();
        let mut stalled = Vec::new();
        for _ in 0..STALLED {
            let mut body = ser.to_http_body(payload.clone());
            let frame = poll_frame(&mut body).expect("first frame").expect("frame");
            let bytes = frame.into_data().unwrap();
            assert_eq!(bytes.len(), 8);
            held.push(bytes);
            stalled.push(body);
        }
        for i in 0..OTHERS {
            let mut body = ser.to_http_body(i);
            let got = drive(&mut body, 8).unwrap();
            assert_eq!(got, json::to_string(&i).into_bytes());
        }
        let expected = json::to_string(&payload);
        for (mut body, first) in stalled.into_iter().zip(held) {
            let mut got = first.to_vec();
            got.extend(drive(&mut body, 8).unwrap());
            assert_eq!(got, expected.as_bytes());
        }
    }

    struct DropFlag {
        flag: Arc<AtomicBool>,
        text: &'static str,
    }

    impl Serialize for DropFlag {
        fn begin(&self) -> Fragment<'_> {
            Fragment::Str(Cow::Borrowed(self.text))
        }
    }

    impl Drop for DropFlag {
        fn drop(&mut self) {
            self.flag.store(true, Ordering::SeqCst);
        }
    }

    fn wait_until_dropped(flag: &AtomicBool) {
        let deadline = Instant::now() + Duration::from_secs(5);
        while !flag.load(Ordering::SeqCst) {
            if Instant::now() >= deadline {
                panic!("value was not dropped");
            }
            thread::sleep(Duration::from_millis(1));
        }
    }

    #[test]
    fn dropping_a_body_drops_the_value() {
        let ser = BodySerializer::builder()
            .worker_count(1)
            .buffer_count(2)
            .buffer_size(8)
            .build();
        let live = Arc::new(AtomicBool::new(false));
        let mut body = ser.to_http_body(DropFlag {
            flag: Arc::clone(&live),
            text: "abcdefghijklmnopqrstuvwxyz",
        });
        let frame = poll_frame(&mut body).expect("frame").expect("chunk");
        assert!(!frame.into_data().unwrap().is_empty());
        assert!(
            !live.load(Ordering::SeqCst),
            "value dropped before the body"
        );
        drop(body);
        wait_until_dropped(&live);

        let never = Arc::new(AtomicBool::new(false));
        let body = ser.to_http_body(DropFlag {
            flag: Arc::clone(&never),
            text: "z",
        });
        drop(body);
        wait_until_dropped(&never);
    }

    struct PanicAfterStart;

    impl Serialize for PanicAfterStart {
        fn begin(&self) -> Fragment<'_> {
            panic!("boom");
        }
    }

    #[test]
    fn panic_then_another_body_on_the_same_worker() {
        let ser = BodySerializer::builder()
            .worker_count(1)
            .buffer_count(2)
            .buffer_size(32)
            .build();
        let mut body = ser.to_http_body(PanicAfterStart);
        match poll_frame(&mut body) {
            Some(Err(StreamError::SerializerStopped)) => {}
            other => panic!("expected SerializerStopped, got {other:?}"),
        }
        assert!(poll_frame(&mut body).is_none());
        let mut next = ser.to_http_body(7u32);
        assert_eq!(drive(&mut next, 32).unwrap(), b"7");
    }

    #[tokio::test(flavor = "current_thread")]
    async fn http_panic_mid_stream_omits_the_terminator() {
        struct Later;
        impl Serialize for Later {
            fn begin(&self) -> Fragment<'_> {
                struct Iter {
                    n: u8,
                }
                impl Seq for Iter {
                    fn next(&mut self) -> Option<&dyn Serialize> {
                        self.n += 1;
                        if self.n == 1 {
                            Some(&LONG)
                        } else {
                            panic!("mid-stream");
                        }
                    }
                }
                Fragment::Seq(Box::new(Iter { n: 0 }))
            }
        }
        static LONG: &str = "abcdefghijklmnopqrstuvwxyz0123456789";

        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}/", listener.local_addr().unwrap());
        let server = tokio::spawn(async move {
            let (mut sock, _) = listener.accept().await?;
            read_http(&mut sock).await
        });
        let ser = BodySerializer::builder()
            .worker_count(1)
            .buffer_count(2)
            .buffer_size(8)
            .build();
        let err = client()
            .post(&url)
            .json_stream_with(Later, &ser)
            .send()
            .await
            .expect_err("a mid-stream panic must fail the request");
        let chain = error_chain(&err);
        assert!(
            chain.contains("JSON serializer stopped"),
            "error chain: {chain}"
        );
        let server_result = tokio::time::timeout(Duration::from_secs(5), server)
            .await
            .expect("server timed out")
            .unwrap();
        assert!(
            server_result.is_err(),
            "server observed a finished chunked body"
        );
    }
}
