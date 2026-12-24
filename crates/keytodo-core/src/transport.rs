//! 署名済みのリクエストを1回送り、ステータスと本文を受け取る。
//!
//! どちらの実装もリダイレクトに追従しない。署名はホストとパスに結び付くうえ、追従すると
//! 書き込まれていないのに成功と判断することがある。エラーの文言にはURLを含めない。
//! パスはタスク名等を復元できるObject Keyであるため。

use std::time::Duration;

use reqwest::{Method, StatusCode};

pub(crate) type BoxError = Box<dyn std::error::Error + Send + Sync>;

pub(crate) struct Outgoing {
    pub method: Method,
    pub url: String,
    pub headers: Vec<(&'static str, String)>,
    pub body: Vec<u8>,
}

#[cfg(not(target_arch = "wasm32"))]
pub(crate) use native::Transport;
#[cfg(target_arch = "wasm32")]
pub(crate) use workers::Transport;

#[cfg(not(target_arch = "wasm32"))]
mod native {
    use super::*;

    #[derive(Debug, Clone)]
    pub(crate) struct Transport {
        client: reqwest::Client,
    }

    impl Transport {
        pub fn new(timeout: Duration) -> Result<Self, BoxError> {
            let client = reqwest::Client::builder()
                .timeout(timeout)
                .redirect(reqwest::redirect::Policy::none())
                .build()?;
            Ok(Self { client })
        }

        pub async fn send(&self, outgoing: Outgoing) -> Result<(StatusCode, Vec<u8>), BoxError> {
            let Outgoing {
                method,
                url,
                headers,
                body,
            } = outgoing;
            let mut request = self.client.request(method.clone(), url);
            for (name, value) in headers {
                request = request.header(name, value);
            }
            if method == Method::PUT {
                // 本文が空のPUTでもContent-Lengthを必須とするストレージがある。
                request = request
                    .header(reqwest::header::CONTENT_LENGTH, body.len())
                    .body(body);
            }
            let response = request.send().await.map_err(reqwest::Error::without_url)?;
            let status = response.status();
            let body = response
                .bytes()
                .await
                .map_err(reqwest::Error::without_url)?;
            Ok((status, body.to_vec()))
        }
    }
}

/// reqwestのfetch版はリダイレクトを止められず、例外の文言にURLが入り得るため、直接fetchする。
#[cfg(target_arch = "wasm32")]
mod workers {
    use std::pin::pin;

    use futures_util::future::{Either, select};
    use send_wrapper::SendWrapper;
    use worker::{
        AbortController, Delay, Fetch, Headers, Request, RequestInit, RequestRedirect, js_sys,
    };

    use super::*;

    /// setTimeoutに渡せる最大値(約24.8日)。超えると桁があふれ、即座にタイムアウトする。
    const MAX_TIMEOUT: Duration = Duration::from_millis(i32::MAX as u64);

    #[derive(Debug, Clone)]
    pub(crate) struct Transport {
        timeout: Duration,
    }

    impl Transport {
        pub fn new(timeout: Duration) -> Result<Self, BoxError> {
            Ok(Self {
                timeout: timeout.min(MAX_TIMEOUT),
            })
        }

        pub async fn send(&self, outgoing: Outgoing) -> Result<(StatusCode, Vec<u8>), BoxError> {
            // Workersは単一スレッドなので、JSの値を持つfutureもSendとして扱える。
            SendWrapper::new(fetch(outgoing, self.timeout)).await
        }
    }

    async fn fetch(
        outgoing: Outgoing,
        timeout: Duration,
    ) -> Result<(StatusCode, Vec<u8>), BoxError> {
        let controller = AbortController::default();
        let signal = controller.signal();
        // 例外の文言にはURLが入り得るため、どの段階で失敗したかだけを残す。
        let exchange = async {
            let request = build_request(&outgoing).map_err(|_| "failed to build request")?;
            let mut response = Fetch::Request(request)
                .send_with_signal(&signal)
                .await
                .map_err(|_| "failed to connect or receive a response")?;
            let status = response.status_code();
            let body = response
                .bytes()
                .await
                .map_err(|_| "failed to read response body")?;
            Ok::<_, &'static str>((status, body))
        };
        match select(pin!(exchange), pin!(Delay::from(timeout))).await {
            Either::Left((Ok((status, body)), _)) => Ok((StatusCode::from_u16(status)?, body)),
            Either::Left((Err(stage), _)) => Err(stage.into()),
            Either::Right(_) => {
                controller.abort();
                Err("request timed out".into())
            }
        }
    }

    fn build_request(outgoing: &Outgoing) -> worker::Result<Request> {
        let headers = Headers::new();
        for (name, value) in &outgoing.headers {
            headers.set(name, value)?;
        }
        let mut init = RequestInit::new();
        init.with_method(outgoing.method.as_str().to_string().into())
            .with_headers(headers)
            .with_redirect(RequestRedirect::Manual);
        if outgoing.method == Method::PUT {
            let body = js_sys::Uint8Array::from(outgoing.body.as_slice());
            init.with_body(Some(body.into()));
        }
        Request::new_with_init(&outgoing.url, &init)
    }
}
