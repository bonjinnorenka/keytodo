//! AWS Signature Version 4 (Authorizationヘッダー方式)。

use hmac::{Hmac, KeyInit, Mac};
use jiff::{Timestamp, tz::TimeZone};
use sha2::{Digest, Sha256};

use crate::Credentials;

pub(crate) struct SigningRequest<'a> {
    pub method: &'a str,
    /// 既定以外のポートを含む、Hostヘッダーと同じ値。
    pub host: &'a str,
    /// URIエンコード済みのパス。
    pub path: &'a str,
    /// エンコード・ソート済みのクエリ文字列。
    pub query: &'a str,
    /// 追加で署名するヘッダー。名前は小文字。
    pub headers: Vec<(&'static str, String)>,
    pub body: &'a [u8],
}

/// 送信すべき全ヘッダー(host以外)を返す。
pub(crate) fn sign(
    request: SigningRequest<'_>,
    credentials: &Credentials,
    region: &str,
    now: Timestamp,
) -> Vec<(&'static str, String)> {
    let datetime = now
        .to_zoned(TimeZone::UTC)
        .strftime("%Y%m%dT%H%M%SZ")
        .to_string();
    let date = &datetime[..8];
    let payload_hash = hex::encode(Sha256::digest(request.body));

    let mut headers = request.headers;
    headers.push(("x-amz-content-sha256", payload_hash.clone()));
    headers.push(("x-amz-date", datetime.clone()));
    if let Some(token) = &credentials.session_token {
        headers.push(("x-amz-security-token", token.clone()));
    }

    let mut signed: Vec<(&str, &str)> = headers.iter().map(|(k, v)| (*k, v.trim())).collect();
    signed.push(("host", request.host));
    signed.sort_unstable();
    let signed_names = signed.iter().map(|(k, _)| *k).collect::<Vec<_>>().join(";");
    let canonical_headers: String = signed.iter().map(|(k, v)| format!("{k}:{v}\n")).collect();

    let canonical_request = format!(
        "{}\n{}\n{}\n{canonical_headers}\n{signed_names}\n{payload_hash}",
        request.method, request.path, request.query
    );
    let scope = format!("{date}/{region}/s3/aws4_request");
    let string_to_sign = format!(
        "AWS4-HMAC-SHA256\n{datetime}\n{scope}\n{}",
        hex::encode(Sha256::digest(canonical_request))
    );

    let secret = format!("AWS4{}", credentials.secret_access_key);
    let key = [date, region, "s3", "aws4_request"]
        .iter()
        .fold(secret.into_bytes(), |key, part| hmac(&key, part));
    let signature = hex::encode(hmac(&key, &string_to_sign));

    headers.push((
        "authorization",
        format!(
            "AWS4-HMAC-SHA256 Credential={}/{scope},SignedHeaders={signed_names},Signature={signature}",
            credentials.access_key_id
        ),
    ));
    headers
}

fn hmac(key: &[u8], message: &str) -> Vec<u8> {
    let mut mac = Hmac::<Sha256>::new_from_slice(key).expect("HMAC accepts keys of any length");
    mac.update(message.as_bytes());
    mac.finalize().into_bytes().to_vec()
}

/// 非予約文字以外をすべてパーセントエンコードする。
pub(crate) fn uri_encode(value: &str, keep_slash: bool) -> String {
    use std::fmt::Write;

    let mut encoded = String::with_capacity(value.len());
    for byte in value.bytes() {
        if byte.is_ascii_alphanumeric() || b"-._~".contains(&byte) || (keep_slash && byte == b'/') {
            encoded.push(byte.into());
        } else {
            write!(encoded, "%{byte:02X}").expect("writing to a String cannot fail");
        }
    }
    encoded
}

#[cfg(test)]
mod tests {
    use super::*;

    fn signature(request: SigningRequest<'_>) -> String {
        // AWSの公式ドキュメントに掲載されている例示用の認証情報。
        let credentials = Credentials {
            access_key_id: "AKIAIOSFODNN7EXAMPLE".into(),
            secret_access_key: "wJalrXUtnFEMI/K7MDENG/bPxRfiCYEXAMPLEKEY".into(),
            session_token: None,
        };
        let now = "2013-05-24T00:00:00Z".parse().unwrap();
        let headers = sign(request, &credentials, "us-east-1", now);
        let (_, authorization) = headers.last().unwrap();
        authorization.rsplit_once('=').unwrap().1.to_string()
    }

    // https://docs.aws.amazon.com/AmazonS3/latest/API/sig-v4-header-based-auth.html
    #[test]
    fn matches_the_aws_get_object_example() {
        let signature = signature(SigningRequest {
            method: "GET",
            host: "examplebucket.s3.amazonaws.com",
            path: "/test.txt",
            query: "",
            headers: vec![("range", "bytes=0-9".into())],
            body: b"",
        });
        assert_eq!(
            signature,
            "f0e8bdb87c964420e857bd35b5d6ed310bd44f0170aba48dd91039c6036bdb41"
        );
    }

    #[test]
    fn matches_the_aws_list_objects_example() {
        let signature = signature(SigningRequest {
            method: "GET",
            host: "examplebucket.s3.amazonaws.com",
            path: "/",
            query: "max-keys=2&prefix=J",
            headers: vec![],
            body: b"",
        });
        assert_eq!(
            signature,
            "34b48302e7b5fa45bde8084f4b7868a86f0a534bc59db6670ed5711ef69dc6f7"
        );
    }

    #[test]
    fn encodes_everything_except_unreserved_characters() {
        assert_eq!(uri_encode("a/b ~.-_+あ", true), "a/b%20~.-_%2B%E3%81%82");
        assert_eq!(uri_encode("a/b", false), "a%2Fb");
    }
}
