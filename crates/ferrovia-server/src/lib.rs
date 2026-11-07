//! Titan HTTP server: routes, middleware and shared state.
//! Titan-prefixed names are the official API; Ferrovia-prefixed aliases remain
//! available for compatibility with earlier releases.

pub mod api;
pub mod contract;
pub mod error;
pub mod middleware;
pub mod routes;
pub mod signals;

pub use contract::{ApiEnvelope, ApiErrorBody, ApiErrorEnvelope, ApiMeta};
pub use error::ApiError;
pub use routes::mount_plugin_routes;

use axum::{http::StatusCode, response::IntoResponse, Router};
use ferrovia_core::{
    PluginError, PluginStage, TitanConfigError, TitanEventBus, TitanPluginRegistry,
    TitanServerConfig,
};

/// State injected into handlers.
#[derive(Clone)]
pub struct AppState {
    pub environment: String,
    pub events: TitanEventBus,
}

/// Official Titan name for AppState.
pub type TitanAppState = AppState;
/// Official Titan name for ApiEnvelope.
pub type TitanApiEnvelope<T> = ApiEnvelope<T>;
/// Official Titan name for ApiErrorBody.
pub type TitanApiErrorBody = ApiErrorBody;
/// Official Titan name for ApiErrorEnvelope.
pub type TitanApiErrorEnvelope = ApiErrorEnvelope;
/// Official Titan name for ApiMeta.
pub type TitanApiMeta = ApiMeta;
/// Official Titan name for ApiError.
pub type TitanApiError = ApiError;

/// Compatibility aliases for the previous public branding.
pub type FerroviaAppState = TitanAppState;
pub type FerroviaApiEnvelope<T> = TitanApiEnvelope<T>;
pub type FerroviaApiErrorBody = TitanApiErrorBody;
pub type FerroviaApiErrorEnvelope = TitanApiErrorEnvelope;
pub type FerroviaApiMeta = TitanApiMeta;
pub type FerroviaApiError = TitanApiError;

impl AppState {
    pub fn new(config: &TitanServerConfig) -> Self {
        Self {
            environment: config.environment.clone(),
            events: TitanEventBus::new(64),
        }
    }
}

/// Builds the full application router and applies the default middleware stack.
///
/// The error type widened from `ConfigError` to [`LifecycleError`] when the
/// plugin lifecycle landed; the configuration variants are preserved through
/// `LifecycleError::Config`.
pub fn app(config: &TitanServerConfig) -> Result<Router, LifecycleError> {
    let mut registry = TitanPluginRegistry::new();
    app_with_plugins(config, &mut registry)
}

/// Builds the router of an application that also serves the routes contributed
/// by the installed plugins.
///
/// The plugin lifecycle is validated here: a configuration error in any plugin
/// aborts startup before the process binds a port. Every failure names the
/// plugin and the stage that produced it, and keeps the original cause in the
/// error chain.
pub fn app_with_plugins(
    config: &TitanServerConfig,
    registry: &mut TitanPluginRegistry,
) -> Result<Router, LifecycleError> {
    registry.configure_all(config)?;
    let router = api::router(TitanAppState::new(config));
    let router = routes::mount_plugin_routes(router, registry)?;
    middleware::apply(router, config).map_err(LifecycleError::from)
}

/// Serves the application until the listener is closed, then shuts the
/// installed plugins down in reverse order.
///
/// Plugin shutdown is best-effort: every failure is reported in `PluginError`
/// and logged, and a failed shutdown never hides the HTTP server error.
pub async fn serve(
    config: &TitanServerConfig,
    mut registry: TitanPluginRegistry,
) -> Result<(), LifecycleError> {
    let app = app_with_plugins(config, &mut registry)?;
    registry.start_all()?;

    let listener = tokio::net::TcpListener::bind(config.bind_address()).await?;
    tracing::info!(
        address = %listener.local_addr()?,
        environment = %config.environment,
        plugins = ?registry.installed_plugins(),
        "TITAN iniciado"
    );

    let result = axum::serve(listener, app)
        .with_graceful_shutdown(crate::signals::shutdown_signal())
        .await;

    if let Err(error) = registry.shutdown_all() {
        tracing::error!(%error, "encerramento dos plugins incompleto");
    }
    result?;
    Ok(())
}

/// Failure of the plugin lifecycle, or of the HTTP layer that depends on it.
///
/// This wraps a `PluginError` rather than flattening it, so the caller can
/// still inspect the plugin, the stage and the original cause.
#[derive(Debug)]
pub enum LifecycleError {
    Plugin(PluginError),
    Config(TitanConfigError),
    Io(std::io::Error),
}

impl From<PluginError> for LifecycleError {
    fn from(error: PluginError) -> Self {
        Self::Plugin(error)
    }
}

impl From<TitanConfigError> for LifecycleError {
    fn from(error: TitanConfigError) -> Self {
        Self::Config(error)
    }
}

impl From<std::io::Error> for LifecycleError {
    fn from(error: std::io::Error) -> Self {
        Self::Io(error)
    }
}

impl std::fmt::Display for LifecycleError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Plugin(error) => write!(f, "falha de plugin: {error}"),
            Self::Config(error) => write!(f, "falha de configuração: {error}"),
            Self::Io(error) => write!(f, "falha de rede: {error}"),
        }
    }
}

impl std::error::Error for LifecycleError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Plugin(error) => Some(error),
            Self::Config(error) => Some(error),
            Self::Io(error) => Some(error),
        }
    }
}

impl LifecycleError {
    /// Plugin and stage that produced the failure, when the error came from a
    /// plugin, so operators can log structured diagnostics.
    pub fn plugin_context(&self) -> Option<(&str, PluginStage)> {
        match self {
            Self::Plugin(error) => match (error.plugin(), error.stage()) {
                (Some(plugin), Some(stage)) => Some((plugin, stage)),
                _ => None,
            },
            _ => None,
        }
    }

    /// Status code that a startup failure should surface on a health probe.
    pub fn health_status(&self) -> StatusCode {
        StatusCode::INTERNAL_SERVER_ERROR
    }
}

/// Official name of the lifecycle error.
pub type TitanLifecycleError = LifecycleError;

/// Convenience: turns a startup error into an HTTP response for tooling that
/// wants to report a failed boot without serving traffic.
impl IntoResponse for LifecycleError {
    fn into_response(self) -> axum::response::Response {
        let body = ApiErrorEnvelope::v1("startup_failed", self.to_string());
        (self.health_status(), axum::Json(body)).into_response()
    }
}
