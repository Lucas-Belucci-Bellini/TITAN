//! Plugin lifecycle contract: route contribution, ordering and rollback.

use std::sync::atomic::{AtomicUsize, Ordering};

use axum::{
    body::Body,
    http::{Request, StatusCode},
    routing::get,
    Json, Router,
};
use ferrovia_core::{Plugin, PluginError, PluginRegistry, PluginStage, TitanServerConfig};
use ferrovia_server::{app_with_plugins, LifecycleError};
use http_body_util::BodyExt;
use serde_json::{json, Value};
use std::error::Error as _;
use tower::ServiceExt;

fn test_config() -> TitanServerConfig {
    TitanServerConfig {
        environment: "test".to_string(),
        ..TitanServerConfig::default()
    }
}

// Os testes anotam o tipo do router porque `add_route` transporta o router
// como valor opaco: sem a anotação o estado de `Router<S>` não é inferível.

async fn read_json(router: Router, uri: &str) -> (StatusCode, Value) {
    let response = router
        .oneshot(
            Request::get(uri)
                .body(Body::empty())
                .expect("request is valid"),
        )
        .await
        .expect("router is infallible");
    let status = response.status();
    let bytes = response
        .into_body()
        .collect()
        .await
        .expect("body is readable")
        .to_bytes();
    let body = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
    (status, body)
}

/// Plugin de demonstração: contribui uma rota e valida a configuração.
struct DemoPlugin;

impl Plugin for DemoPlugin {
    fn name(&self) -> &'static str {
        "demo"
    }

    fn register(&self, registry: &mut PluginRegistry) -> Result<(), PluginError> {
        registry.add_capability("demo:ping")?;
        registry.add_route(
            self.name(),
            "/api/v1/demo",
            Router::<()>::new().route("/ping", get(|| async { Json(json!({ "pong": true })) })),
        )
    }

    fn configure(&self, config: &TitanServerConfig) -> Result<(), PluginError> {
        if config.environment != "test" {
            return Err(PluginError::new("espera ambiente de teste"));
        }
        Ok(())
    }
}

/// Plugin que grava o próprio ciclo de vida em um canal exclusivo do teste.
/// Cada teste tem o seu par de canais, então a ordem observada não sofre
/// interferência dos outros testes que correm em paralelo.
struct Watcher {
    name: &'static str,
    failure: &'static str,
    events: std::sync::Mutex<std::sync::mpsc::Sender<String>>,
    starts: AtomicUsize,
}

impl Watcher {
    fn new(
        name: &'static str,
        failure: &'static str,
        events: std::sync::mpsc::Sender<String>,
    ) -> Self {
        Self {
            name,
            failure,
            events: std::sync::Mutex::new(events),
            starts: AtomicUsize::new(0),
        }
    }

    fn record(&self, entry: &str) {
        self.events
            .lock()
            .expect("canal de eventos do plugin")
            .send(entry.to_string())
            .expect("o teste mantém o receptor vivo");
    }
}

impl Plugin for Watcher {
    fn name(&self) -> &'static str {
        self.name
    }

    fn configure(&self, _config: &TitanServerConfig) -> Result<(), PluginError> {
        self.record(&format!("configure:{}", self.name));
        if self.failure == "configure" {
            return Err(PluginError::new("configuração inválida"));
        }
        Ok(())
    }

    fn start(&self) -> Result<(), PluginError> {
        let attempt = self.starts.fetch_add(1, Ordering::SeqCst);
        self.record(&format!("start:{}:{}", self.name, attempt));
        if self.failure == "start" {
            return Err(PluginError::new("recurso externo indisponível"));
        }
        Ok(())
    }

    fn shutdown(&self) -> Result<(), PluginError> {
        self.record(&format!("shutdown:{}", self.name));
        if self.failure == "shutdown" {
            return Err(PluginError::new("tempo limite ao encerrar"));
        }
        Ok(())
    }
}

/// Par de canais por teste: o sender vai para os plugins, o receiver fica com
/// o teste.
fn event_channel() -> (
    std::sync::mpsc::Sender<String>,
    std::sync::mpsc::Receiver<String>,
) {
    std::sync::mpsc::channel()
}

fn collected(receiver: &std::sync::mpsc::Receiver<String>) -> Vec<String> {
    let mut events = Vec::new();
    while let Ok(event) = receiver.try_recv() {
        events.push(event);
    }
    events
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn demo_plugin_route_is_served_by_the_application() {
    let mut registry = PluginRegistry::new();
    registry.install(DemoPlugin).unwrap();

    let router = app_with_plugins(&test_config(), &mut registry)
        .expect("um plugin válido não pode bloquear a inicialização");

    let (status, body) = read_json(router.clone(), "/api/v1/demo/ping").await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body, json!({ "pong": true }));

    // As rotas nativas continuam funcionando junto com as do plugin.
    let (status, body) = read_json(router, "/api/v1/hello").await;
    assert_eq!(status, StatusCode::OK, "{body}");

    assert!(registry.has_capability("demo:ping"));
    assert!(registry.has_capability("http:routes:/api/v1/demo"));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn plugin_route_still_uses_the_family_v1_error_contract() {
    let mut registry = PluginRegistry::new();
    registry.install(DemoPlugin).unwrap();
    let router = app_with_plugins(&test_config(), &mut registry).unwrap();

    // Caminho desconhecido dentro do namespace do plugin: o fallback v1 do
    // aplicativo continua respondendo com o envelope versionado.
    let (status, body) = read_json(router, "/api/v1/demo/nao-existe").await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
    assert_eq!(body["error"]["code"], "not_found", "{body}");
    assert_eq!(body["meta"]["api_version"], "v1", "{body}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn startup_reports_the_plugin_and_stage_that_failed_to_configure() {
    let (sender, receiver) = event_channel();
    let mut registry = PluginRegistry::new();
    registry
        .install(Watcher::new("ok", "none", sender.clone()))
        .unwrap();
    registry
        .install(Watcher::new("ruim", "configure", sender.clone()))
        .unwrap();
    drop(sender);

    let error = app_with_plugins(&test_config(), &mut registry).unwrap_err();

    let LifecycleError::Plugin(plugin_error) = &error else {
        panic!("esperava falha de plugin, veio {error:?}");
    };
    assert_eq!(plugin_error.plugin(), Some("ruim"));
    assert_eq!(plugin_error.stage(), Some(PluginStage::Configure));
    assert_eq!(plugin_error.reason(), "configuração inválida");

    let (plugin, stage) = error
        .plugin_context()
        .expect("o erro precisa apontar o plugin e o estágio");
    assert_eq!(plugin, "ruim");
    assert_eq!(stage, PluginStage::Configure);
    assert!(error.source().is_some(), "a causa permanece na cadeia");

    // Um erro de configuração impede o bind do socket: nada iniciou.
    assert!(!registry.is_started());
    assert!(
        registry.started_plugins().is_empty(),
        "nenhum plugin pode constar como iniciado"
    );
    assert_eq!(
        collected(&receiver),
        ["configure:ok", "configure:ruim"],
        "configure roda na ordem de instalação"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn start_failure_unwinds_the_plugins_that_already_started() {
    let (sender, receiver) = event_channel();
    let mut registry = PluginRegistry::new();
    registry
        .install(Watcher::new("primeiro", "none", sender.clone()))
        .unwrap();
    registry
        .install(Watcher::new("segundo", "start", sender.clone()))
        .unwrap();
    registry
        .install(Watcher::new("terceiro", "none", sender.clone()))
        .unwrap();
    drop(sender);

    registry.configure_all(&test_config()).unwrap();
    let error = registry.start_all().unwrap_err();
    let message = error.to_string();

    assert!(
        message.contains("falha na inicialização do plugin segundo"),
        "o erro deve apontar o plugin e o estágio: {message}"
    );
    assert!(
        message.contains("recurso externo indisponível"),
        "{message}"
    );
    assert!(
        message.contains("estado desfeito; nenhum plugin permanece iniciado"),
        "{message}"
    );

    let events = collected(&receiver);
    assert!(
        events.contains(&"shutdown:primeiro".to_string()),
        "quem já iniciou precisa ser encerrado: {events:?}"
    );
    assert!(
        !events.contains(&"start:terceiro:0".to_string()),
        "plugins depois da falha não devem iniciar: {events:?}"
    );
    assert!(!registry.is_started(), "nada permanece iniciado");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn shutdown_is_best_effort_and_aggregates_every_failure() {
    let (sender, receiver) = event_channel();
    let mut registry = PluginRegistry::new();
    registry
        .install(Watcher::new("a", "shutdown", sender.clone()))
        .unwrap();
    registry
        .install(Watcher::new("b", "none", sender.clone()))
        .unwrap();
    registry
        .install(Watcher::new("c", "shutdown", sender.clone()))
        .unwrap();
    drop(sender);

    registry.start_all().unwrap();
    let _start_events = collected(&receiver);

    let error = registry.shutdown_all().unwrap_err();
    let message = error.to_string();
    assert!(
        message.contains("falha no encerramento do plugin c"),
        "{message}"
    );
    assert!(message.contains('|'), "as duas falhas aparecem: {message}");

    assert_eq!(
        collected(&receiver),
        ["shutdown:c", "shutdown:b", "shutdown:a"],
        "encerramento é em ordem inversa e não para na primeira falha"
    );
    assert!(!registry.is_started());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn duplicate_route_prefix_does_not_mount_anything() {
    struct Conflicting;
    impl Plugin for Conflicting {
        fn name(&self) -> &'static str {
            "conflicting"
        }
        fn register(&self, registry: &mut PluginRegistry) -> Result<(), PluginError> {
            let first: Router = Router::new().route("/a", get(|| async {}));
            registry.add_route(self.name(), "/api/v1/demo", first)?;
            let second: Router = Router::new().route("/b", get(|| async {}));
            registry.add_route(self.name(), "/api/v1/demo", second)
        }
    }

    let mut registry = PluginRegistry::new();
    // A instalação é atômica: a segunda rota inválida desfaz a primeira.
    let error = registry.install(Conflicting).unwrap_err();
    assert!(error.reason().contains("prefixo já registrado"), "{error}");
    assert!(registry.routes().is_empty());
    assert!(registry.installed_plugins().is_empty());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn empty_plugin_router_is_rejected_before_serving() {
    struct EmptyRouter;
    impl Plugin for EmptyRouter {
        fn name(&self) -> &'static str {
            "empty-router"
        }
        fn register(&self, registry: &mut PluginRegistry) -> Result<(), PluginError> {
            let empty: Router = Router::new();
            registry.add_route(self.name(), "/api/v1/vazio", empty)
        }
    }

    let mut registry = PluginRegistry::new();
    registry.install(EmptyRouter).unwrap();
    let error = app_with_plugins(&test_config(), &mut registry).unwrap_err();
    let message = error.to_string();
    assert!(message.contains("router vazio"), "{message}");
    assert!(message.contains("empty-router"), "{message}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn application_without_plugins_is_unchanged() {
    let mut registry = PluginRegistry::new();
    let router = app_with_plugins(&test_config(), &mut registry).expect("sem plugins, sem erro");
    let (status, body) = read_json(router, "/api/v1/hello").await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        body,
        json!({
            "data": { "message": "Olá do TITAN!", "environment": "test" },
            "meta": { "api_version": "v1" }
        })
    );
}
