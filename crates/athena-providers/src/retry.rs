//! One bounded retry for a response which explicitly rejected a hosted request.
use reqwest::{header, RequestBuilder, Response, StatusCode};
use std::time::Duration;

pub(crate) async fn send(request: RequestBuilder) -> reqwest::Result<Response> {
    let repeat = request.try_clone();
    let response = request.send().await?;
    if response.status() == StatusCode::TOO_MANY_REQUESTS {
        let requested = response
            .headers()
            .get(header::RETRY_AFTER)
            .and_then(|h| h.to_str().ok())
            .and_then(|seconds| seconds.parse::<u64>().ok())
            .filter(|seconds| *seconds <= 2);
        if let (Some(request), Some(seconds)) = (repeat, requested) {
            drop(response);
            tokio::time::sleep(Duration::from_secs(seconds)).await;
            return request.send().await;
        }
    }
    Ok(response)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::network::build_client_with_timeout;
    use crate::vendor_fixture::{fixture, response};
    use athena_core::network::NetworkPolicy;
    use std::io::Write;

    #[tokio::test]
    async fn repeats_explicit_short_throttles_once_with_same_payload() {
        let (base, worker) = fixture(vec![
            Box::new(|mut socket| {
                write!(socket,"HTTP/1.1 429 Too Many Requests\r\nRetry-After: 0\r\nContent-Length: 0\r\nConnection: close\r\n\r\n").unwrap();
            }),
            response("200 OK", "application/json", "{}".to_owned()),
        ]);
        let body = serde_json::json!({"model":"fixture","stream":true});
        let client =
            build_client_with_timeout(&NetworkPolicy::default(), Duration::from_secs(2)).unwrap();
        assert_eq!(
            send(client.post(base).json(&body)).await.unwrap().status(),
            StatusCode::OK
        );
        let requests = worker.join().unwrap();
        assert_eq!(requests.len(), 2);
        assert!(requests.iter().all(|req| req.body == body));
    }
}
