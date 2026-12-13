use std::{convert::Infallible, sync::Arc, time::Duration};

use axum::{
    extract::{Query, State},
    http::{header, HeaderValue, Method, StatusCode},
    response::{
        sse::{Event, KeepAlive, Sse},
        IntoResponse, Response,
    },
    routing::{get, post},
    Json, Router,
};
use chrono::{DateTime, Utc};
use detection::{AbiResolver, ContractResolver, DetectionRequest, DetectionService};
use gas_oracle::{GasMode, GasOracle, GasPrice};
use rpc::{ChainReadProvider, RpcManager};
use serde::{Deserialize, Serialize};
use store::DetectionCache;
use tokio_stream::{wrappers::BroadcastStream, Stream, StreamExt};
use tower_http::cors::CorsLayer;

const DETECTION_CACHE_TTL: Duration = Duration::from_secs(600);
const EVENT_CHANNEL_CAPACITY: usize = 256;

pub type SharedGasOracle = Arc<tokio::sync::RwLock<Box<dyn GasOracle>>>;

#[derive(Clone)]
pub struct EventHub {
    sender: tokio::sync::broadcast::Sender<String>,
}

impl Default for EventHub {
    fn default() -> Self {
        Self::new(EVENT_CHANNEL_CAPACITY)
    }
}

impl EventHub {
    pub fn new(capacity: usize) -> Self {
        let (sender, _) = tokio::sync::broadcast::channel(capacity);
        Self { sender }
    }

    pub fn publish(&self, event_type: &str, payload: serde_json::Value) -> usize {
        let message = serde_json::json!({
            "type": event_type,
            "payload": payload,
            "at": Utc::now(),
        })
        .to_string();
        self.sender.send(message).unwrap_or(0)
    }

    pub fn subscribe(&self) -> tokio::sync::broadcast::Receiver<String> {
        self.sender.subscribe()
    }

    pub fn subscriber_count(&self) -> usize {
        self.sender.receiver_count()
    }
}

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
    pub events: EventHub,
    pub gas: SharedGasOracle,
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
        .route("/api/v1/events", get(events))
        .route("/api/v1/gas/current", get(gas_current))
        .route("/api/v1/gas/preview", get(gas_preview))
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

async fn events<R, A, C, Ch>(
    State(state): State<Arc<AppState<R, A, C, Ch>>>,
) -> Sse<impl Stream<Item = Result<Event, Infallible>>>
where
    R: ContractResolver,
    A: AbiResolver,
    C: DetectionCache,
    Ch: ChainReadProvider,
{
    let receiver = state.events.subscribe();
    let stream = BroadcastStream::new(receiver).filter_map(|item| match item {
        Ok(message) => Some(Ok(Event::default().event("message").data(message))),
        Err(tokio_stream::wrappers::errors::BroadcastStreamRecvError::Lagged(skipped)) => Some(
            Ok(Event::default()
                .event("lagged")
                .data(skipped.to_string())),
        ),
    });
    Sse::new(stream).keep_alive(KeepAlive::default())
}

#[derive(Debug, Serialize)]
pub struct GasPriceResponse {
    pub mode: String,
    pub base_fee: String,
    pub predicted_base_fee: String,
    pub max_fee_per_gas: String,
    pub max_priority_fee_per_gas: String,
}

#[derive(Debug, Deserialize)]
pub struct GasPreviewQuery {
    pub mode: Option<String>,
    pub max_fee_per_gas: Option<String>,
    pub max_priority_fee_per_gas: Option<String>,
}

fn gas_price_response(price: GasPrice, mode: GasMode) -> GasPriceResponse {
    GasPriceResponse {
        mode: mode.name().to_string(),
        base_fee: price.base_fee.to_string(),
        predicted_base_fee: price.predicted_base_fee.to_string(),
        max_fee_per_gas: price.max_fee_per_gas.to_string(),
        max_priority_fee_per_gas: price.max_priority_fee_per_gas.to_string(),
    }
}

fn parse_gas_mode(query: &GasPreviewQuery) -> Result<Option<GasMode>, &'static str> {
    match query.mode.as_deref() {
        None => Ok(None),
        Some("conservative") => Ok(Some(GasMode::Conservative)),
        Some("auto") => Ok(Some(GasMode::Auto)),
        Some("aggressive") => Ok(Some(GasMode::Aggressive)),
        Some("custom") => {
            let max_fee_per_gas = query
                .max_fee_per_gas
                .as_deref()
                .ok_or("custom mode requires max_fee_per_gas")?
                .parse::<u128>()
                .map_err(|_| "max_fee_per_gas must be a u128 wei value")?;
            let max_priority_fee_per_gas = query
                .max_priority_fee_per_gas
                .as_deref()
                .ok_or("custom mode requires max_priority_fee_per_gas")?
                .parse::<u128>()
                .map_err(|_| "max_priority_fee_per_gas must be a u128 wei value")?;
            Ok(Some(GasMode::Custom {
                max_fee_per_gas,
                max_priority_fee_per_gas,
            }))
        }
        Some(_) => Err("unknown gas mode"),
    }
}

async fn gas_current<R, A, C, Ch>(
    State(state): State<Arc<AppState<R, A, C, Ch>>>,
) -> Response
where
    R: ContractResolver,
    A: AbiResolver,
    C: DetectionCache,
    Ch: ChainReadProvider,
{
    let guard = state.gas.read().await;
    let mode = guard.mode();
    match guard.current_gas_price().await {
        Ok(price) => Json(gas_price_response(price, mode)).into_response(),
        Err(error) => {
            tracing::error!(error = %error, "gas oracle read failed");
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(ErrorResponse {
                    error: "GAS_UNAVAILABLE".to_string(),
                }),
            )
                .into_response()
        }
    }
}

async fn gas_preview<R, A, C, Ch>(
    State(state): State<Arc<AppState<R, A, C, Ch>>>,
    Query(query): Query<GasPreviewQuery>,
) -> Response
where
    R: ContractResolver,
    A: AbiResolver,
    C: DetectionCache,
    Ch: ChainReadProvider,
{
    let requested_mode = match parse_gas_mode(&query) {
        Ok(mode) => mode,
        Err(reason) => {
            return (
                StatusCode::BAD_REQUEST,
                Json(ErrorResponse {
                    error: reason.to_string(),
                }),
            )
                .into_response()
        }
    };

    let guard = state.gas.read().await;
    let effective_mode = requested_mode.unwrap_or_else(|| guard.mode());
    match guard.preview_gas_price(effective_mode).await {
        Ok(price) => Json(gas_price_response(price, effective_mode)).into_response(),
        Err(error) => {
            tracing::error!(error = %error, "gas preview failed");
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(ErrorResponse {
                    error: "GAS_UNAVAILABLE".to_string(),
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
            events: EventHub::default(),
            gas: Arc::new(tokio::sync::RwLock::new(Box::new(
                gas_oracle::RollingGasOracle::new(
                    rpc::MockChainReadProvider::new(),
                    GasMode::Auto,
                ),
            ) as Box<dyn GasOracle>)),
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
    async fn cors_preflight_allows_frontend_origin() {        let response = app(test_state())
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

    #[tokio::test]
    async fn events_stream_delivers_published_events() {
        let state = test_state();
        let router = app(state.clone());
        let response = router
            .oneshot(
                Request::builder()
                    .uri("/api/v1/events")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();

        assert_eq!(response.status(), StatusCode::OK);
        assert_eq!(
            response.headers().get(header::CONTENT_TYPE),
            Some(&"text/event-stream".parse().unwrap())
        );

        let receivers = state
            .events
            .publish("block", serde_json::json!({ "number": 21_000_001 }));
        assert_eq!(receivers, 1);

        let mut stream = response.into_body().into_data_stream();
        let chunk = tokio::time::timeout(Duration::from_secs(2), stream.next())
            .await
            .expect("timed out waiting for SSE chunk")
            .expect("stream ended before first chunk")
            .expect("SSE chunk was an error");
        let text = String::from_utf8_lossy(&chunk);

        assert!(text.contains("event: message"));
        assert!(text.contains("\"type\":\"block\""));
        assert!(text.contains("21000001"));
    }

    #[tokio::test]
    async fn gas_current_returns_price() {
        let response = app(test_state())
            .oneshot(
                Request::builder()
                    .uri("/api/v1/gas/current")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();

        assert_eq!(response.status(), StatusCode::OK);
        let body = axum::body::to_bytes(response.into_body(), usize::MAX)
            .await
            .unwrap();
        let json: serde_json::Value = serde_json::from_slice(&body).unwrap();

        assert_eq!(json["mode"], "auto");
        assert!(json["max_fee_per_gas"].as_str().is_some());
        assert!(json["predicted_base_fee"].as_str().is_some());
    }

    #[tokio::test]
    async fn gas_preview_changes_numbers_per_mode() {
        let state = test_state();
        {
            let chain = rpc::MockChainReadProvider::new();
            chain.expect_fee_history(rpc::RawFeeHistory {
                oldest_block: 1,
                base_fee_per_gas: vec![10_000_000_000],
                gas_used_ratio: vec![0.8],
                reward: vec![vec![1_000_000_000, 2_000_000_000, 4_000_000_000]],
            });
            let mut guard = state.gas.write().await;
            *guard = Box::new(gas_oracle::RollingGasOracle::new(chain, GasMode::Auto));
            guard.update_fee_history().await.unwrap();
        }
        let router = app(state);

        let conservative = router
            .clone()
            .oneshot(
                Request::builder()
                    .uri("/api/v1/gas/preview?mode=conservative")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        let aggressive = router
            .oneshot(
                Request::builder()
                    .uri("/api/v1/gas/preview?mode=aggressive")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();

        assert_eq!(conservative.status(), StatusCode::OK);
        assert_eq!(aggressive.status(), StatusCode::OK);

        let conservative_body = axum::body::to_bytes(conservative.into_body(), usize::MAX)
            .await
            .unwrap();
        let aggressive_body = axum::body::to_bytes(aggressive.into_body(), usize::MAX)
            .await
            .unwrap();
        let conservative_json: serde_json::Value =
            serde_json::from_slice(&conservative_body).unwrap();
        let aggressive_json: serde_json::Value = serde_json::from_slice(&aggressive_body).unwrap();

        let conservative_max = conservative_json["max_fee_per_gas"]
            .as_str()
            .unwrap()
            .parse::<u128>()
            .unwrap();
        let aggressive_max = aggressive_json["max_fee_per_gas"]
            .as_str()
            .unwrap()
            .parse::<u128>()
            .unwrap();
        assert_eq!(conservative_json["mode"], "conservative");
        assert_eq!(aggressive_json["mode"], "aggressive");
        assert!(aggressive_max > conservative_max);
    }

    #[tokio::test]
    async fn gas_preview_rejects_unknown_mode() {
        let response = app(test_state())
            .oneshot(
                Request::builder()
                    .uri("/api/v1/gas/preview?mode=warp")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();

        assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    }
}
