// End-to-end through the real Swift URLSession bridge. Every destination, including
// the redirect target, is an ephemeral listener owned by the current test.
use super::*;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::time::Instant;

const MODEL: &str = "fixture/whisper-small:1";
const WAIT: Duration = Duration::from_secs(3);

fn listen() -> TcpListener {
    let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
    listener.set_nonblocking(true).unwrap();
    listener
}

fn accept(listener: &TcpListener) -> TcpStream {
    let deadline = Instant::now() + WAIT;
    loop {
        match listener.accept() {
            Ok((stream, peer)) => {
                assert!(peer.ip().is_loopback());
                stream.set_nonblocking(false).unwrap();
                stream.set_read_timeout(Some(WAIT)).unwrap();
                stream.set_write_timeout(Some(WAIT)).unwrap();
                return stream;
            }
            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock && Instant::now() < deadline => {
                std::thread::sleep(Duration::from_millis(5));
            }
            Err(e) => panic!("no local upload: {e}"),
        }
    }
}

fn tone() -> Vec<f32> {
    [0., 0.5, 1., 0.5, 0., -0.5, -1., -0.5].repeat(200)
}

fn check_request(stream: &mut TcpStream, trailing_silence: usize) {
    let mut reader = BufReader::new(stream);
    let mut headers = String::new();
    while !headers.ends_with("\r\n\r\n") {
        assert!(reader.read_line(&mut headers).unwrap() > 0 && headers.len() < 16384);
    }
    assert!(headers.starts_with("POST /v1/audio/transcriptions HTTP/1.1\r\n"));
    let header = |name: &str| {
        headers
            .lines()
            .filter_map(|line| line.split_once(':'))
            .find(|(k, _)| k.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.trim())
    };
    assert_eq!(header("Authorization"), None);
    assert_eq!(header("Cookie"), None);
    let boundary = header("Content-Type")
        .unwrap()
        .strip_prefix("multipart/form-data; boundary=")
        .unwrap();
    let len: usize = header("Content-Length").unwrap().parse().unwrap();
    assert!(len < 32768);
    let mut body = vec![0; len];
    reader.read_exact(&mut body).unwrap();

    // Check the *entire* payload, including the exact 100 ms synthetic waveform.
    // No other fields, samples, paths, or trailing bytes are expected.
    let prefix = format!(
        "--{boundary}\r\nContent-Disposition: form-data; name=\"model\"\r\n\r\n{MODEL}\r\n\
         --{boundary}\r\nContent-Disposition: form-data; name=\"language\"\r\n\r\nja\r\n\
         --{boundary}\r\nContent-Disposition: form-data; name=\"file\"; filename=\"speech.wav\"\r\n\
         Content-Type: audio/wav\r\n\r\n"
    );
    let end = format!("\r\n--{boundary}--\r\n");
    let wav = body
        .strip_prefix(prefix.as_bytes())
        .unwrap()
        .strip_suffix(end.as_bytes())
        .unwrap();
    let samples_len = 3200 + trailing_silence * 2;
    assert_eq!(wav.len(), 44 + samples_len);
    assert_eq!(&wav[..4], b"RIFF");
    assert_eq!(&wav[4..8], &(samples_len as u32 + 36).to_le_bytes());
    assert_eq!(&wav[8..16], b"WAVEfmt ");
    assert_eq!(&wav[16..24], &[16, 0, 0, 0, 1, 0, 1, 0]);
    assert_eq!(&wav[24..28], &16000u32.to_le_bytes());
    assert_eq!(&wav[28..32], &32000u32.to_le_bytes());
    assert_eq!(&wav[32..40], b"\x02\0\x10\0data");
    assert_eq!(&wav[40..44], &(samples_len as u32).to_le_bytes());
    let period = [0i16, 16384, 32767, 16384, 0, -16384, -32767, -16384];
    for (i, bytes) in wav[44..44 + 3200].chunks_exact(2).enumerate() {
        assert_eq!(bytes, period[i % period.len()].to_le_bytes());
    }
    assert!(wav[44 + 3200..].iter().all(|x| *x == 0));
}

struct Upload {
    stream: TcpStream,
    stop: Arc<AtomicBool>,
    result: mpsc::Receiver<Result<String, &'static str>>,
}

impl Upload {
    fn start() -> Self {
        let server = listen();
        let base = format!("http://{}/v1/", server.local_addr().unwrap());
        let service = AudioService::new(&base, MODEL, "").unwrap();
        let stop = Arc::new(AtomicBool::new(false));
        let cancelled = stop.clone();
        let (tx, result) = mpsc::channel();
        std::thread::spawn(move || {
            let _ = tx.send(service.recognize(&tone(), "ja", &cancelled));
        });
        let mut stream = accept(&server);
        check_request(&mut stream, 0);
        Self {
            stream,
            stop,
            result,
        }
    }

    fn respond(mut self, status: &str, extra: &str, body: &str) -> Result<String, &'static str> {
        write!(self.stream, "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n{extra}\r\n{body}", body.len()).unwrap();
        drop(self.stream);
        self.result.recv_timeout(WAIT).unwrap()
    }
}

#[test]
fn swift_uploads_only_tone_and_reads_utf8_text() {
    let result = Upload::start().respond("200 OK", "", r#"{"text":"  テスト。  "}"#);
    assert_eq!(result.unwrap(), "テスト。");
}

#[test]
fn swift_rejects_unauthorized_and_unexpected_json() {
    let reason = Upload::start()
        .respond("401 Unauthorized", "", r#"{"text":"discard"}"#)
        .unwrap_err();
    assert!(reason.contains("拒绝访问"));
    let reason = Upload::start()
        .respond("200 OK", "", r#"{"text":null}"#)
        .unwrap_err();
    assert!(reason.contains("JSON text"));
}

#[test]
fn swift_never_forwards_audio_on_redirect() {
    let destination = listen();
    let location = format!(
        "Location: http://{}/other\r\n",
        destination.local_addr().unwrap()
    );
    let reason = Upload::start()
        .respond("307 Temporary Redirect", &location, "")
        .unwrap_err();
    assert!(reason.contains("拒绝跳转"));
    assert_eq!(
        destination.accept().unwrap_err().kind(),
        std::io::ErrorKind::WouldBlock
    );
}

#[test]
fn swift_cancel_returns_while_server_is_still_silent() {
    let upload = Upload::start();
    let started = Instant::now();
    upload.stop.store(true, Ordering::Release);
    let reply = upload
        .result
        .recv_timeout(Duration::from_secs(2))
        .expect("cancel did not interrupt the request");
    assert!(reply.is_err());
    eprintln!("In-flight URLSession cancellation: {:?}", started.elapsed());
    drop(upload.stream);
}

#[test]
fn destination_and_model_validation_before_upload() {
    let endpoint = "http://127.0.0.1:8080/v1/audio/transcriptions";
    assert_eq!(
        AudioService::new(endpoint, MODEL, "").unwrap().endpoint,
        endpoint
    );
    for address in [
        "http://0.0.0.0",
        "http://127.0.0.1/?q=1",
        "http://127.0.0.1/#part",
        "http://127.0.0.1/a b",
    ] {
        assert!(AudioService::new(address, MODEL, "").is_err());
    }
    for model in ["", "../bad", "a//b", "x\r\ny", "not a model", "a:"] {
        assert!(AudioService::new(endpoint, model, "").is_err());
    }
}

struct ErrorSink(mpsc::Sender<String>);

impl AsrSink for ErrorSink {
    fn partial(&self, _: &str) {
        panic!("unexpected partial result");
    }
    fn final_result(&self, _: &str) {
        panic!("unexpected final result");
    }
    fn asr_error(&self, err: &AsrError) {
        self.0.send(err.to_string()).unwrap();
    }
}

// Keep the PCM producer open. Without stop propagation, a 401 leaves the
// segmenter waiting for new audio, or a full queue keeps sending old segments.
fn run_failure_test(overflow: bool) {
    let server = listen();
    let base = format!("http://{}/v1", server.local_addr().unwrap());
    let service = Arc::new(AudioService::new(&base, MODEL, "").unwrap());
    let stop = Arc::new(AtomicBool::new(false));
    let cancelled = stop.clone();
    let (input, samples) = mpsc::channel();
    let (tx, errors) = mpsc::channel();
    let (finish, done) = mpsc::channel();
    let worker = std::thread::spawn(move || {
        run(
            service,
            "ja".into(),
            samples,
            Arc::new(ErrorSink(tx)),
            cancelled,
        );
        let _ = finish.send(());
    });

    let mut segment = tone();
    segment.extend(vec![0.; 12800]); // 800 ms causes a real VAD boundary.
    input.send(segment.clone()).unwrap();
    let mut stream = accept(&server);
    check_request(&mut stream, 12800);
    input.send(segment.clone()).unwrap();
    input.send(segment.clone()).unwrap();
    let expected = if overflow {
        input.send(segment).unwrap();
        "跟不上"
    } else {
        stream
            .write_all(
                b"HTTP/1.1 401 Unauthorized\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
            )
            .unwrap();
        "拒绝访问"
    };

    done.recv_timeout(WAIT)
        .expect("the audio worker did not stop");
    worker.join().unwrap();
    assert!(stop.load(Ordering::Acquire));
    assert!(errors.recv().unwrap().contains(expected));
    assert!(errors.try_recv().is_err());
    assert_eq!(
        server.accept().unwrap_err().kind(),
        std::io::ErrorKind::WouldBlock
    );
    drop((stream, input));
}

#[test]
fn unauthorized_stops_worker_and_discards_queued_audio() {
    run_failure_test(false);
}

#[test]
fn queue_overflow_cancels_silent_server_and_discards_queued_audio() {
    run_failure_test(true);
}
