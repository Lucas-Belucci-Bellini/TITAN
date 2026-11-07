use ferrovia_core::TitanServerConfig;
use tracing_subscriber::EnvFilter;

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    tracing_subscriber::fmt()
        .with_env_filter(
            EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info")),
        )
        .init();

    let config = TitanServerConfig::from_env()?;
    // O exemplo oficial não instala plugins; `serve` aceita um registry com
    // plugins reais para aplicações que precisem de extensibilidade.
    ferrovia_server::serve(&config, ferrovia_core::TitanPluginRegistry::new()).await?;

    Ok(())
}
