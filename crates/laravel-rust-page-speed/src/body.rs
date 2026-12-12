//! Stream-safe, bounded HTTP response body reading with lossless frame replay.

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
    /// The returned `Body` preserves every byte and frame untouched.
    Passthrough(Body),
}

/// Rebuilds a Laravel [`Response`] from HTTP `parts` and `body`.
pub(crate) fn rebuild_response(parts: Parts, body: Body) -> Response {
    Response::from_http(laravel::axum::http::Response::from_parts(parts, body))
}

/// Reads `body` into memory ONLY if its exact size is known and does not exceed `max_bytes`,
/// checking every frame against `max_bytes` and bailing out with lossless replay on overflow or
/// trailers.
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
