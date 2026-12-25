use axum::{
    extract::{Request, State},
    http::{
        header::{
            ACCESS_CONTROL_ALLOW_HEADERS, ACCESS_CONTROL_ALLOW_METHODS,
            ACCESS_CONTROL_ALLOW_ORIGIN, ORIGIN, VARY,
        },
        HeaderValue, Method, StatusCode,
    },
    middleware::Next,
    response::{IntoResponse, Response},
};

#[derive(Clone)]
pub struct CorsState {
    /// Browser origins allowed to call the service. Empty disables CORS headers.
    pub origins: Vec<HeaderValue>,
}

pub async fn cors_layer(State(state): State<CorsState>, request: Request, next: Next) -> Response {
    if state.origins.is_empty() {
        return next.run(request).await;
    }

    // Echo the allow-listed requesting origin; requests without an Origin header
    // keep the first configured value so non-browser callers see the same
    // response headers as with a single-origin configuration.
    let allowed = match request.headers().get(ORIGIN) {
        Some(origin) => state
            .origins
            .iter()
            .find(|candidate| candidate.as_bytes() == origin.as_bytes())
            .cloned(),
        None => state.origins.first().cloned(),
    };

    let mut response = if request.method() == Method::OPTIONS {
        StatusCode::NO_CONTENT.into_response()
    } else {
        next.run(request).await
    };

    let headers = response.headers_mut();
    if let Some(origin) = allowed {
        headers.insert(ACCESS_CONTROL_ALLOW_ORIGIN, origin);
        headers.insert(
            ACCESS_CONTROL_ALLOW_METHODS,
            HeaderValue::from_static("GET,POST,PATCH,DELETE,OPTIONS"),
        );
        headers.insert(
            ACCESS_CONTROL_ALLOW_HEADERS,
            HeaderValue::from_static("Authorization,Content-Type"),
        );
    }
    headers.append(VARY, HeaderValue::from_static("Origin"));
    response
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::{body::Body, http::Request as HttpRequest, routing::get, Router};
    use tower::ServiceExt;

    fn router(origins: &[&'static str]) -> Router {
        let state = CorsState {
            origins: origins
                .iter()
                .map(|origin| HeaderValue::from_static(origin))
                .collect(),
        };
        Router::new()
            .route("/v1/health", get(|| async { "ok" }))
            .layer(axum::middleware::from_fn_with_state(state, cors_layer))
    }

    async fn call(app: &Router, method: Method, origin: Option<&str>) -> Response {
        let mut builder = HttpRequest::builder().method(method).uri("/v1/health");
        if let Some(origin) = origin {
            builder = builder.header(ORIGIN, origin);
        }
        app.clone()
            .oneshot(builder.body(Body::empty()).unwrap())
            .await
            .unwrap()
    }

    fn allow_origin(response: &Response) -> Option<&str> {
        response
            .headers()
            .get(ACCESS_CONTROL_ALLOW_ORIGIN)
            .and_then(|value| value.to_str().ok())
    }

    #[tokio::test]
    async fn echoes_each_allowed_origin() {
        let app = router(&["http://127.0.0.1:5173", "http://127.0.0.1:5174"]);
        for origin in ["http://127.0.0.1:5173", "http://127.0.0.1:5174"] {
            let response = call(&app, Method::GET, Some(origin)).await;
            assert_eq!(response.status(), StatusCode::OK);
            assert_eq!(allow_origin(&response), Some(origin));
        }
    }

    #[tokio::test]
    async fn preflight_from_allowed_origin_is_answered_without_the_route() {
        let app = router(&["http://127.0.0.1:5174"]);
        let response = call(&app, Method::OPTIONS, Some("http://127.0.0.1:5174")).await;
        assert_eq!(response.status(), StatusCode::NO_CONTENT);
        assert_eq!(allow_origin(&response), Some("http://127.0.0.1:5174"));
        assert_eq!(
            response.headers().get(ACCESS_CONTROL_ALLOW_METHODS),
            Some(&HeaderValue::from_static("GET,POST,PATCH,DELETE,OPTIONS"))
        );
    }

    #[tokio::test]
    async fn unlisted_origin_gets_no_allow_origin_header() {
        let app = router(&["http://127.0.0.1:5173"]);
        let response = call(&app, Method::GET, Some("http://localhost:5173")).await;
        assert_eq!(response.status(), StatusCode::OK);
        assert_eq!(allow_origin(&response), None);
    }

    #[tokio::test]
    async fn request_without_origin_keeps_the_first_configured_origin() {
        let app = router(&["http://127.0.0.1:5173", "http://127.0.0.1:5174"]);
        let response = call(&app, Method::GET, None).await;
        assert_eq!(allow_origin(&response), Some("http://127.0.0.1:5173"));
    }

    #[tokio::test]
    async fn no_configured_origin_disables_cors_headers() {
        let app = router(&[]);
        let response = call(&app, Method::GET, Some("http://127.0.0.1:5174")).await;
        assert_eq!(response.status(), StatusCode::OK);
        assert_eq!(allow_origin(&response), None);
        assert_eq!(response.headers().get(VARY), None);
    }
}
