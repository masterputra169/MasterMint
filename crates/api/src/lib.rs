use std::{sync::Arc, time::Duration};

use axum::{
    extract::State,
    http::{header, HeaderValue, Method, StatusCode},
    response::{IntoResponse, Response},
    routing::{get, post},
    Json, Router,
};
use chrono::{DateTime, Utc};
use detection::{AbiResolver, ContractResolver, DetectionRequest, DetectionService};
use rpc::{ChainReadProvider, RpcManager};
use serde::Serialize;
use store::DetectionCache;
use tower_http::cors::CorsLayer;

const DETECTION_CACHE_TTL: Duration = Duration::from_secs(600);

#[derive(Clone)]
pub struct AppState<R, A, C, Ch>
where
    R: ContractResolver,
    A: AbiResolver,
    C: DetectionCache,
    Ch: ChainReadProvider,
{
    pub rpc: RpcManager,
    pub detection: DetectionService<R, A, Ch>,
    pub detection_cache: C,
    pub started_at: DateTime<Utc>,
    pub chain_id: u64,
    pub mode: String,
}

#[derive(Debug, Serialize)]
pub struct HealthResponse {
    pub status: String,
}

#[derive(Debug, Serialize)]
pub struct SystemInfoResponse {
    pub current_block: u64,
    pub uptime_seconds: i64,
    pub chain_id: u64,
    pub mode: String,
}

#[derive(Debug, Serialize)]
pub struct ErrorResponse {
    pub error: String,
}

pub fn app<R, A, C, Ch>(state: AppState<R, A, C, Ch>) -> Router
where
    R: ContractResolver + 'static,
    A: AbiResolver + 'static,
    C: DetectionCache + 'static,
    Ch: ChainReadProvider + 'static,
{
    let cors = CorsLayer::new()
        .allow_origin(HeaderValue::from_static("http://localhost:3000"))
        .allow_methods([Method::GET, Method::POST, Method::OPTIONS])
        .allow_headers([header::CONTENT_TYPE]);

    Router::new()
        .route("/api/v1/health", get(health))
        .route("/api/v1/system/info", get(system_info))
        .route("/api/v1/detection/analyze", post(analyze_detection))
        .layer(cors)
        .with_state(Arc::new(state))
}

async fn health() -> Json<HealthResponse> {
    Json(HealthResponse {
        status: "ok".to_string(),
    })
}

async fn system_info<R, A, C, Ch>(State(state): State<Arc<AppState<R, A, C, Ch>>>) -> Response
where
    R: ContractResolver,
    A: AbiResolver,
    C: DetectionCache,
    Ch: ChainReadProvider,
{
    match state.rpc.current_block().await {
        Ok(current_block) => Json(SystemInfoResponse {
            current_block,
            uptime_seconds: (Utc::now() - state.started_at).num_seconds(),
            chain_id: state.chain_id,
            mode: state.mode.clone(),
        })
        .into_response(),
        Err(error) => {
            tracing::error!(error = %error, "system_info rpc failed");
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(ErrorResponse {
                    error: "RPC_UNAVAILABLE".to_string(),
                }),
            )
                .into_response()
        }
    }
}

async fn analyze_detection<R, A, C, Ch>(
    State(state): State<Arc<AppState<R, A, C, Ch>>>,
    Json(request): Json<DetectionRequest>,
) -> Response
where
    R: ContractResolver,
    A: AbiResolver,
    C: DetectionCache,
    Ch: ChainReadProvider,
{
    if request.url.trim().is_empty() {
        return (
            StatusCode::BAD_REQUEST,
            Json(ErrorResponse {
                error: "VALIDATION_FAILED".to_string(),
            }),
        )
            .into_response();
    }

    let url = request.url.clone();
    let chain_id = request.chain_id;

    match state.detection_cache.get_report(&url, chain_id).await {
        Ok(Some(cached)) => return Json(cached).into_response(),
        Ok(None) => {}
        Err(error) => {
            tracing::warn!(error = %error, "detection cache read failed");
        }
    }

    match state.detection.analyze(request).await {
        Ok(report) => {
            if let Err(error) = state
                .detection_cache
                .put_report(&url, chain_id, &report, DETECTION_CACHE_TTL)
                .await
            {
                tracing::warn!(error = %error, "detection cache write failed");
            }
            Json(report).into_response()
        }
        Err(error) => {
            tracing::error!(error = %error, "detection analyze failed");
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(ErrorResponse {
                    error: "DETECTION_FAILED".to_string(),
                }),
            )
                .into_response()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::{
        body::Body,
        http::{header, Method, Request},
    };
    use detection::{MockAbiResolver, MockContractResolver};
    use rpc::NoopChainReadProvider;
    use store::InMemoryDetectionCache;
    use tower::ServiceExt;

    fn test_state() -> AppState<
        MockContractResolver,
        MockAbiResolver,
        InMemoryDetectionCache,
        NoopChainReadProvider,
    > {
        AppState {
            rpc: RpcManager::mock(21_000_000),
            detection: DetectionService::new(MockContractResolver, MockAbiResolver),
            detection_cache: InMemoryDetectionCache::default(),
            started_at: Utc::now(),
            chain_id: 11155111,
            mode: "mock".to_string(),
        }
    }

    #[tokio::test]
    async fn health_returns_ok() {
        let response = app(test_state())
            .oneshot(
                Request::builder()
                    .uri("/api/v1/health")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();

        assert_eq!(response.status(), StatusCode::OK);
    }

    #[tokio::test]
    async fn system_info_returns_current_block() {
        let response = app(test_state())
            .oneshot(
                Request::builder()
                    .uri("/api/v1/system/info")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();

        assert_eq!(response.status(), StatusCode::OK);
    }

    #[tokio::test]
    async fn detection_analyze_returns_report() {
        let response = app(test_state())
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/v1/detection/analyze")
                    .header("content-type", "application/json")
                    .body(Body::from(
                        serde_json::json!({
                            "url": "https://opensea.io/collection/example-drop",
                            "chain_id": 11155111
                        })
                        .to_string(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();

        assert_eq!(response.status(), StatusCode::OK);
    }

    #[tokio::test]
    async fn cors_preflight_allows_frontend_origin() {
        let response = app(test_state())
            .oneshot(
                Request::builder()
                    .method(Method::OPTIONS)
                    .uri("/api/v1/detection/analyze")
                    .header(header::ORIGIN, "http://localhost:3000")
                    .header(header::ACCESS_CONTROL_REQUEST_METHOD, "POST")
                    .header(header::ACCESS_CONTROL_REQUEST_HEADERS, "content-type")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();

        assert_eq!(response.status(), StatusCode::OK);
        assert_eq!(
            response.headers().get(header::ACCESS_CONTROL_ALLOW_ORIGIN),
            Some(&"http://localhost:3000".parse().unwrap())
        );
    }
}
