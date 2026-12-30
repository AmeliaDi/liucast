//! Bounded loopback HTTP reception; no callback values enter error messages.
use crate::AuthError;
use std::{
    io::{Read, Write},
    net::TcpListener,
    sync::atomic::{AtomicBool, Ordering},
    time::{Duration, Instant},
};

const MAX_HEADERS: usize = 8192;

fn check(deadline: Instant, cancelled: &AtomicBool) -> Result<(), AuthError> {
    if cancelled.load(Ordering::Acquire) {
        return Err(AuthError::Cancelled);
    }
    if Instant::now() >= deadline {
        return Err(AuthError::Io(
            "timed out waiting for the OAuth redirect".into(),
        ));
    }
    Ok(())
}

fn pause(deadline: Instant, cancelled: &AtomicBool) -> Result<(), AuthError> {
    check(deadline, cancelled)?;
    std::thread::sleep(
        Duration::from_millis(5).min(deadline.saturating_duration_since(Instant::now())),
    );
    Ok(())
}

pub(super) fn wait(
    listener: &TcpListener,
    expected_state: &str,
    timeout: Duration,
    cancelled: &AtomicBool,
) -> Result<String, AuthError> {
    if expected_state.is_empty() || timeout.is_zero() || timeout > Duration::from_secs(300) {
        return Err(AuthError::InvalidConfig(
            "nonempty state and timeout above zero, at most 300 seconds required".into(),
        ));
    }
    let deadline = Instant::now() + timeout;
    listener
        .set_nonblocking(true)
        .map_err(|error| AuthError::Io(error.to_string()))?;
    let mut stream = loop {
        check(deadline, cancelled)?;
        match listener.accept() {
            Ok((stream, _)) => break stream,
            Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                pause(deadline, cancelled)?
            }
            Err(error) => return Err(AuthError::Io(error.to_string())),
        }
    };
    stream
        .set_nonblocking(true)
        .map_err(|error| AuthError::Io(error.to_string()))?;
    let mut request = Vec::with_capacity(1024);
    let mut buffer = [0; 1024];
    loop {
        check(deadline, cancelled)?;
        match stream.read(&mut buffer) {
            Ok(0) => {
                return Err(AuthError::InvalidConfig(
                    "incomplete OAuth callback headers".into(),
                ))
            }
            Ok(count) => {
                request.extend_from_slice(&buffer[..count]);
                if let Some(end) = request.windows(4).position(|bytes| bytes == b"\r\n\r\n") {
                    if end + 4 > MAX_HEADERS {
                        return Err(AuthError::InvalidConfig(
                            "OAuth callback headers exceed 8 KiB".into(),
                        ));
                    }
                    request.truncate(end + 4);
                    break;
                }
                if request.len() >= MAX_HEADERS {
                    return Err(AuthError::InvalidConfig(
                        "OAuth callback headers exceed 8 KiB".into(),
                    ));
                }
            }
            Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                pause(deadline, cancelled)?
            }
            Err(error) => return Err(AuthError::Io(error.to_string())),
        }
    }
    let result = parse(&request, expected_state);
    let (status, body) = if result.is_ok() {
        (
            "200 OK",
            "LiuCast: authorization received. You may close this tab.",
        )
    } else {
        (
            "400 Bad Request",
            "LiuCast: invalid or denied OAuth callback.",
        )
    };
    let reply = format!("HTTP/1.1 {status}\r\nContent-Type: text/plain; charset=utf-8\r\nContent-Length: {}\r\nCache-Control: no-store\r\nConnection: close\r\n\r\n{body}", body.len());
    let mut written = 0;
    while written < reply.len() {
        check(deadline, cancelled)?;
        match stream.write(&reply.as_bytes()[written..]) {
            Ok(0) => {
                return Err(AuthError::Io(
                    "OAuth callback reply connection closed".into(),
                ))
            }
            Ok(count) => written += count,
            Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                pause(deadline, cancelled)?
            }
            Err(error) => return Err(AuthError::Io(error.to_string())),
        }
    }
    check(deadline, cancelled)?;
    result
}

fn parse(request: &[u8], expected_state: &str) -> Result<String, AuthError> {
    let text = std::str::from_utf8(request)
        .map_err(|_| AuthError::InvalidConfig("OAuth callback is not UTF-8".into()))?;
    let first = text
        .split("\r\n")
        .next()
        .ok_or(AuthError::MissingField("request line"))?;
    let mut words = first.split_whitespace();
    if words.next() != Some("GET") {
        return Err(AuthError::InvalidConfig(
            "OAuth callback requires GET".into(),
        ));
    }
    let target = words
        .next()
        .ok_or(AuthError::MissingField("callback path"))?;
    if !matches!(words.next(), Some("HTTP/1.0" | "HTTP/1.1")) || words.next().is_some() {
        return Err(AuthError::InvalidConfig(
            "invalid OAuth callback request line".into(),
        ));
    }
    let (path, query) = target
        .split_once('?')
        .ok_or(AuthError::MissingField("callback query"))?;
    if path != "/callback" || query.contains('#') {
        return Err(AuthError::InvalidConfig(
            "unexpected OAuth callback path".into(),
        ));
    }
    let mut code = None;
    let mut state = None;
    let mut denied = None;
    for pair in query.split('&') {
        let (key, value) = pair
            .split_once('=')
            .ok_or_else(|| AuthError::InvalidConfig("invalid OAuth callback query".into()))?;
        let key = liucast_encoding::percent_decode(key)
            .map_err(|_| AuthError::InvalidConfig("invalid callback encoding".into()))?;
        let value = liucast_encoding::percent_decode(value)
            .map_err(|_| AuthError::InvalidConfig("invalid callback encoding".into()))?;
        let slot = match key.as_str() {
            "code" => &mut code,
            "state" => &mut state,
            "error" => &mut denied,
            _ => continue,
        };
        if slot.replace(value).is_some() {
            return Err(AuthError::InvalidConfig(
                "duplicate OAuth callback parameter".into(),
            ));
        }
    }
    if state.as_deref() != Some(expected_state) {
        return Err(AuthError::InvalidConfig(
            "OAuth state mismatch; possible CSRF".into(),
        ));
    }
    if denied.is_some() {
        return Err(AuthError::Http(
            "provider denied OAuth authorization".into(),
        ));
    }
    let code = code.ok_or(AuthError::MissingField("code"))?;
    if code.is_empty() || code.chars().any(char::is_control) {
        return Err(AuthError::InvalidConfig(
            "empty or invalid OAuth authorization code".into(),
        ));
    }
    Ok(code)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::LoopbackReceiver;

    fn request(target: &str) -> Vec<u8> {
        format!("GET {target} HTTP/1.1\r\nHost: localhost\r\n\r\n").into_bytes()
    }

    #[test]
    fn parser_validates_path_state_duplicates_and_denial_without_echoing_values() {
        assert_eq!(
            parse(&request("/callback?state=expected&code=a%2Bb"), "expected").unwrap(),
            "a+b"
        );
        for target in [
            "/other?state=expected&code=fixture-private",
            "/callback?state=wrong&code=fixture-private",
            "/callback?state=expected&state=expected&code=fixture-private",
            "/callback?state=expected&code=fixture-private&code=second",
            "/callback?state=expected&code=",
            "/callback?state=expected&code=%00",
            "/callback?state=expected&code=%ZZ",
            "/callback?state=expected&error=fixture-private",
        ] {
            let error = parse(&request(target), "expected").unwrap_err().to_string();
            assert!(!error.contains("fixture-private"));
        }
        assert!(parse(
            b"POST /callback?state=expected&code=a HTTP/1.1\r\n\r\n",
            "expected"
        )
        .is_err());
    }

    #[test]
    fn valid_fragmented_callback_returns_exact_http_length_without_code() {
        let receiver = LoopbackReceiver::bind().unwrap();
        let address = receiver.listener.local_addr().unwrap();
        let client = std::thread::spawn(move || {
            let mut stream = std::net::TcpStream::connect(address).unwrap();
            stream
                .set_read_timeout(Some(Duration::from_secs(2)))
                .unwrap();
            stream
                .write_all(b"GET /callback?state=expected&code=fixture-private HTTP/1.1\r\n")
                .unwrap();
            stream.write_all(b"Host: localhost\r\n\r\n").unwrap();
            let mut reply = String::new();
            stream.read_to_string(&mut reply).unwrap();
            reply
        });
        assert_eq!(
            receiver
                .wait_for_code("expected", Duration::from_secs(1))
                .unwrap(),
            "fixture-private"
        );
        let reply = client.join().unwrap();
        let (headers, body) = reply.split_once("\r\n\r\n").unwrap();
        assert!(headers.starts_with("HTTP/1.1 200 OK"));
        assert!(headers.contains(&format!("Content-Length: {}", body.len())));
        assert!(headers.contains("Cache-Control: no-store"));
        assert!(!reply.contains("fixture-private"));
    }

    #[test]
    fn cancellation_works_before_accept_and_during_incomplete_headers() {
        let receiver = LoopbackReceiver::bind().unwrap();
        assert!(matches!(
            receiver.wait_for_code_cancellable(
                "state",
                Duration::from_secs(1),
                &AtomicBool::new(true)
            ),
            Err(AuthError::Cancelled)
        ));
        let address = receiver.listener.local_addr().unwrap();
        let mut stream = std::net::TcpStream::connect(address).unwrap();
        stream
            .write_all(b"GET /callback?state=state HTTP/1.1\r\n")
            .unwrap();
        let cancelled = std::sync::Arc::new(AtomicBool::new(false));
        let flag = cancelled.clone();
        let worker = std::thread::spawn(move || {
            receiver.wait_for_code_cancellable("state", Duration::from_secs(2), &flag)
        });
        std::thread::sleep(Duration::from_millis(30));
        assert!(!worker.is_finished());
        let start = Instant::now();
        cancelled.store(true, Ordering::Release);
        assert!(matches!(worker.join().unwrap(), Err(AuthError::Cancelled)));
        assert!(start.elapsed() < Duration::from_millis(500));
    }

    #[test]
    fn silent_connections_and_excessive_headers_are_bounded() {
        let receiver = LoopbackReceiver::bind().unwrap();
        let _silent =
            std::net::TcpStream::connect(receiver.listener.local_addr().unwrap()).unwrap();
        assert!(matches!(
            receiver.wait_for_code("state", Duration::from_millis(40)),
            Err(AuthError::Io(_))
        ));
        let receiver = LoopbackReceiver::bind().unwrap();
        let mut stream =
            std::net::TcpStream::connect(receiver.listener.local_addr().unwrap()).unwrap();
        stream.write_all(&vec![b'a'; MAX_HEADERS + 1]).unwrap();
        let error = receiver
            .wait_for_code("state", Duration::from_secs(1))
            .unwrap_err();
        assert!(error.to_string().contains("8 KiB"));
    }
}
