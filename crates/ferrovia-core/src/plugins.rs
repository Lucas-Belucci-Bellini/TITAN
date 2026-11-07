//! Registro e ciclo de vida de extensões.
//!
//! Um plugin é instalado no [`PluginRegistry`] e depois conduzido por três
//! estágios: [`Plugin::configure`] valida a configuração, [`Plugin::start`]
//! abre os recursos e [`Plugin::shutdown`] os libera. Registro, configuração
//! e inicialização seguem a ordem de instalação; o encerramento segue a ordem
//! inversa e só alcança quem realmente iniciou. Carregamento dinâmico de
//! código (`.dll`/`.so`) não faz parte deste contrato.
//!
//! O core permanece independente de transporte. Um plugin que expõe rotas HTTP
//! chama [`PluginRegistry::add_route`] com o seu router; o router viaja como
//! valor opaco ([`RouteContribution`]) e só é interpretado pelo crate que serve
//! HTTP (`ferrovia_server::routes`).

use std::{
    any::Any,
    collections::{BTreeMap, BTreeSet},
    error::Error,
    fmt,
    rc::Rc,
};

use crate::TitanServerConfig;

/// Nome do serviço que carrega as rotas HTTP contribuídas pelos plugins.
pub const HTTP_ROUTES_SERVICE: &str = "http:routes";

/// Estágio do ciclo de vida em que um plugin falhou.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PluginStage {
    /// Registro no sistema de plugins.
    Register,
    /// Validação de configuração.
    Configure,
    /// Abertura de recursos.
    Start,
    /// Liberação de recursos.
    Shutdown,
}

impl PluginStage {
    /// Nome legível do estágio, já com preposição e artigo, para que a frase
    /// completa saia correta em português: `falha na configuração do plugin demo`.
    pub fn label(self) -> &'static str {
        match self {
            Self::Register => "no registro",
            Self::Configure => "na configuração",
            Self::Start => "na inicialização",
            Self::Shutdown => "no encerramento",
        }
    }

    /// Nome do estágio sem a preposição, para relatórios e logs estruturados.
    pub fn name(self) -> &'static str {
        match self {
            Self::Register => "registro",
            Self::Configure => "configuração",
            Self::Start => "inicialização",
            Self::Shutdown => "encerramento",
        }
    }
}

impl fmt::Display for PluginStage {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.name())
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct PluginContext {
    plugin: String,
    stage: PluginStage,
}

impl fmt::Display for PluginContext {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "falha {} do plugin {}", self.stage.label(), self.plugin)
    }
}

/// Falha de plugin, com a causa original preservada.
///
/// Sem contexto o Display é exatamente a mensagem da causa, que é o formato
/// histórico desta API. Com contexto, a mensagem passa a ser
/// `falha no <estágio> do plugin <nome>: <causa>`.
#[derive(Debug, Clone)]
pub struct PluginError {
    context: Option<PluginContext>,
    reason: Rc<dyn Any>,
    text: String,
}

impl PluginError {
    /// Erro sem plugin associado, como no contrato histórico.
    pub fn new(message: impl Into<String>) -> Self {
        let text = message.into();
        Self {
            context: None,
            reason: Rc::new(text.clone()),
            text,
        }
    }

    /// Empacota uma causa tipada como falha de plugin, sem contexto.
    pub fn with_cause<E: Any + fmt::Display + fmt::Debug>(cause: E) -> Self {
        let text = cause.to_string();
        Self {
            context: None,
            reason: Rc::new(cause),
            text,
        }
    }

    /// Erro de um plugin em um estágio específico.
    pub fn at(plugin: impl Into<String>, stage: PluginStage, reason: impl Into<String>) -> Self {
        Self::new(reason).with_plugin(plugin, stage)
    }

    /// Acrescenta o contexto de plugin e estágio, preservando a causa.
    pub fn with_plugin(mut self, plugin: impl Into<String>, stage: PluginStage) -> Self {
        if self.context.is_none() {
            self.context = Some(PluginContext {
                plugin: plugin.into(),
                stage,
            });
        }
        self
    }

    /// Nome do plugin que falhou, quando conhecido.
    pub fn plugin(&self) -> Option<&str> {
        self.context.as_ref().map(|context| context.plugin.as_str())
    }

    /// Estágio em que a falha ocorreu, quando conhecido.
    pub fn stage(&self) -> Option<PluginStage> {
        self.context.as_ref().map(|context| context.stage)
    }

    /// Mensagem da causa, sem o prefixo de contexto.
    pub fn reason(&self) -> &str {
        &self.text
    }

    /// A causa original, quando o autor do erro forneceu um tipo concreto.
    pub fn cause<T: Any>(&self) -> Option<&T> {
        self.reason.downcast_ref::<T>()
    }
}

impl fmt::Display for PluginError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match &self.context {
            Some(context) => write!(f, "{context}: {}", self.text),
            None => f.write_str(&self.text),
        }
    }
}

impl Error for PluginError {}

impl From<String> for PluginError {
    fn from(message: String) -> Self {
        Self::new(message)
    }
}

impl From<&str> for PluginError {
    fn from(message: &str) -> Self {
        Self::new(message)
    }
}

/// Extensão nomeada, com ciclo de vida opcional.
///
/// `register` roda durante a instalação e só declara capacidades e serviços.
/// `configure` e `start` rodam na ordem de instalação; `shutdown` roda na
/// ordem inversa e apenas para plugins que iniciaram com sucesso.
pub trait Plugin {
    fn name(&self) -> &'static str;

    /// Declara capacidades e serviços. Precisa ser determinística e não deve
    /// abrir recursos.
    fn register(&self, _registry: &mut PluginRegistry) -> Result<(), PluginError> {
        Ok(())
    }

    /// Valida a configuração própria do plugin.
    fn configure(&self, _config: &TitanServerConfig) -> Result<(), PluginError> {
        Ok(())
    }

    /// Abre os recursos do plugin. Não deve bloquear por muito tempo: trabalho
    /// pesado pertence a uma tarefa em segundo plano.
    fn start(&self) -> Result<(), PluginError> {
        Ok(())
    }

    /// Libera os recursos do plugin.
    fn shutdown(&self) -> Result<(), PluginError> {
        Ok(())
    }
}

/// Rota HTTP contribuída por um plugin, com o router ainda apagado.
///
/// Definida aqui para que o core consiga acumular e validar conflitos de
/// prefixo sem conhecer HTTP: o valor opaco só é interpretado pelo crate que
/// serve as requisições (`ferrovia-server`).
#[derive(Clone)]
pub struct RouteContribution {
    /// Prefixo absoluto de montagem, por exemplo `/api/v1/demo`.
    pub path: String,
    /// Plugin que contribuiu a rota.
    pub owner: &'static str,
    /// Router do plugin, transportado sem tipo concreto.
    pub router: Rc<dyn Any>,
}

impl RouteContribution {
    /// Interpreta o router transportado. `None` quando o valor não é o tipo
    /// esperado pelo host, o que é um erro de programação do plugin.
    pub fn router_as<R: Any>(&self) -> Option<&R> {
        self.router.downcast_ref::<R>()
    }
}

impl fmt::Debug for RouteContribution {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        // O router é opaco aqui: mostramos apenas o que o core conhece.
        write!(f, "RouteContribution({}, {})", self.path, self.owner)
    }
}

/// Registro estático de plugins, capacidades e serviços.
///
/// `install` é atômico: um `register` que falha não deixa capacidades nem
/// serviços pela metade. `start_all` também é atômico: se um plugin falha, o
/// que já iniciou é encerrado em ordem inversa e as falhas de desfazimento
/// aparecem no erro retornado. `shutdown_all` é best-effort por decisão de
/// projeto: continua encerrando os demais plugins e agrega todas as falhas.
#[derive(Debug, Default, Clone)]
pub struct PluginRegistry {
    installed: Vec<InstalledPlugin>,
    capabilities: BTreeSet<String>,
    services: BTreeMap<String, StoredService>,
    routes: Vec<RouteContribution>,
    started: Vec<&'static str>,
}

#[derive(Clone)]
struct InstalledPlugin {
    name: &'static str,
    plugin: Rc<dyn Plugin>,
}

#[derive(Clone)]
struct StoredService {
    owner: &'static str,
    value: Rc<dyn Any>,
}

impl PluginRegistry {
    pub fn new() -> Self {
        Self::default()
    }

    /// Instala um plugin com ciclo de vida completo.
    ///
    /// Em caso de erro o registro permanece exatamente como estava.
    pub fn install<P: Plugin + 'static>(&mut self, plugin: P) -> Result<(), PluginError> {
        let name = plugin.name();
        if self.installed.iter().any(|entry| entry.name == name) {
            return Err(PluginError::at(
                name,
                PluginStage::Register,
                format!("plugin duplicado: {name}"),
            ));
        }

        // Um `register` pode declarar capacidades antes de falhar. Aplicamos as
        // mudanças em um clone para que a falha não vaze estado parcial.
        let plugin = Rc::new(plugin);
        let mut candidate = self.clone();
        plugin.register(&mut candidate)?;
        candidate.installed.push(InstalledPlugin { name, plugin });
        *self = candidate;
        Ok(())
    }

    /// Nomes instalados, na ordem de instalação.
    pub fn installed_plugins(&self) -> Vec<&'static str> {
        self.installed.iter().map(|entry| entry.name).collect()
    }

    /// Declara uma capacidade. Falha se outro plugin já a declarou.
    pub fn add_capability(&mut self, capability: impl Into<String>) -> Result<(), PluginError> {
        let capability = capability.into();
        if self.capabilities.contains(&capability) {
            return Err(PluginError::new(format!(
                "capacidade duplicada: {capability}"
            )));
        }
        self.capabilities.insert(capability);
        Ok(())
    }

    /// Capacidade já declarada por algum plugin.
    pub fn has_capability(&self, capability: &str) -> bool {
        self.capabilities.contains(capability)
    }

    /// Capacidades registradas, em ordem lexicográfica determinística.
    pub fn capabilities(&self) -> impl Iterator<Item = &str> {
        self.capabilities.iter().map(String::as_str)
    }

    /// Publica um serviço tipado, identificando o plugin dono.
    pub fn add_service<T: Any>(
        &mut self,
        name: impl Into<String>,
        owner: &'static str,
        value: T,
    ) -> Result<(), PluginError> {
        let name = name.into();
        if let Some(existing) = self.services.get(&name) {
            return Err(PluginError::new(format!(
                "serviço duplicado: {name} (declarado por {})",
                existing.owner
            )));
        }
        self.services.insert(
            name,
            StoredService {
                owner,
                value: Rc::new(value),
            },
        );
        Ok(())
    }

    /// Serviço publicado sob o nome dado, se o tipo bater.
    pub fn service<T: Any>(&self, name: &str) -> Option<&T> {
        self.services
            .get(name)
            .and_then(|service| service.value.downcast_ref::<T>())
    }

    /// Plugin que publicou o serviço, quando existir.
    pub fn service_owner(&self, name: &str) -> Option<&'static str> {
        self.services.get(name).map(|service| service.owner)
    }

    /// Nomes de serviços, em ordem lexicográfica determinística.
    pub fn service_names(&self) -> impl Iterator<Item = &str> {
        self.services.keys().map(String::as_str)
    }

    /// Contribui uma rota HTTP sob um prefixo absoluto.
    ///
    /// O prefixo é validado e não pode colidir com outra contribuição. Cada
    /// rota registrada também declara a capacidade `http:routes:<prefixo>`,
    /// para que a introspecção mostre o que a aplicação expõe.
    pub fn add_route<R: Any>(
        &mut self,
        owner: &'static str,
        path: impl Into<String>,
        router: R,
    ) -> Result<(), PluginError> {
        let path = path.into();
        validate_route_prefix(&path)?;
        if self.routes.iter().any(|route| route.path == path) {
            return Err(PluginError::new(format!("prefixo já registrado: {path}")));
        }
        self.capabilities
            .insert(format!("{HTTP_ROUTES_SERVICE}:{path}"));
        self.routes.push(RouteContribution {
            path,
            owner,
            router: Rc::new(router),
        });
        Ok(())
    }

    /// Rotas contribuídas, na ordem de registro.
    pub fn routes(&self) -> &[RouteContribution] {
        &self.routes
    }

    /// Remove as rotas já montadas pelo host, para não manter routers vivos
    /// depois de entregues ao servidor.
    pub fn take_routes(&mut self) -> Vec<RouteContribution> {
        std::mem::take(&mut self.routes)
    }

    /// Roda `configure` na ordem de instalação. Não altera o registro.
    pub fn configure_all(&self, config: &TitanServerConfig) -> Result<(), PluginError> {
        for entry in &self.installed {
            entry
                .plugin
                .configure(config)
                .map_err(|error| error.with_plugin(entry.name, PluginStage::Configure))?;
        }
        Ok(())
    }

    /// Roda `start` na ordem de instalação.
    ///
    /// Se um plugin falha, os que já iniciaram são encerrados em ordem
    /// inversa e nada permanece marcado como iniciado.
    pub fn start_all(&mut self) -> Result<(), PluginError> {
        if !self.started.is_empty() {
            return Err(PluginError::new(
                "os plugins já foram inicializados; encerre antes de reiniciar",
            ));
        }

        let mut started: Vec<&'static str> = Vec::new();
        for entry in &self.installed {
            match entry.plugin.start() {
                Ok(()) => started.push(entry.name),
                Err(error) => {
                    let mut failures = vec![error
                        .with_plugin(entry.name, PluginStage::Start)
                        .to_string()];
                    Self::unwind(&self.installed, &started, &mut failures);
                    self.started.clear();
                    // Mesmo quando o desfazimento corre bem, o operador precisa
                    // saber que o estado foi rollback e não há nada iniciado.
                    let mut message = failures.join(" | ");
                    if started.is_empty() {
                        message.push_str(" (nada foi desfeito: nenhum plugin havia iniciado)");
                    } else {
                        message.push_str(" (estado desfeito; nenhum plugin permanece iniciado)");
                    }
                    return Err(PluginError::new(message));
                }
            }
        }

        self.started = started;
        Ok(())
    }

    /// Roda `shutdown` na ordem inversa da inicialização.
    ///
    /// O estado de inicialização é descartado mesmo quando algum plugin falha:
    /// encerramento é best-effort e todas as falhas são agregadas no erro.
    pub fn shutdown_all(&mut self) -> Result<(), PluginError> {
        let mut failures: Vec<String> = Vec::new();
        for name in self.started.iter().rev() {
            if let Some(entry) = self.installed.iter().find(|entry| entry.name == *name) {
                if let Err(error) = entry.plugin.shutdown() {
                    failures.push(
                        error
                            .with_plugin(entry.name, PluginStage::Shutdown)
                            .to_string(),
                    );
                }
            }
        }
        self.started.clear();

        if failures.is_empty() {
            Ok(())
        } else {
            Err(PluginError::new(failures.join(" | ")))
        }
    }

    /// Plugins que iniciaram e ainda não encerraram, na ordem de inicialização.
    pub fn started_plugins(&self) -> Vec<&'static str> {
        self.started.clone()
    }

    /// Há plugins iniciados aguardando encerramento.
    pub fn is_started(&self) -> bool {
        !self.started.is_empty()
    }

    /// Encerra, em ordem inversa, os plugins já iniciados em um desfazimento.
    /// As falhas de desfazimento são coletadas no erro do estágio `start`.
    fn unwind(installed: &[InstalledPlugin], started: &[&'static str], failures: &mut Vec<String>) {
        for name in started.iter().rev() {
            if let Some(entry) = installed.iter().find(|entry| entry.name == *name) {
                if let Err(error) = entry.plugin.shutdown() {
                    failures.push(format!(
                        "{} (desfazimento da inicialização)",
                        error.with_plugin(entry.name, PluginStage::Shutdown)
                    ));
                }
            }
        }
    }
}

impl fmt::Debug for InstalledPlugin {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "InstalledPlugin({})", self.name)
    }
}

impl fmt::Debug for StoredService {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "StoredService(owner: {})", self.owner)
    }
}

/// Valida o prefixo absoluto de uma rota contribuída.
///
/// Um prefixo precisa ser absoluto, diferente da raiz, sem barra final, sem
/// barras duplicadas e sem query ou fragmento. A raiz é proibida porque
/// `nest("", ...)` colidiria com as rotas built-in da aplicação.
pub fn validate_route_prefix(path: &str) -> Result<(), PluginError> {
    let reason = if !path.starts_with('/') {
        Some(format!("prefixo precisa ser absoluto: {path:?}"))
    } else if path == "/" {
        Some(format!("o plugin não pode montar o prefixo raiz {path:?}"))
    } else if path.len() > 1 && path.ends_with('/') {
        Some(format!("prefixo não deve terminar em barra: {path:?}"))
    } else if path.contains("//") {
        Some(format!("prefixo contém barra duplicada: {path:?}"))
    } else if path.contains('?') || path.contains('#') {
        Some(format!(
            "prefixo não pode carregar query ou fragmento: {path:?}"
        ))
    } else {
        None
    };

    match reason {
        Some(reason) => Err(PluginError::new(reason)),
        None => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::{Plugin, PluginError, PluginRegistry, PluginStage};
    use crate::TitanServerConfig;
    use std::{
        cell::RefCell,
        sync::atomic::{AtomicUsize, Ordering},
    };

    thread_local! {
        /// Log partilhado pelos plugins de teste, na ordem em que foi escrito.
        // O inicializador já é `const`; o lint não reconhece a forma com o bloco
        // dentro da macro, e o atributo no `thread_local!` não chega até aqui.
        #[allow(clippy::missing_const_for_thread_local)]
        static LOG: RefCell<Vec<String>> = const { RefCell::new(Vec::new()) };
    }

    fn log(message: &str) {
        LOG.with(|log| log.borrow_mut().push(message.to_string()));
    }

    fn take_log() -> Vec<String> {
        LOG.with(|log| log.borrow_mut().drain(..).collect())
    }

    fn default_config() -> TitanServerConfig {
        TitanServerConfig::default()
    }

    struct JsonPlugin;
    impl Plugin for JsonPlugin {
        fn name(&self) -> &'static str {
            "json"
        }
        fn register(&self, registry: &mut PluginRegistry) -> Result<(), PluginError> {
            registry.add_capability("content-type:application/json")
        }
    }

    struct FailingPlugin;
    impl Plugin for FailingPlugin {
        fn name(&self) -> &'static str {
            "failing"
        }
        fn register(&self, registry: &mut PluginRegistry) -> Result<(), PluginError> {
            registry.add_capability("partial:must-not-leak")?;
            Err(PluginError::new("registration failed"))
        }
    }

    /// Plugin de ciclo de vida completo; o número controla os comportamentos
    /// de falha para que um único tipo sirva a vários cenários.
    struct LifecyclePlugin {
        name: &'static str,
        behaviour: &'static str,
        starts: AtomicUsize,
    }

    impl LifecyclePlugin {
        fn new(name: &'static str, behaviour: &'static str) -> Self {
            Self {
                name,
                behaviour,
                starts: AtomicUsize::new(0),
            }
        }

        /// `behaviour` é uma lista separada por vírgula, por exemplo
        /// `"start-fails,shutdown-fails"`.
        fn fails(&self, token: &str) -> bool {
            self.behaviour.split(',').any(|entry| entry.trim() == token)
        }
    }

    impl Plugin for LifecyclePlugin {
        fn name(&self) -> &'static str {
            self.name
        }

        fn register(&self, registry: &mut PluginRegistry) -> Result<(), PluginError> {
            log(&format!("register:{}", self.name));
            registry.add_capability(format!("capability:{}", self.name))
        }

        fn configure(&self, config: &TitanServerConfig) -> Result<(), PluginError> {
            log(&format!("configure:{}", self.name));
            if self.fails("configure-fails") {
                return Err(PluginError::new("porta fora da faixa permitida"));
            }
            if config.port == 0 && self.fails("configure-rejects-port-zero") {
                return Err(PluginError::new("porta zero é inválida"));
            }
            Ok(())
        }

        fn start(&self) -> Result<(), PluginError> {
            let attempt = self.starts.fetch_add(1, Ordering::SeqCst);
            log(&format!("start:{}:{}", self.name, attempt));
            if self.fails("start-fails") {
                return Err(PluginError::new("recurso indisponível"));
            }
            Ok(())
        }

        fn shutdown(&self) -> Result<(), PluginError> {
            log(&format!("shutdown:{}", self.name));
            if self.fails("shutdown-fails") {
                return Err(PluginError::new("tempo limite ao encerrar"));
            }
            Ok(())
        }
    }

    #[test]
    fn registers_capabilities_and_rejects_duplicate_names() {
        take_log();
        let mut registry = PluginRegistry::new();
        registry
            .install(JsonPlugin)
            .expect("first install succeeds");
        assert!(registry.has_capability("content-type:application/json"));
        assert!(registry.install(JsonPlugin).is_err());
        assert_eq!(registry.installed_plugins(), ["json"]);
    }

    #[test]
    fn failed_registration_rolls_back_all_registry_changes() {
        let mut registry = PluginRegistry::new();
        registry.add_capability("existing:stable").unwrap();

        let error = registry.install(FailingPlugin).unwrap_err();

        assert_eq!(error.to_string(), "registration failed");
        assert!(registry.has_capability("existing:stable"));
        assert!(!registry.has_capability("partial:must-not-leak"));
        assert!(registry.installed_plugins().is_empty());
    }

    #[test]
    fn capabilities_are_exposed_in_stable_sorted_order() {
        let mut registry = PluginRegistry::new();
        registry.add_capability("zeta").unwrap();
        registry.add_capability("alpha").unwrap();
        registry.add_capability("middle").unwrap();

        assert_eq!(
            registry.capabilities().collect::<Vec<_>>(),
            ["alpha", "middle", "zeta"]
        );
        assert!(registry.add_capability("alpha").is_err());
    }

    #[test]
    fn duplicate_capability_names_are_rejected() {
        let mut registry = PluginRegistry::new();
        registry.install(JsonPlugin).unwrap();
        registry.install(JsonPlugin).unwrap_err();
        assert_eq!(registry.installed_plugins().len(), 1);
    }

    #[test]
    fn lifecycle_runs_in_registration_order_and_shutdown_in_reverse() {
        take_log();
        let mut registry = PluginRegistry::new();
        registry
            .install(LifecyclePlugin::new("primeiro", "ok"))
            .unwrap();
        registry
            .install(LifecyclePlugin::new("segundo", "ok"))
            .unwrap();

        registry.configure_all(&default_config()).unwrap();
        registry.start_all().unwrap();
        assert_eq!(
            registry.started_plugins(),
            ["primeiro", "segundo"],
            "o estado de inicialização acompanha a ordem de registro"
        );
        registry.shutdown_all().unwrap();

        assert_eq!(
            take_log(),
            [
                "register:primeiro",
                "register:segundo",
                "configure:primeiro",
                "configure:segundo",
                "start:primeiro:0",
                "start:segundo:0",
                "shutdown:segundo",
                "shutdown:primeiro",
            ]
        );
        assert!(!registry.is_started());
    }

    #[test]
    fn start_failure_reports_plugin_and_stage_and_unwinds_the_rest() {
        take_log();
        let mut registry = PluginRegistry::new();
        registry
            .install(LifecyclePlugin::new("saudavel", "ok"))
            .unwrap();
        registry
            .install(LifecyclePlugin::new("quebrado", "start-fails"))
            .unwrap();
        registry
            .install(LifecyclePlugin::new("nao-iniciado", "ok"))
            .unwrap();

        let error = registry.start_all().unwrap_err();
        let message = error.to_string();

        assert!(
            message.contains("falha na inicialização do plugin quebrado"),
            "o erro precisa apontar o plugin e o estágio: {message}"
        );
        assert!(message.contains("recurso indisponível"), "{message}");
        assert!(
            message.contains("estado desfeito; nenhum plugin permanece iniciado"),
            "o rollback precisa ser afirmado no erro: {message}"
        );

        let events = take_log();
        assert!(
            events.contains(&"shutdown:saudavel".to_string()),
            "o plugin que já iniciou deve ser encerrado: {events:?}"
        );
        assert!(
            !events.contains(&"start:nao-iniciado:0".to_string()),
            "plugins depois da falha não devem iniciar: {events:?}"
        );
        assert!(
            !registry.is_started(),
            "nada pode permanecer marcado como iniciado"
        );
    }

    /// Primeiro plugin da lista falha ao iniciar: não há nada a desfazer, mas
    /// o erro precisa dizer isso explicitamente.
    #[test]
    fn first_plugin_failure_reports_that_nothing_had_started() {
        take_log();
        let mut registry = PluginRegistry::new();
        registry
            .install(LifecyclePlugin::new("primeiro", "start-fails"))
            .unwrap();
        registry
            .install(LifecyclePlugin::new("segundo", "ok"))
            .unwrap();

        let message = registry.start_all().unwrap_err().to_string();
        assert!(
            message.contains("nada foi desfeito: nenhum plugin havia iniciado"),
            "{message}"
        );
        let events = take_log();
        assert!(
            !events.iter().any(|event| event.starts_with("shutdown:")),
            "sem plugins iniciados não pode haver encerramento: {events:?}"
        );
    }

    /// Quando o próprio desfazimento falha, a falha de encerramento aparece
    /// no erro do estágio de inicialização, e não some.
    #[test]
    fn rollback_failures_are_reported_inside_the_start_error() {
        take_log();
        let mut registry = PluginRegistry::new();
        registry
            .install(LifecyclePlugin::new("saudavel", "shutdown-fails"))
            .unwrap();
        registry
            .install(LifecyclePlugin::new("quebrado", "start-fails"))
            .unwrap();

        let message = registry.start_all().unwrap_err().to_string();
        assert!(message.contains("recurso indisponível"), "{message}");
        assert!(
            message.contains("desfazimento da inicialização"),
            "a falha de rollback deve aparecer no erro: {message}"
        );
        assert!(message.contains("tempo limite ao encerrar"), "{message}");
        take_log();
    }

    #[test]
    fn configure_failure_names_the_plugin_and_leaves_no_state() {
        take_log();
        let mut registry = PluginRegistry::new();
        registry.install(LifecyclePlugin::new("bom", "ok")).unwrap();
        registry
            .install(LifecyclePlugin::new("ruim", "configure-fails"))
            .unwrap();

        let error = registry.configure_all(&default_config()).unwrap_err();
        assert_eq!(error.plugin(), Some("ruim"));
        assert_eq!(error.stage(), Some(PluginStage::Configure));
        assert_eq!(error.reason(), "porta fora da faixa permitida");
        assert_eq!(
            error.to_string(),
            "falha na configuração do plugin ruim: porta fora da faixa permitida"
        );
        assert_eq!(
            take_log(),
            [
                "register:bom",
                "register:ruim",
                "configure:bom",
                "configure:ruim"
            ]
        );
    }

    #[test]
    fn shutdown_is_best_effort_and_aggregates_every_failure() {
        take_log();
        let mut registry = PluginRegistry::new();
        registry
            .install(LifecyclePlugin::new("um", "shutdown-fails"))
            .unwrap();
        registry
            .install(LifecyclePlugin::new("dois", "ok"))
            .unwrap();
        registry
            .install(LifecyclePlugin::new("tres", "shutdown-fails"))
            .unwrap();
        registry.start_all().unwrap();
        take_log();

        let error = registry.shutdown_all().unwrap_err();
        let message = error.to_string();
        assert!(message.contains("encerramento do plugin tres"), "{message}");
        assert!(
            message.contains('|'),
            "as duas falhas devem aparecer: {message}"
        );

        let events = take_log();
        for expected in ["shutdown:tres", "shutdown:dois", "shutdown:um"] {
            assert!(events.contains(&expected.to_string()), "{events:?}");
        }
        assert!(
            !registry.is_started(),
            "o encerramento falho não pode deixar plugins marcados como iniciados"
        );
    }

    #[test]
    fn restart_requires_an_explicit_shutdown() {
        let mut registry = PluginRegistry::new();
        registry
            .install(LifecyclePlugin::new("unico", "ok"))
            .unwrap();
        registry.start_all().unwrap();

        assert!(
            registry.start_all().is_err(),
            "reiniciar sem encerrar deve falhar"
        );
        registry.shutdown_all().unwrap();
        registry.start_all().unwrap();
        assert_eq!(registry.started_plugins(), ["unico"]);
        registry.shutdown_all().unwrap();
    }

    #[test]
    fn services_are_typed_and_conflicts_name_the_owner() {
        let mut registry = PluginRegistry::new();
        registry
            .add_service("demo:value", "demo", 7_u32)
            .expect("first service wins");
        let conflict = registry
            .add_service("demo:value", "outro", 9_u32)
            .unwrap_err();
        assert!(
            conflict.reason().contains("declarado por demo"),
            "{conflict}"
        );

        assert_eq!(registry.service::<u32>("demo:value"), Some(&7));
        assert_eq!(registry.service::<String>("demo:value"), None);
        assert_eq!(registry.service_owner("demo:value"), Some("demo"));
        assert_eq!(registry.service_names().collect::<Vec<_>>(), ["demo:value"]);
    }

    #[test]
    fn routes_are_accumulated_and_validated_at_registration() {
        let mut registry = PluginRegistry::new();
        registry
            .add_route("demo", "/api/v1/demo", "router-a")
            .unwrap();

        assert_eq!(registry.routes().len(), 1);
        assert_eq!(registry.routes()[0].owner, "demo");
        assert_eq!(
            registry.routes()[0].router_as::<&str>(),
            Some(&"router-a"),
            "o host precisa recuperar o router pelo tipo certo"
        );
        assert!(registry.routes()[0].router_as::<u32>().is_none());
        assert!(registry.has_capability("http:routes:/api/v1/demo"));

        let conflict = registry
            .add_route("outro", "/api/v1/demo", "router-b")
            .unwrap_err();
        assert!(
            conflict.reason().contains("prefixo já registrado"),
            "{conflict}"
        );
        assert_eq!(
            registry.routes().len(),
            1,
            "nada pode ser acumulado duas vezes"
        );
    }

    #[test]
    fn malformed_route_prefixes_are_rejected_with_a_readable_reason() {
        let mut registry = PluginRegistry::new();
        for path in [
            "api/v1/demo",
            "/",
            "/api/v1/demo/",
            "/api//v1",
            "/api/v1?token=segredo",
            "/api/v1#frag",
        ] {
            let error = registry
                .add_route("demo", path, "router")
                .expect_err("{path} deveria ser rejeitado");
            assert!(
                error.reason().contains(&format!("{path:?}")),
                "a mensagem precisa citar o prefixo rejeitado {path:?}: {error}"
            );
        }
        assert!(registry.routes().is_empty());
    }

    #[test]
    fn taken_routes_leave_the_registry_empty() {
        let mut registry = PluginRegistry::new();
        registry
            .add_route("demo", "/api/v1/demo", "router-a")
            .unwrap();
        assert!(registry.has_capability("http:routes:/api/v1/demo"));

        let mounted = registry.take_routes();
        assert_eq!(mounted.len(), 1);
        assert!(
            registry.routes().is_empty(),
            "o host é o dono a partir daqui"
        );
        assert!(
            registry.has_capability("http:routes:/api/v1/demo"),
            "a capacidade continua como registro de introspecção"
        );
    }
}
