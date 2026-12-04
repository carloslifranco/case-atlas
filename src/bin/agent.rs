//! Agente: recebe uma pergunta, chama o modelo com uma ferramenta de busca e deixa o modelo
//! decidir que buscas fazer, até ele responder (tool calling).
//!
//! POST /ask  { "user_id": "u01", "question": "Quais negócios em proposta temos em Curitiba?" }
//!
//! Trace de uma tarefa (um trace só, da pergunta à resposta):
//!   agent.task                         a tarefa inteira; resumo: chamadas, tokens, custo, resultado
//!   ├─ chat <modelo>                   uma chamada ao modelo: tokens, custo, motivo de parada
//!   │  └─ llm.retry_wait               espera antes de tentar de novo, depois de um 429 ou 5xx
//!   ├─ execute_tool buscar_registros   uma busca pedida pelo modelo
//!   │  └─ POST /search                 (search-api) SELECT, authz.filter, authz.check × N
//!   ├─ chat <modelo>                   o modelo lê o resultado e responde, ou pede outra busca
//!   └─ ...
//!
//! Fica FORA da telemetria: o texto da pergunta, o texto da resposta, os valores que o
//! modelo passou para a busca e o id do usuário em claro (vai um hash com chave secreta).

use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use anyhow::{Context as _, Result};
use axum::extract::State;
use axum::http::HeaderMap;
use axum::routing::post;
use axum::{Json, Router};
use case_atlas::telemetry;
use hmac::{Hmac, KeyInit, Mac};
use opentelemetry::metrics::{Counter, Histogram};
use opentelemetry::trace::{Status, TraceContextExt};
use opentelemetry::{KeyValue, global};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::Sha256;
use tracing::field::Empty;
use tracing::{Instrument, Span, error, info, info_span, warn};
use tracing_opentelemetry::OpenTelemetrySpanExt;

const TOOL_NAME: &str = "buscar_registros";
const MAX_RETRIES: u32 = 3;

const SYSTEM_PROMPT: &str = "Você é o assistente de CRM de um time de vendas. Responda em português, \
em poucas frases. Use a ferramenta buscar_registros para consultar os dados e não invente registros. \
Para perguntas de contagem (\"quantos...\"), use o campo total_visible. \
Se a busca não trouxer resultados, diga isso.";

struct Config {
    base_url: String,
    api_key: String,
    model: String,
    /// Preço de referência (US$ por milhão de tokens) para estimar o custo. Com modelo
    /// gratuito o custo real é zero; usamos o preço da versão paga do mesmo modelo.
    price_input_per_mtok: f64,
    price_output_per_mtok: f64,
    search_url: String,
    hash_key: Vec<u8>,
    max_turns: usize,
}

struct App {
    http: reqwest::Client,
    cfg: Config,
    metrics: Metrics,
}

#[derive(Deserialize)]
struct AskRequest {
    user_id: String,
    question: String,
}

#[derive(Serialize)]
struct AskResponse {
    answer: Option<String>,
    outcome: &'static str,
    error_type: Option<&'static str>,
    trace_id: String,
    duration_ms: u64,
    #[serde(flatten)]
    stats: TaskStats,
}

/// Resumo de uma tarefa. Os mesmos números vão para os atributos do span `agent.task`.
#[derive(Default, Serialize)]
struct TaskStats {
    turns: usize,
    llm_calls: u64,
    tool_calls: u64,
    retries: u64,
    input_tokens: u64,
    output_tokens: u64,
    cost_usd: f64,
    records_returned: u64,
    tool_result_bytes: u64,
    /// Buscas que falharam (o erro volta ao modelo como texto e a tarefa segue).
    tool_errors: u64,
}

/// Por que uma tarefa falhou. `kind` vira o atributo `error.type`.
struct Failure {
    kind: &'static str,
    message: String,
}

impl Failure {
    fn new(kind: &'static str, message: impl Into<String>) -> Self {
        Self { kind, message: message.into() }
    }
}

#[tokio::main]
async fn main() -> Result<()> {
    let _telemetry = telemetry::init("agent")?;

    let env = |name: &str, default: &str| std::env::var(name).ok().filter(|v| !v.is_empty()).unwrap_or(default.into());
    let cfg = Config {
        base_url: env("LLM_BASE_URL", "https://openrouter.ai/api/v1"),
        api_key: std::env::var("OPENROUTER_API_KEY")
            .ok()
            .filter(|v| !v.is_empty())
            .context("defina OPENROUTER_API_KEY no arquivo .env")?,
        model: env("LLM_MODEL", "nvidia/nemotron-3.5-lightning:free"),
        price_input_per_mtok: env("LLM_PRICE_INPUT_PER_MTOK", "0.06").parse()?,
        price_output_per_mtok: env("LLM_PRICE_OUTPUT_PER_MTOK", "0.16").parse()?,
        search_url: format!("{}/search", env("SEARCH_API_URL", "http://search-api:8001")),
        hash_key: env("TELEMETRY_HASH_KEY", "troque-esta-chave-em-producao").into_bytes(),
        max_turns: env("AGENT_MAX_TURNS", "6").parse()?,
    };
    info!(model = %cfg.model, "agente usando o modelo");

    let http = reqwest::Client::builder().timeout(Duration::from_secs(120)).build()?;
    let app = Arc::new(App { http, cfg, metrics: Metrics::new() });

    let router = Router::new().route("/ask", post(ask)).with_state(app);
    let listener = tokio::net::TcpListener::bind("0.0.0.0:8000").await?;
    info!("agente ouvindo na porta 8000");
    axum::serve(listener, router).with_graceful_shutdown(telemetry::shutdown_signal()).await?;
    Ok(())
}

/// Uma tarefa: da pergunta à resposta. Este span é a raiz do trace.
async fn ask(State(app): State<Arc<App>>, Json(req): Json<AskRequest>) -> Json<AskResponse> {
    let span = info_span!(
        "agent.task",
        otel.kind = "server",
        user.hash = %user_hash(&app.cfg.hash_key, &req.user_id),
        question.length = req.question.chars().count() as i64,
        gen_ai.request.model = %app.cfg.model,
        agent.outcome = Empty,
        error.type = Empty,
        agent.turns = Empty,
        agent.llm_calls = Empty,
        agent.tool_calls = Empty,
        agent.retries = Empty,
        gen_ai.usage.input_tokens = Empty,
        gen_ai.usage.output_tokens = Empty,
        agent.cost_usd = Empty,
        agent.records_returned = Empty,
        agent.tool_result_bytes = Empty,
        agent.tool_errors = Empty,
        answer.length = Empty,
        elapsed_ms = Empty,
    );
    let trace_id = span.context().span().span_context().trace_id().to_string();

    let start = Instant::now();
    let mut stats = TaskStats::default();
    let result = run_task(&app, &req, &mut stats).instrument(span.clone()).await;
    let elapsed = start.elapsed();
    telemetry::record_elapsed(&span, start);

    let (outcome, error_type, answer) = match result {
        Ok(answer) => ("ok", None, Some(answer)),
        Err(failure) => {
            span.set_status(Status::error(failure.message.clone()));
            span.in_scope(|| error!(error.type = failure.kind, error = %failure.message, "tarefa falhou"));
            ("failed", Some(failure.kind), None)
        }
    };

    span.record("agent.outcome", outcome);
    if let Some(kind) = error_type {
        span.record("error.type", kind);
    }
    // Números vão como i64: o tracing-opentelemetry grava u64/usize como texto, e aí
    // consultas numéricas no Tempo (ex.: `{ span.agent.llm_calls > 4 }`) não funcionariam.
    span.record("agent.turns", stats.turns as i64);
    span.record("agent.llm_calls", stats.llm_calls as i64);
    span.record("agent.tool_calls", stats.tool_calls as i64);
    span.record("agent.retries", stats.retries as i64);
    span.record("gen_ai.usage.input_tokens", stats.input_tokens as i64);
    span.record("gen_ai.usage.output_tokens", stats.output_tokens as i64);
    span.record("agent.cost_usd", stats.cost_usd);
    span.record("agent.records_returned", stats.records_returned as i64);
    span.record("agent.tool_result_bytes", stats.tool_result_bytes as i64);
    span.record("answer.length", answer.as_ref().map_or(0, |a| a.chars().count()) as i64);

    span.record("agent.tool_errors", stats.tool_errors as i64);

    let attrs = [KeyValue::new("agent.outcome", outcome), KeyValue::new("error.type", error_type.unwrap_or(""))];
    // No contador, uma resposta com busca falhando não conta como sucesso (veja TOOL_ERROR).
    let counted_error = error_type.unwrap_or(if stats.tool_errors > 0 { TOOL_ERROR } else { "" });
    app.metrics.tasks.add(1, &task_attrs(outcome, counted_error));
    app.metrics.task_duration.record(elapsed.as_secs_f64(), &attrs);
    app.metrics.task_llm_calls.record(stats.llm_calls, &attrs);
    app.metrics.task_tool_calls.record(stats.tool_calls, &attrs);
    app.metrics.task_cost.record(stats.cost_usd, &attrs);

    span.in_scope(|| {
        info!(
            outcome,
            duration_ms = elapsed.as_millis() as u64,
            llm_calls = stats.llm_calls,
            tool_calls = stats.tool_calls,
            input_tokens = stats.input_tokens,
            output_tokens = stats.output_tokens,
            cost_usd = stats.cost_usd,
            "tarefa concluída"
        )
    });

    Json(AskResponse {
        answer,
        outcome,
        error_type,
        trace_id,
        duration_ms: elapsed.as_millis() as u64,
        stats,
    })
}

/// O laço do agente: chama o modelo; se ele pedir buscas, executa e devolve o resultado;
/// repete até ele responder em texto, ou até `max_turns` chamadas.
async fn run_task(app: &App, req: &AskRequest, stats: &mut TaskStats) -> Result<String, Failure> {
    let mut messages = vec![
        json!({ "role": "system", "content": SYSTEM_PROMPT }),
        json!({ "role": "user", "content": req.question }),
    ];
    for turn in 1..=app.cfg.max_turns {
        stats.turns = turn;
        let message = chat(app, &messages, turn, stats).await?;
        let tool_calls = message["tool_calls"].as_array().cloned().unwrap_or_default();
        messages.push(message.clone());

        if tool_calls.is_empty() {
            let answer = message["content"].as_str().unwrap_or_default().trim().to_string();
            if answer.is_empty() {
                return Err(Failure::new("empty_answer", "o modelo terminou sem texto e sem chamar ferramenta"));
            }
            return Ok(answer);
        }
        for call in &tool_calls {
            let content = execute_tool(app, &req.user_id, call, stats).await;
            messages.push(json!({ "role": "tool", "tool_call_id": call["id"], "content": content }));
        }
    }
    Err(Failure::new("max_turns", format!("o modelo não respondeu em {} chamadas", app.cfg.max_turns)))
}

/// Uma chamada ao modelo, com novas tentativas em 429 (limite de uso) e 5xx.
/// Devolve a mensagem do assistente (texto ou pedidos de ferramenta).
async fn chat(app: &App, messages: &[Value], turn: usize, stats: &mut TaskStats) -> Result<Value, Failure> {
    let span = info_span!(
        "chat",
        otel.name = %format!("chat {}", app.cfg.model),
        otel.kind = "client",
        gen_ai.operation.name = "chat",
        gen_ai.provider.name = "openrouter",
        gen_ai.request.model = %app.cfg.model,
        agent.turn = turn as i64,
        gen_ai.request.message_count = messages.len() as i64,
        gen_ai.response.model = Empty,
        gen_ai.response.finish_reasons = Empty,
        openrouter.upstream_provider = Empty,
        gen_ai.usage.input_tokens = Empty,
        gen_ai.usage.output_tokens = Empty,
        gen_ai.usage.reasoning_tokens = Empty,
        llm.cost_usd = Empty,
        llm.billed_cost_usd = Empty,
        llm.retries = Empty,
        http.response.status_code = Empty,
        error.type = Empty,
        elapsed_ms = Empty,
    );
    let body = json!({
        "model": app.cfg.model,
        "messages": messages,
        "tools": tools(),
        "tool_choice": "auto",
        "temperature": 0,
    });

    let start = Instant::now();
    let result = async move {
        let mut retries = 0;
        let (response, attempt_secs) = loop {
            let attempt_start = Instant::now();
            let sent = app
                .http
                .post(format!("{}/chat/completions", app.cfg.base_url))
                .bearer_auth(&app.cfg.api_key)
                .json(&body)
                .send()
                .await;
            let resp = match sent {
                Ok(resp) => resp,
                Err(err) if err.is_timeout() => return Err(fail_chat("timeout", err.to_string())),
                Err(err) => return Err(fail_chat("network_error", err.to_string())),
            };
            let status = resp.status().as_u16();
            Span::current().record("http.response.status_code", status as i64);
            if resp.status().is_success() {
                // O OpenRouter manda o status 200 logo e segura o corpo enquanto o modelo gera; se o
                // limite de 120 s estoura aqui, é timeout, não resposta malformada (visto no base-c5/a2).
                let json: Value = resp.json().await.map_err(|e| {
                    let kind = if e.is_timeout() { "timeout" } else { "bad_response" };
                    fail_chat(kind, e.to_string())
                })?;
                break (json, attempt_start.elapsed().as_secs_f64());
            }

            let delay = retry_delay(resp.headers(), retries);
            let text = resp.text().await.unwrap_or_default();
            let retryable = status == 429 || status >= 500;
            if !retryable || retries >= MAX_RETRIES {
                let kind = if status == 429 { "rate_limited" } else { "llm_http_error" };
                return Err(fail_chat(kind, format!("HTTP {status}: {}", truncate(&text, 300))));
            }
            retries += 1;
            stats.retries += 1;
            Span::current().record("llm.retries", retries as i64);
            app.metrics.llm_retries.add(1, &[KeyValue::new("http.response.status_code", status as i64)]);
            wait_before_retry(status, delay).await;
        };

        // O OpenRouter pode responder 200 com um erro do provedor no corpo.
        if let Some(err) = response.get("error") {
            return Err(fail_chat("provider_error", truncate(&err.to_string(), 300)));
        }
        let choice = &response["choices"][0];
        if choice.is_null() {
            return Err(fail_chat("bad_response", "resposta sem choices"));
        }

        let usage = &response["usage"];
        let input = usage["prompt_tokens"].as_u64().unwrap_or(0);
        let output = usage["completion_tokens"].as_u64().unwrap_or(0);
        let cost = (input as f64 * app.cfg.price_input_per_mtok + output as f64 * app.cfg.price_output_per_mtok) / 1e6;
        let finish = choice["finish_reason"].as_str().unwrap_or("");

        let span = Span::current();
        span.record("gen_ai.response.model", response["model"].as_str().unwrap_or(""));
        span.record("gen_ai.response.finish_reasons", finish);
        span.record("openrouter.upstream_provider", response["provider"].as_str().unwrap_or(""));
        span.record("gen_ai.usage.input_tokens", input as i64);
        span.record("gen_ai.usage.output_tokens", output as i64);
        // Tokens de "raciocínio": estão dentro dos de saída e são pagos, mas não aparecem no texto.
        if let Some(reasoning) = usage["completion_tokens_details"]["reasoning_tokens"].as_i64() {
            span.record("gen_ai.usage.reasoning_tokens", reasoning);
        }
        // Custo estimado (tokens x preço de referência) e o que o OpenRouter de fato cobrou (zero no gratuito).
        span.record("llm.cost_usd", cost);
        if let Some(billed) = usage["cost"].as_f64() {
            span.record("llm.billed_cost_usd", billed);
        }

        let model = KeyValue::new("gen_ai.request.model", app.cfg.model.clone());
        app.metrics.llm_duration.record(attempt_secs, &[model.clone()]);
        app.metrics.token_usage.record(input, &[model.clone(), KeyValue::new("gen_ai.token.type", "input")]);
        app.metrics.token_usage.record(output, &[model, KeyValue::new("gen_ai.token.type", "output")]);

        stats.llm_calls += 1;
        stats.input_tokens += input;
        stats.output_tokens += output;
        stats.cost_usd += cost;
        info!(turn, input_tokens = input, output_tokens = output, finish_reason = finish, "modelo respondeu");
        Ok(choice["message"].clone())
    }
    .instrument(span.clone())
    .await;
    telemetry::record_elapsed(&span, start);
    result
}

/// Marca o span da chamada como erro e devolve a falha.
fn fail_chat(kind: &'static str, message: impl Into<String>) -> Failure {
    let failure = Failure::new(kind, message);
    let span = Span::current();
    span.record("error.type", kind);
    span.set_status(Status::error(failure.message.clone()));
    failure
}

/// Quanto esperar antes de tentar de novo: `Retry-After` (segundos), se vier; senão
/// `X-RateLimit-Reset` (epoch em ms); senão 2 s, 4 s, 8 s. Nunca mais que 60 s.
fn retry_delay(headers: &HeaderMap, retries: u32) -> Duration {
    let header = |name: &str| headers.get(name).and_then(|v| v.to_str().ok()).map(str::to_string);
    let retry_after = header("retry-after").and_then(|v| v.parse::<f64>().ok()).map(Duration::from_secs_f64);
    let reset = header("x-ratelimit-reset").and_then(|v| v.parse::<u64>().ok()).and_then(|reset_ms| {
        let now_ms = SystemTime::now().duration_since(UNIX_EPOCH).ok()?.as_millis() as u64;
        reset_ms.checked_sub(now_ms).map(Duration::from_millis)
    });
    retry_after
        .or(reset)
        .unwrap_or(Duration::from_secs(2u64.pow(retries + 1)))
        .min(Duration::from_secs(60))
}

/// A espera vira um span próprio: no trace dá para ver quanto da tarefa foi só fila.
async fn wait_before_retry(status: u16, delay: Duration) {
    let delay_ms = delay.as_millis() as i64;
    let span = info_span!(
        "llm.retry_wait",
        http.response.status_code = status as i64,
        retry.delay_ms = delay_ms,
        elapsed_ms = Empty
    );
    async move {
        let start = Instant::now();
        warn!(status, delay_ms, "o modelo recusou a chamada; esperando para tentar de novo");
        tokio::time::sleep(delay).await;
        telemetry::record_elapsed(&Span::current(), start);
    }
    .instrument(span)
    .await
}

/// Executa um pedido de ferramenta do modelo. Erros voltam para o modelo como texto,
/// para ele poder corrigir o pedido ou explicar o problema.
async fn execute_tool(app: &App, user_id: &str, call: &Value, stats: &mut TaskStats) -> String {
    let name = call["function"]["name"].as_str().unwrap_or("");
    let span = info_span!(
        "execute_tool",
        otel.name = %format!("execute_tool {name}"),
        gen_ai.operation.name = "execute_tool",
        gen_ai.tool.name = name,
        gen_ai.tool.call.id = call["id"].as_str().unwrap_or(""),
        search.filters = Empty,
        search.kind = Empty,
        search.stage = Empty,
        search.limit = Empty,
        tool.records = Empty,
        tool.total_visible = Empty,
        tool.result.bytes = Empty,
        error.type = Empty,
        elapsed_ms = Empty,
    );
    let start = Instant::now();
    let content = async move {
        stats.tool_calls += 1;
        let arguments = call["function"]["arguments"].as_str().unwrap_or("{}");
        let content = match search(app, user_id, name, arguments, stats).await {
            Ok(text) => text,
            Err(failure) => {
                stats.tool_errors += 1;
                let span = Span::current();
                span.record("error.type", failure.kind);
                span.set_status(Status::error(failure.message.clone()));
                warn!(error.type = failure.kind, error = %failure.message, "ferramenta falhou");
                json!({ "erro": failure.message }).to_string()
            }
        };
        Span::current().record("tool.result.bytes", content.len() as i64);
        stats.tool_result_bytes += content.len() as u64;
        content
    }
    .instrument(span.clone())
    .await;
    telemetry::record_elapsed(&span, start);
    content
}

/// Chama a API de busca, levando o trace junto no cabeçalho `traceparent`.
async fn search(app: &App, user_id: &str, name: &str, arguments: &str, stats: &mut TaskStats) -> Result<String, Failure> {
    if name != TOOL_NAME {
        return Err(Failure::new("unknown_tool", format!("ferramenta desconhecida: {name}")));
    }
    let mut args: Value =
        serde_json::from_str(arguments).map_err(|e| Failure::new("bad_tool_arguments", e.to_string()))?;
    let Some(fields) = args.as_object_mut() else {
        return Err(Failure::new("bad_tool_arguments", "os argumentos não são um objeto JSON"));
    };
    // Na telemetria: os nomes de todos os filtros usados, e os valores só dos que vêm de uma
    // lista fechada (kind, stage) e do limit. Texto livre (text, city) fica de fora.
    let filters: Vec<&str> = ["text", "kind", "stage", "city", "min_amount"]
        .into_iter()
        .filter(|f| fields.get(*f).is_some_and(|v| !v.is_null()))
        .collect();
    let span = Span::current();
    span.record("search.filters", filters.join(","));
    for (field, attr) in [("kind", "search.kind"), ("stage", "search.stage")] {
        if let Some(value) = fields.get(field).and_then(Value::as_str) {
            span.record(attr, value);
        }
    }
    if let Some(limit) = fields.get("limit").and_then(Value::as_i64) {
        span.record("search.limit", limit);
    }
    // O usuário vem da tarefa, nunca do modelo: o modelo não escolhe em nome de quem busca.
    fields.insert("user_id".into(), json!(user_id));

    let mut headers = HeaderMap::new();
    telemetry::inject_context(&Span::current().context(), &mut headers);
    let resp = app
        .http
        .post(&app.cfg.search_url)
        .headers(headers)
        .json(&args)
        .send()
        .await
        .map_err(|e| Failure::new("search_unavailable", e.to_string()))?;
    let status = resp.status();
    let text = resp.text().await.map_err(|e| Failure::new("search_unavailable", e.to_string()))?;
    if !status.is_success() {
        return Err(Failure::new("search_error", format!("busca respondeu {status}: {}", truncate(&text, 300))));
    }

    let parsed: Value = serde_json::from_str(&text).unwrap_or_default();
    let records = parsed["records"].as_array().map_or(0, |r| r.len()) as u64;
    stats.records_returned += records;
    Span::current().record("tool.records", records as i64);
    Span::current().record("tool.total_visible", parsed["total_visible"].as_i64().unwrap_or(0));
    info!(records, "busca executada");
    Ok(text)
}

/// A ferramenta que o modelo pode chamar. Os nomes dos campos são os mesmos da API de busca.
fn tools() -> Value {
    json!([{
        "type": "function",
        "function": {
            "name": TOOL_NAME,
            "description": "Busca registros do CRM (contas, contatos e negócios) que o usuário pode ver. \
                Devolve até `limit` registros, do mais recente para o mais antigo, e `total_visible`: \
                quantos registros visíveis batem com os filtros. Todos os filtros são opcionais.",
            "parameters": {
                "type": "object",
                "properties": {
                    "text": { "type": "string", "description": "Texto para procurar no título, no nome da empresa e nas notas" },
                    "kind": { "type": "string", "enum": ["conta", "contato", "negocio"], "description": "Tipo de registro" },
                    "stage": {
                        "type": "string",
                        "enum": ["prospeccao", "qualificacao", "proposta", "negociacao", "ganho", "perdido"],
                        "description": "Etapa do funil de vendas (só para negócios)"
                    },
                    "city": { "type": "string", "description": "Cidade, por exemplo \"Curitiba\"" },
                    "min_amount": { "type": "integer", "description": "Valor mínimo do negócio, em reais" },
                    "limit": { "type": "integer", "description": "Quantos registros devolver (padrão 10, máximo 50)" }
                }
            }
        }
    }])
}

/// Pseudônimo do usuário: HMAC-SHA256 com chave secreta, 16 caracteres hex. Permite agrupar
/// as tarefas de um mesmo usuário sem guardar quem ele é. Sem a chave, um hash simples de
/// "u01" seria fácil de reverter testando todos os ids possíveis.
fn user_hash(key: &[u8], user_id: &str) -> String {
    let mut mac = Hmac::<Sha256>::new_from_slice(key).expect("HMAC aceita chave de qualquer tamanho");
    mac.update(user_id.as_bytes());
    mac.finalize().into_bytes()[..8].iter().map(|b| format!("{b:02x}")).collect()
}

fn task_attrs(outcome: &'static str, error_type: &'static str) -> [KeyValue; 2] {
    [KeyValue::new("agent.outcome", outcome), KeyValue::new("error.type", error_type)]
}

fn truncate(text: &str, max_chars: usize) -> String {
    text.chars().take(max_chars).collect()
}

/// Todos os `error.type` com que uma tarefa pode falhar. O contador `agent.tasks` nasce em zero
/// para cada um (veja `Metrics::new`). Um tipo novo precisa entrar nesta lista.
const TASK_ERROR_TYPES: [&str; 8] = [
    "timeout",
    "network_error",
    "bad_response",
    "provider_error",
    "rate_limited",
    "llm_http_error",
    "empty_answer",
    "max_turns",
];

/// `error.type` de uma tarefa que respondeu, mas com alguma busca falhando (ex.: OpenFGA fora do
/// ar). O modelo recebe o erro como texto e responde mesmo assim; para o usuário, é uma resposta
/// sem os dados, então conta contra o SLO de sucesso.
const TOOL_ERROR: &str = "tool_error";

struct Metrics {
    tasks: Counter<u64>,
    task_duration: Histogram<f64>,
    task_llm_calls: Histogram<u64>,
    task_tool_calls: Histogram<u64>,
    task_cost: Histogram<f64>,
    llm_duration: Histogram<f64>,
    token_usage: Histogram<u64>,
    llm_retries: Counter<u64>,
}

impl Metrics {
    fn new() -> Self {
        let meter = global::meter("agent");
        let counts = vec![0.0, 1.0, 2.0, 3.0, 4.0, 5.0, 6.0, 8.0, 10.0];

        let tasks = meter
            .u64_counter("agent.tasks")
            .with_unit("{task}")
            .with_description("Tarefas concluídas, por resultado e tipo de erro (base dos alertas de falha)")
            .build();
        // Cada combinação começa em zero. Sem isso, a série de um erro novo nasce já valendo 1 (ou
        // mais), e increase() no Prometheus não vê essa primeira subida: um surto de um tipo de
        // falha que nunca tinha acontecido passaria em branco no alerta (visto no base-c5).
        tasks.add(0, &task_attrs("ok", ""));
        tasks.add(0, &task_attrs("ok", TOOL_ERROR));
        for kind in TASK_ERROR_TYPES {
            tasks.add(0, &task_attrs("failed", kind));
        }

        Self {
            tasks,
            task_duration: meter
                .f64_histogram("agent.task.duration")
                .with_unit("s")
                .with_description("Duração de cada tarefa, da pergunta à resposta")
                .with_boundaries(vec![0.5, 1.0, 2.0, 5.0, 10.0, 15.0, 20.0, 30.0, 60.0, 120.0, 300.0])
                .build(),
            task_llm_calls: meter
                .u64_histogram("agent.task.llm_calls")
                .with_unit("{call}")
                .with_description("Chamadas ao modelo por tarefa")
                .with_boundaries(counts.clone())
                .build(),
            task_tool_calls: meter
                .u64_histogram("agent.task.tool_calls")
                .with_unit("{call}")
                .with_description("Buscas pedidas pelo modelo por tarefa")
                .with_boundaries(counts)
                .build(),
            task_cost: meter
                .f64_histogram("agent.task.cost")
                .with_unit("USD")
                .with_description("Custo estimado de cada tarefa (tokens x preço de referência)")
                .with_boundaries(vec![0.0001, 0.0002, 0.0005, 0.001, 0.002, 0.005, 0.01, 0.02, 0.05])
                .build(),
            llm_duration: meter
                .f64_histogram("gen_ai.client.operation.duration")
                .with_unit("s")
                .with_description("Duração de cada chamada ao modelo (só a tentativa que deu certo)")
                .with_boundaries(vec![0.25, 0.5, 1.0, 2.0, 3.0, 5.0, 10.0, 20.0, 30.0, 60.0, 120.0])
                .build(),
            token_usage: meter
                .u64_histogram("gen_ai.client.token.usage")
                .with_unit("{token}")
                .with_description("Tokens por chamada ao modelo, de entrada e de saída")
                .with_boundaries(vec![100.0, 250.0, 500.0, 1000.0, 2000.0, 4000.0, 8000.0, 16000.0, 32000.0, 64000.0])
                .build(),
            llm_retries: meter
                .u64_counter("llm.retries")
                .with_description("Novas tentativas de chamada ao modelo, por status HTTP (429 = limite de uso)")
                .build(),
        }
    }
}
