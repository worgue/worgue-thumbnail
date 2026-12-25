//! axum の応答 (feature `axum`)。

use axum::http::header::{CACHE_CONTROL, CONTENT_TYPE, ETAG, IF_NONE_MATCH};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};

use crate::Thumbnail;

/// サムネイルを応答にする。
///
/// 要求の `If-None-Match` が ETag と一致すれば、本文なしの 304 を返す。
/// `cache_control` はアプリが決める (認証の内側の画像なら `private, ...`)。
pub fn response(
    thumbnail: Thumbnail,
    request_headers: &HeaderMap,
    cache_control: &str,
) -> Response {
    let headers = [
        (ETAG, thumbnail.etag.clone()),
        (CACHE_CONTROL, cache_control.to_string()),
    ];
    if matches(request_headers, &thumbnail.etag) {
        return (StatusCode::NOT_MODIFIED, headers).into_response();
    }
    (
        headers,
        [(CONTENT_TYPE, Thumbnail::CONTENT_TYPE)],
        thumbnail.bytes,
    )
        .into_response()
}

fn matches(request_headers: &HeaderMap, etag: &str) -> bool {
    request_headers
        .get_all(IF_NONE_MATCH)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .flat_map(|v| v.split(','))
        .map(|v| v.trim().trim_start_matches("W/"))
        .any(|v| v == "*" || v == etag)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn thumbnail() -> Thumbnail {
        Thumbnail {
            bytes: vec![1, 2, 3],
            key: "k".into(),
            etag: "\"abc\"".into(),
            created: false,
        }
    }

    fn request(value: Option<&str>) -> HeaderMap {
        let mut headers = HeaderMap::new();
        if let Some(value) = value {
            headers.insert(IF_NONE_MATCH, value.parse().unwrap());
        }
        headers
    }

    #[test]
    fn etag_が一致すれば_304() {
        for value in ["\"abc\"", "W/\"abc\"", "\"x\", \"abc\"", "*"] {
            let res = response(thumbnail(), &request(Some(value)), "private");
            assert_eq!(res.status(), StatusCode::NOT_MODIFIED, "{value}");
            assert_eq!(res.headers()[ETAG], "\"abc\"");
        }
    }

    #[test]
    fn 一致しなければ本文を返す() {
        for value in [None, Some("\"other\"")] {
            let res = response(thumbnail(), &request(value), "private, max-age=60");
            assert_eq!(res.status(), StatusCode::OK);
            assert_eq!(res.headers()[CONTENT_TYPE], "image/jpeg");
            assert_eq!(res.headers()[CACHE_CONTROL], "private, max-age=60");
            assert_eq!(res.headers()[ETAG], "\"abc\"");
        }
    }
}
