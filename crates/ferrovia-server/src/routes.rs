//! Montagem das rotas HTTP contribuídas por plugins do core.
//!
//! O core transporta os routers como valores opacos
//! ([`ferrovia_core::RouteContribution`]); este crate é o único que sabe que
//! aquele valor é um `axum::Router` e os monta no application router. A
//! montagem é atômica: a primeira contribuição inválida devolve o erro com o
//! plugin dono e o estágio de registro, e o router permanece como estava.

use axum::Router;
use ferrovia_core::{PluginError, PluginStage, TitanPluginRegistry};

/// Monta as rotas contribuídas pelos plugins instalados em `registry`.
///
/// O prefixo já foi validado no registro; aqui verifica-se apenas o que só o
/// host pode saber: se o valor transportado é de fato um `Router` e se ele
/// tem ao menos uma rota. As rotas montadas ficam marcadas pela capacidade
/// `http:routes:<prefixo>`, já declarada pelo core.
pub fn mount_plugin_routes(
    router: Router,
    registry: &mut TitanPluginRegistry,
) -> Result<Router, PluginError> {
    let mut candidate = router;
    for contribution in registry.take_routes() {
        let Some(plugin_router) = contribution.router_as::<Router>() else {
            return Err(PluginError::at(
                contribution.owner,
                PluginStage::Register,
                format!(
                    "a rota {} recebeu um valor que não é axum::Router",
                    contribution.path
                ),
            ));
        };
        if !plugin_router.has_routes() {
            return Err(PluginError::at(
                contribution.owner,
                PluginStage::Register,
                format!("router vazio para {}", contribution.path),
            ));
        }

        candidate = candidate.nest(&contribution.path, plugin_router.clone());
    }

    Ok(candidate)
}
