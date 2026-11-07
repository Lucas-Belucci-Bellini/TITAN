# Roadmap — TITAN (pacotes atuais: ferrovia-*)

## Fase 0 — Fundação

- [x] Workspace e divisão core/server.
- [x] Configuração por ambiente e validação da porta.
- [x] Event bus em memória.
- [x] Registro estático de plugins.
- [x] Rotas de exemplo, logging e encerramento gracioso.
- [x] Testes nativos e de integração HTTP.
- [x] CI com formatação, check, testes e Clippy.
- [x] Verificação da MSRV declarada (Rust 1.89).
- [x] Auditoria automatizada de dependências.

**Saída:** skeleton de API reproduzível em CI.

## Fase 1 — Contratos HTTP

- [x] Modelo padronizado de erro JSON.
- [x] Validação de payloads e exemplos de DTO.
- [x] Testes de integração para status codes e formato das respostas.
- [x] Middleware de request ID, timeout, limite de body e tracing.
- [x] Política CORS opcional, com origens explícitas.
- [x] Endpoint de sucesso versionado `/api/v1/hello` com envelope `meta.api_version`.
- [x] Smoke test HTTP de contrato executado contra servidor TITAN real no workflow de integração da família.

**Saída:** contrato HTTP demonstrável em ambiente de desenvolvimento.

## Fase 2 — Extensibilidade real

- [x] Contrato estável para registrar rotas e estado a partir de plugins.
- [x] Ordem de inicialização e encerramento de plugins.
- [x] Configuração de capacidades e conflito de nomes.
- [x] Testes de plug-in falhando parcialmente e rollback da inicialização.

**Saída:** plugins estáticos úteis sem dependência circular.

**Como foi medido:** `PluginRegistry` guarda capacidades, serviços e rotas; `app_with_plugins`
configura, monta as rotas e aplica o middleware antes de abrir porta, e `serve` inicia e encerra
os plugins em ordem inversa. `crates/ferrovia-server/tests/plugin_lifecycle.rs` exerce rota de
plugin servida, erro de configuração contextualizado, desfazimento de `start` e encerramento
melhor-esforço. O router do plugin chega ao servidor apagado de tipo (`RouteContribution`), o que
mantém `ferrovia-core` independente de HTTP.

## Fase 3 — Dados e domínio

- [ ] Trait de serviço/repositório para separar domínio de HTTP.
- [ ] Escolher integração inicial com banco com base no uso real.
- [ ] Pool de conexões, migrations e consultas parametrizadas.
- [ ] Transações e testes com banco efêmero.

**Saída:** API CRUD exemplo com persistência.

## Fase 4 — Segurança e observabilidade

- [ ] Modelo de autenticação e autorização separado.
- [ ] Rate limiting e limites de concorrência.
- [ ] Métricas, readiness e liveness.
- [ ] OpenAPI/documentação de endpoints.
- [ ] Testes de carga e threat modeling.

**Saída:** release candidata somente após revisão de segurança e operacional.

## Fase 5 — Ferramentas e versão 1.0

- [ ] CLI para criar módulos e serviços.
- [ ] Política de compatibilidade semântica.
- [ ] Guia de upgrade e exemplos de produção.
- [ ] Checklist operacional e política de divulgação de vulnerabilidades.
- [ ] Publicar `1.0` apenas após critérios de segurança, testes e estabilidade de API.

**Limite atual:** o smoke test de SIGTERM comprova encerramento do processo em Linux sob o cenário testado; não substitui benchmarks, testes de carga ou revisão de prontidão para produção.
