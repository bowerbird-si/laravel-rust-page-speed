//! Stream-safe, bounded HTTP response body reading with lossless payload replay.

use std::pin::Pin;
use std::task::{Context, Poll};

use http_body::Body as _;
use http_body::Frame;
use http_body_util::BodyExt as _;
use laravel::axum::body::{Body, Bytes};
use laravel::axum::http::response::Parts;
use laravel::http::{HeaderMap, HeaderValue, Response, header};

/// Result of attempting to read a response body within a strict byte limit.
pub(crate) enum ReadOutcome {
    /// Entire body was read cleanly with no trailers and within `max_bytes`.
    Buffered(Vec<u8>),
    /// Body was streamed (`exact()` unknown), exceeded `max_bytes`, or contained a trailer frame.
    /// The returned body coalesces buffered data and preserves the stopping frame and stream tail.
    Passthrough(Body),
}

/// Rebuilds a Laravel [`Response`] from HTTP `parts` and `body`.
pub(crate) fn rebuild_response(parts: Parts, body: Body) -> Response {
    Response::from_http(laravel::axum::http::Response::from_parts(parts, body))
}

/// Polls only bodies with an exact size hint within `max_bytes`, including exact-size streams.
/// On overflow or trailers, replays the buffered bytes as a single data frame, then the
/// stopping frame and the unpolled tail. A read error during buffering returns a Laravel error.
pub(crate) async fn read_bounded(body: Body, max_bytes: u64) -> laravel::Result<ReadOutcome> {
    if !body.size_hint().exact().is_some_and(|size| size <= max_bytes) {
        return Ok(ReadOutcome::Passthrough(body));
    }

    let limit = usize::try_from(max_bytes).unwrap_or(usize::MAX);
    let mut replay = ReplayBody {
        data: Vec::new(),
        frame: None,
        rest: Some(body),
    };

    while let Some(mut body) = replay.rest.take() {
        let next = body.frame().await;
        replay.rest = Some(body);

        match next {
            Some(Ok(frame)) => {
                let data = match frame.into_data() {
                    Ok(data) => data,
                    Err(non_data) => {
                        replay.frame = Some(non_data);
                        break;
                    }
                };
                if replay.data.len().saturating_add(data.len()) > limit {
                    replay.frame = Some(Frame::data(data));
                    break;
                }
                replay.data.extend_from_slice(&data);
            }
            Some(Err(_)) => {
                return Err(laravel::Error::msg("failed to read response body"));
            }
            None => {
                replay.rest = None;
            }
        }
    }

    if replay.rest.is_none() && replay.frame.is_none() {
        Ok(ReadOutcome::Buffered(std::mem::take(&mut replay.data)))
    } else {
        Ok(ReadOutcome::Passthrough(Body::new(replay)))
    }
}

/// Updates `Content-Length` if already present or when `always_set` is `true`.
pub(crate) fn set_content_length(
    headers: &mut HeaderMap,
    new_len: usize,
    always_set: bool,
) -> laravel::Result<()> {
    if always_set || headers.contains_key(header::CONTENT_LENGTH) {
        let value = HeaderValue::from_str(&new_len.to_string())
            .map_err(|_| laravel::Error::msg("invalid content-length header"))?;
        headers.insert(header::CONTENT_LENGTH, value);
    }
    Ok(())
}

/// Replays already-read bytes, the stopping frame, and any remaining body stream.
struct ReplayBody {
    data: Vec<u8>,
    frame: Option<Frame<Bytes>>,
    rest: Option<Body>,
}

impl http_body::Body for ReplayBody {
    type Data = Bytes;
    type Error = <Body as http_body::Body>::Error;

    fn poll_frame(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
    ) -> Poll<Option<Result<Frame<Self::Data>, Self::Error>>> {
        let this = self.get_mut();

        if !this.data.is_empty() {
            let chunk = std::mem::take(&mut this.data);
            return Poll::Ready(Some(Ok(Frame::data(Bytes::from(chunk)))));
        }

        if let Some(frame) = this.frame.take() {
            return Poll::Ready(Some(Ok(frame)));
        }

        match this.rest.as_mut() {
            Some(rest) => Pin::new(rest).poll_frame(cx),
            None => Poll::Ready(None),
        }
    }
}

#[cfg(test)]
mod tests {
    #![allow(
        clippy::unwrap_used,
        clippy::expect_used,
        reason = "assert test setup and frames"
    )]

    use super::*;
    use std::collections::VecDeque;
    use std::io;

    struct ExactBody(VecDeque<io::Result<Frame<Bytes>>>);

    impl http_body::Body for ExactBody {
        type Data = Bytes;
        type Error = io::Error;

        fn poll_frame(
            mut self: Pin<&mut Self>,
            _: &mut Context<'_>,
        ) -> Poll<Option<io::Result<Frame<Bytes>>>> {
            Poll::Ready(self.0.pop_front())
        }

        fn size_hint(&self) -> http_body::SizeHint {
            http_body::SizeHint::with_exact(2)
        }
    }

    fn data(byte: &'static [u8]) -> io::Result<Frame<Bytes>> {
        Ok(Frame::data(Bytes::from_static(byte)))
    }

    fn upstream_error() -> io::Result<Frame<Bytes>> {
        Err(io::Error::other("upstream failed"))
    }

    #[tokio::test]
    async fn replay_coalesces_data_and_preserves_exact_trailers_and_tail_error() {
        let mut trailers = HeaderMap::new();
        trailers.append("x-digest", HeaderValue::from_static("first"));
        trailers.append("x-digest", HeaderValue::from_bytes(b"\xff").unwrap());
        trailers.insert("x-check", HeaderValue::from_static("ok"));

        let body = Body::new(ExactBody(VecDeque::from([
            data(b"a"),
            data(b"b"),
            Ok(Frame::trailers(trailers.clone())),
            upstream_error(),
        ])));
        let ReadOutcome::Passthrough(mut replay) = read_bounded(body, 2).await.unwrap() else {
            panic!("trailers should trigger passthrough");
        };

        assert_eq!(
            replay.frame().await.unwrap().unwrap().into_data().unwrap(),
            b"ab"[..]
        );
        assert_eq!(
            replay.frame().await.unwrap().unwrap().into_trailers().unwrap(),
            trailers
        );
        assert_eq!(
            replay.frame().await.unwrap().unwrap_err().to_string(),
            "upstream failed"
        );
        assert!(replay.frame().await.is_none());
    }

    #[tokio::test]
    async fn upstream_error_while_buffering_is_returned_as_a_laravel_error() {
        let body = Body::new(ExactBody(VecDeque::from([data(b"a"), upstream_error()])));
        let Err(error) = read_bounded(body, 2).await else {
            panic!("buffering should fail on the upstream error");
        };
        assert_eq!(error.to_string(), "failed to read response body");
    }
}
