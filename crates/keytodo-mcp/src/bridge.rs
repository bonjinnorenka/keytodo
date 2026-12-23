use async_trait::async_trait;
use http_body_util::{BodyExt, Full};
use rmcp::transport::streamable_http_server::{
    StreamableHttpService, session::never::NeverSessionManager,
};
use runbridge::{Error, Handler, Request, Response};

use crate::tools::Server;

type McpService = StreamableHttpService<Server, NeverSessionManager>;

/// RunBridgeのRequest/ResponseとrmcpのHTTPサービスを相互変換する。
pub(crate) struct McpHandler {
    service: McpService,
}

impl McpHandler {
    pub fn new(service: McpService) -> Self {
        Self { service }
    }
}

#[async_trait]
impl Handler for McpHandler {
    async fn handle(&self, request: Request) -> Result<Response, Error> {
        let mut builder = http::Request::builder()
            .method(request.method.to_string().as_str())
            .uri(&request.path);
        for (name, value) in request.headers.iter_all() {
            builder = builder.header(name, value);
        }
        let request = builder
            .body(Full::new(request.body.unwrap_or_default()))
            .map_err(|e| Error::InvalidHeader(e.to_string()))?;

        let (parts, body) = self.service.handle(request).await.into_parts();
        let mut response = Response::new(parts.status.as_u16());
        for (name, value) in &parts.headers {
            let value = value
                .to_str()
                .map_err(|e| Error::InternalServerError(e.to_string()))?;
            response = response.append_header(name.as_str(), value);
        }
        let body = match body.collect().await {
            Ok(body) => body.to_bytes(),
            Err(never) => match never {},
        };
        Ok(response.with_body(body))
    }
}
