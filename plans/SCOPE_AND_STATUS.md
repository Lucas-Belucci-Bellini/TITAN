# Escopo e status

TITAN é um framework experimental `0.1.0` para APIs HTTP. Não é uma release 1.0 e não deve ser considerado pronto para exposição pública sem autenticação/autorização, rate limiting e revisão de segurança apropriados ao deployment.

## Status verificado em 2026-11-06

- CI Rust: formatação, workspace check, testes e Clippy.
- MSRV declarada `rust-version = "1.89"` verificada em workflow próprio.
- Auditoria de dependências RustSec integrada ao CI.
- Smoke test de processo em Linux: inicia o binário, aguarda o endpoint de saúde, envia SIGTERM e exige saída com código zero dentro do prazo e mensagem esperada de shutdown.
- Testes de integração HTTP e contrato de sucesso versionado em `/api/v1/hello`.
- Workflow de integração da família executa contrato HTTP contra o servidor TITAN.
- Ciclo de vida de plugins com registro de rotas, serviços e capacidades, com rollback de inicialização coberto por testes de integração.

Os resultados devem ser conferidos pelo SHA da execução. O smoke test de shutdown é limitado ao cenário de processo descrito; não é teste de carga ou prova de resiliência de produção.

## Implementado

- Core e servidor separados.
- Configuração validada, roteamento e middleware.
- Envelope de erro JSON e validação de payload.
- Event bus em memória e registro estático de plugins.
- Plugins registrando rotas, serviços e capacidades, com `configure`/`start`/`shutdown` e desfazimento da inicialização.
- Encerramento gracioso por Ctrl+C e SIGTERM em Unix.

## Ainda não implementado

- Descoberta dinâmica de plugins e isolamento de falha em runtime.
- Persistência, pool de conexões e migrations.
- Autenticação/autorização e rate limiting.
- Métricas Prometheus, OpenAPI e política de estabilidade 1.0.

## Prioridades atuais

1. Concluir revisão de segurança antes de qualquer alegação de produção.
2. Avaliar persistência e observabilidade conforme casos de uso reais.
3. Definir política de compatibilidade para o contrato de plugins já publicado em `0.1`.
