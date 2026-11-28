//! Streaming body behavior, `SendSerialize`, and loopback HTTP framing.
//!
//! Run: `cargo test -p midiserde --features full --test reqwest`

#[cfg(not(all(feature = "reqwest", feature = "macros")))]
#[test]
fn reqwest_streaming_disabled() {}

#[cfg(all(feature = "reqwest", feature = "macros"))]
mod enabled {
    use std::borrow::Cow;
    use std::collections::BTreeMap;
    use std::io;
    use std::marker::PhantomData;
    use std::pin::Pin;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::Arc;
    use std::task::{Context, Poll, Waker};
    use std::time::Duration;

    use http_body::Body as _;
    use miniserde::ser::{Fragment, Serialize};
    use midiserde::reqwest::{
        serialized_len, BodySerializer, JsonBody, RequestBuilderExt, StreamError,
    };
    use midiserde::{json, AssertSend, SendSerialize, Shared};
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::{TcpListener, TcpStream};

    // `Waker::noop` is 1.85. These tests build only with `reqwest`, which needs it.
    #[allow(clippy::incompatible_msrv)]
    fn poll_frame<T>(
        body: &mut JsonBody<T>,
    ) -> Poll<Option<Result<http_body::Frame<bytes::Bytes>, StreamError>>>
    where
        T: SendSerialize + Send + Sync,
    {
        let waker = Waker::noop();
        let mut cx = Context::from_waker(waker);
        Pin::new(&mut *body).poll_frame(&mut cx)
    }

    fn drive<T>(body: &mut JsonBody<T>, buffer_size: usize) -> Result<Vec<u8>, StreamError>
    where
        T: SendSerialize + Send + Sync,
    {
        let mut out = Vec::new();
        loop {
            match poll_frame(body) {
                Poll::Pending => panic!("pending with no frames held"),
                Poll::Ready(None) => return Ok(out),
                Poll::Ready(Some(Err(err))) => return Err(err),
                Poll::Ready(Some(Ok(frame))) => {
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
        T: Serialize + SendSerialize + Send + Sync + 'static,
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
        assert!(matches!(poll_frame(&mut body), Poll::Ready(None)));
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
        #[mini(stream)]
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
        #[mini(stream)]
        struct City {
            city: String,
        }
        #[derive(Clone, midiserde::Serialize)]
        #[mini(stream)]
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
        #[mini(stream)]
        struct SkipParam<T> {
            #[mini(skip_serializing)]
            _skip: PhantomData<T>,
            n: u32,
        }
        fn require<T: SendSerialize>() {}
        require::<SkipParam<NotSendSerialize>>();
        assert_streamed(SkipParam::<NotSendSerialize> {
            _skip: PhantomData,
            n: 4,
        });
    }

    struct NotSendSerialize;
    impl Serialize for NotSendSerialize {
        fn begin(&self) -> Fragment<'_> {
            Fragment::Null
        }
    }

    mod hidden {
        pub struct Secret(pub u8);
        impl miniserde::Serialize for Secret {
            fn begin(&self) -> miniserde::ser::Fragment<'_> {
                miniserde::ser::Fragment::U64(u64::from(self.0))
            }
        }
    }

    #[test]
    fn assert_send_field_enables_streaming() {
        #[derive(midiserde::Serialize)]
        #[mini(stream)]
        struct Wrap {
            secret: AssertSend<hidden::Secret>,
            n: u32,
        }
        let value = Wrap {
            secret: unsafe { AssertSend::new(hidden::Secret(1)) },
            n: 2,
        };
        let expected = json::to_string(&value);
        assert_eq!(serialized_len(&value), expected.len() as u64);
        let mut body = BodySerializer::builder()
            .buffer_count(1)
            .buffer_size(1)
            .build()
            .to_http_body(value);
        assert_eq!(drive(&mut body, 1).unwrap(), expected.as_bytes());
    }

    mod order {
        use std::borrow::Cow;
        use miniserde::ser::{Fragment, Map, Serialize};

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
        use std::rc::Rc;
        use miniserde::ser::{Fragment, Seq, Serialize};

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
    fn with_map_order_and_rc_iterator_cross_thread() {
        #[derive(Clone, midiserde::Serialize)]
        #[mini(stream)]
        struct Ordered {
            #[mini(with = "order")]
            field: u8,
        }
        #[derive(midiserde::Serialize)]
        #[mini(stream)]
        struct HoldingRc {
            #[mini(with = "rcseq")]
            n: u8,
        }
        let ordered = json::to_string(&Ordered { field: 0 });
        assert_eq!(ordered, r#"{"field":{"z":1,"a":2}}"#);
        assert_streamed(Ordered { field: 0 });

        let rc_json = json::to_string(&HoldingRc { n: 0 });
        assert_eq!(rc_json, r#"{"n":[7]}"#);
        let mut body = BodySerializer::builder()
            .buffer_count(1)
            .buffer_size(1)
            .build()
            .to_http_body(HoldingRc { n: 0 });
        let mut out = Vec::new();
        loop {
            match poll_frame(&mut body) {
                Poll::Ready(Some(Ok(frame))) => {
                    out.extend_from_slice(&frame.into_data().unwrap());
                    if out.contains(&b'[') {
                        break;
                    }
                }
                other => panic!("adapter should start on this thread, got {other:?}"),
            }
        }
        let joined = std::thread::spawn(move || {
            let mut body = body;
            let rest = drive(&mut body, 1).unwrap();
            out.extend_from_slice(&rest);
            out
        })
        .join()
        .unwrap();
        assert_eq!(joined, rc_json.as_bytes());
    }

    #[cfg(feature = "base64")]
    #[test]
    fn base64_adapter_matches() {
        #[derive(Clone, midiserde::Serialize)]
        #[mini(stream)]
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
        #[mini(stream)]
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
        #[mini(stream)]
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
    unsafe impl SendSerialize for Flip {}

    struct Bomb;
    impl Serialize for Bomb {
        fn begin(&self) -> Fragment<'_> {
            panic!("must not serialize a failed builder");
        }
    }
    unsafe impl SendSerialize for Bomb {}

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
        assert_eq!(err.expected(), 7);
        assert_eq!(err.actual(), 4);

        let overflow = BodySerializer::builder()
            .buffer_count(1)
            .buffer_size(32)
            .build();
        let mut body = overflow.to_sized_http_body(Flip {
            long: AtomicBool::new(false),
        });
        let err = drive(&mut body, 32).unwrap_err();
        assert_eq!(err.expected(), 4);
        assert_eq!(err.actual(), 7);

        let boundary = BodySerializer::builder()
            .buffer_count(1)
            .buffer_size(4)
            .build();
        let mut body = boundary.to_sized_http_body(Flip {
            long: AtomicBool::new(false),
        });
        match poll_frame(&mut body) {
            Poll::Ready(Some(Err(err))) => {
                assert_eq!(err.expected(), 4);
                assert_eq!(err.actual(), 4);
                assert!(body.is_end_stream());
            }
            other => panic!("exact-boundary mismatch should fail on the first chunk, got {other:?}"),
        }
        assert!(matches!(poll_frame(&mut body), Poll::Ready(None)));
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
                    return Err(io::Error::new(io::ErrorKind::UnexpectedEof, "eof in headers"));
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
                    let size = usize::from_str_radix(line.split(';').next().unwrap_or("").trim(), 16)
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
    #[mini(stream)]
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
        client().post(&url).json_stream(sample()).send().await.unwrap();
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
}
