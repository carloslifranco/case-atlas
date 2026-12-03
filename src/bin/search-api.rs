//! API de busca do CRM.
//!
//! POST /search  { "user_id": "u01", "text": "piloto", "kind": "negocio", "stage": "proposta",
//!                 "city": "Recife", "min_amount": 100000, "limit": 10 }   (filtros opcionais)
//!
//! 1. Busca no Postgres os candidatos que batem com os filtros (até 1.000, os mais recentes).
//! 2. Pergunta ao OpenFGA, um registro por vez, se o usuário pode ver cada candidato.
//! 3. Devolve os primeiros `limit` registros permitidos e quantos permitidos havia no total.
//!
//! A checagem sequencial, registro por registro, é proposital: é o comportamento que o
//! enunciado descreve, e é o ponto de partida que a telemetria vai medir.
//!
//! Spans de cada busca (cada um é filho do anterior):
//!   POST /search            servidor: filtros usados (só os nomes), limit, status
//!   ├─ SELECT records       cliente do Postgres: linhas devolvidas
//!   └─ authz.filter         etapa de autorização: checagens, permitidos, negados
//!      └─ authz.check × N   cliente do OpenFGA: id do registro, decisão

use std::sync::Arc;
use std::time::{Duration, Instant};

use anyhow::{Context, Result};
use axum::extract::State;
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::post;
use axum::{Json, Router};
use case_atlas::telemetry;
use opentelemetry::metrics::Histogram;
use opentelemetry::trace::Status;
use opentelemetry::{KeyValue, global};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sqlx::PgPool;
use sqlx::postgres::PgPoolOptions;
use tracing::field::Empty;
use tracing::{Instrument, Span, error, info, info_span, instrument};
use tracing_opentelemetry::OpenTelemetrySpanExt;

const MAX_CANDIDATES: i64 = 1_000;
const DEFAULT_LIMIT: i64 = 10;
const MAX_LIMIT: i64 = 50;

/// Filtros opcionais: `$n IS NULL` desliga o filtro quando o parâmetro não vem.
const SEARCH_SQL: &str = "
SELECT id, kind, title, company, industry, city, stage, amount, notes, updated_at::text AS updated_at
FROM records
WHERE ($1::text   IS NULL OR title ILIKE '%' || $1 || '%' OR company ILIKE '%' || $1 || '%' OR notes ILIKE '%' || $1 || '%')
  AND ($2::text   IS NULL OR kind = $2)
  AND ($3::text   IS NULL OR stage = $3)
  AND ($4::text   IS NULL OR city ILIKE $4)
  AND ($5::bigint IS NULL OR amount >= $5)
ORDER BY updated_at DESC, id
LIMIT $6";

#[derive(Deserialize)]
struct SearchRequest {
    user_id: String,
    text: Option<String>,
    kind: Option<String>,
    stage: Option<String>,
    city: Option<String>,
    min_amount: Option<i64>,
    limit: Option<i64>,
}

impl SearchRequest {
    /// Só os nomes dos filtros usados. Os valores de texto livre (`text`, `city`) ficam fora
    /// da telemetria: podem trazer nome de cliente ou outro dado sensível.
    fn filter_names(&self) -> String {
        let filters = [
            ("text", self.text.is_some()),
            ("kind", self.kind.is_some()),
            ("stage", self.stage.is_some()),
            ("city", self.city.is_some()),
            ("min_amount", self.min_amount.is_some()),
        ];
        let used: Vec<&str> = filters.iter().filter(|(_, used)| *used).map(|(name, _)| *name).collect();
        used.join(",")
    }
}

#[derive(Serialize)]
struct SearchResponse {
    /// Até `limit` registros que o usuário pode ver, do mais recente para o mais antigo.
    records: Vec<Record>,
    /// Quantos registros visíveis batem com os filtros (entre os 1.000 candidatos mais recentes).
    /// Não devolvemos quantos candidatos havia: isso revelaria que existem registros ocultos.
    total_visible: usize,
}

#[derive(sqlx::FromRow, Serialize)]
struct Record {
    id: i32,
    kind: String,
    title: String,
    company: String,
    industry: String,
    city: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    stage: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    amount: Option<i64>,
    notes: String,
    updated_at: String,
}

struct App {
    db: PgPool,
    authz: Authz,
    metrics: Metrics,
}

#[tokio::main]
async fn main() -> Result<()> {
    let _telemetry = telemetry::init("search-api")?;

    let database_url = std::env::var("DATABASE_URL").context("defina DATABASE_URL")?;
    let db = PgPoolOptions::new()
        .max_connections(10)
        .connect(&database_url)
        .await
        .context("conectando no Postgres")?;
    let authz = Authz::connect(&std::env::var("OPENFGA_URL").context("defina OPENFGA_URL")?).await?;
    let app = Arc::new(App { db, authz, metrics: Metrics::new() });

    let router = Router::new().route("/search", post(search)).with_state(app);
    let listener = tokio::net::TcpListener::bind("0.0.0.0:8001").await?;
    info!("search-api ouvindo na porta 8001");
    axum::serve(listener, router).with_graceful_shutdown(telemetry::shutdown_signal()).await?;
    Ok(())
}

async fn search(State(app): State<Arc<App>>, headers: HeaderMap, Json(mut req): Json<SearchRequest>) -> Response {
    req.text = req.text.filter(|t| !t.trim().is_empty());

    let span = info_span!(
        "POST /search",
        otel.kind = "server",
        http.request.method = "POST",
        http.route = "/search",
        http.response.status_code = Empty,
        search.filters = %req.filter_names(),
        // kind e stage vêm de uma lista fechada: o valor não é sensível e ajuda a investigar.
        search.kind = req.kind.as_deref(),
        search.stage = req.stage.as_deref(),
        search.limit = req.limit,
        elapsed_ms = Empty,
    );
    // Continua o trace de quem chamou (o agente), que vem no cabeçalho `traceparent`.
    let _ = span.set_parent(telemetry::extract_context(&headers));

    let start = Instant::now();
    let result = run_search(&app, req).instrument(span.clone()).await;
    telemetry::record_elapsed(&span, start);
    // Atributos numéricos vão como i64: o tracing-opentelemetry grava u64/usize como texto,
    // e aí consultas como `{ span.authz.checks > 500 }` no Tempo não funcionariam.
    let status: i64 = if result.is_ok() { 200 } else { 500 };
    span.record("http.response.status_code", status);
    app.metrics.request_duration.record(
        start.elapsed().as_secs_f64(),
        &[KeyValue::new("http.route", "/search"), KeyValue::new("http.response.status_code", status)],
    );

    match result {
        Ok(resp) => Json(resp).into_response(),
        Err(err) => {
            let msg = format!("{err:#}");
            span.set_status(Status::error(msg.clone()));
            span.in_scope(|| error!(error = %msg, "busca falhou"));
            (StatusCode::INTERNAL_SERVER_ERROR, msg).into_response()
        }
    }
}

async fn run_search(app: &App, req: SearchRequest) -> Result<SearchResponse> {
    let limit = req.limit.unwrap_or(DEFAULT_LIMIT).clamp(1, MAX_LIMIT) as usize;

    let candidates = query_candidates(app, &req).await?;
    let candidate_count = candidates.len();
    app.metrics.candidates.record(candidate_count as u64, &[]);

    let visible = filter_visible(app, &req.user_id, candidates).await?;
    let total_visible = visible.len();
    let records: Vec<Record> = visible.into_iter().take(limit).collect();

    info!(candidates = candidate_count, visible = total_visible, returned = records.len(), "busca concluída");
    Ok(SearchResponse { records, total_visible })
}

#[instrument(
    name = "SELECT records",
    skip_all,
    fields(
        otel.kind = "client",
        db.system.name = "postgresql",
        db.operation.name = "SELECT",
        db.collection.name = "records",
        db.response.returned_rows = Empty,
        elapsed_ms = Empty,
    )
)]
async fn query_candidates(app: &App, req: &SearchRequest) -> Result<Vec<Record>> {
    let start = Instant::now();
    let rows: Vec<Record> = sqlx::query_as(SEARCH_SQL)
        .bind(&req.text)
        .bind(&req.kind)
        .bind(&req.stage)
        .bind(&req.city)
        .bind(req.min_amount)
        .bind(MAX_CANDIDATES)
        .fetch_all(&app.db)
        .await
        .context("consultando candidatos no Postgres")?;
    app.metrics.db_duration.record(start.elapsed().as_secs_f64(), &[KeyValue::new("db.operation.name", "SELECT")]);
    Span::current().record("db.response.returned_rows", rows.len() as i64);
    telemetry::record_elapsed(&Span::current(), start);
    Ok(rows)
}

/// Etapa de autorização: uma checagem no OpenFGA para cada candidato, uma de cada vez.
#[instrument(
    name = "authz.filter",
    skip_all,
    fields(authz.checks = candidates.len() as i64, authz.allowed = Empty, authz.denied = Empty, elapsed_ms = Empty)
)]
async fn filter_visible(app: &App, user_id: &str, candidates: Vec<Record>) -> Result<Vec<Record>> {
    let stage_start = Instant::now();
    let total = candidates.len();
    let mut visible = Vec::new();
    for record in candidates {
        let start = Instant::now();
        let result = app.authz.check(user_id, record.id).await;
        let decision = match &result {
            Ok(true) => "allowed",
            Ok(false) => "denied",
            Err(_) => "error",
        };
        app.metrics.check_duration.record(start.elapsed().as_secs_f64(), &[KeyValue::new("authz.decision", decision)]);
        // Se uma checagem falha, a busca inteira falha: nunca devolvemos um registro sem um "sim".
        if result? {
            visible.push(record);
        }
    }
    Span::current().record("authz.allowed", visible.len() as i64);
    Span::current().record("authz.denied", (total - visible.len()) as i64);
    telemetry::record_elapsed(&Span::current(), stage_start);
    Ok(visible)
}

/// Cliente do OpenFGA.
struct Authz {
    http: reqwest::Client,
    check_url: String,
    model_id: String,
}

impl Authz {
    /// Descobre o store "crm" e o modelo de autorização que o seed criou.
    async fn connect(fga_url: &str) -> Result<Self> {
        let http = reqwest::Client::builder().timeout(Duration::from_secs(5)).build()?;
        let stores: Value = http.get(format!("{fga_url}/stores")).send().await?.error_for_status()?.json().await?;
        let store_id = stores["stores"]
            .as_array()
            .into_iter()
            .flatten()
            .find(|s| s["name"] == "crm")
            .and_then(|s| s["id"].as_str())
            .context("store \"crm\" não encontrado no OpenFGA (o seed rodou?)")?
            .to_string();
        let models: Value = http
            .get(format!("{fga_url}/stores/{store_id}/authorization-models"))
            .send()
            .await?
            .error_for_status()?
            .json()
            .await?;
        let model_id = models["authorization_models"][0]["id"]
            .as_str()
            .context("store \"crm\" sem modelo de autorização")?
            .to_string();
        Ok(Self { http, check_url: format!("{fga_url}/stores/{store_id}/check"), model_id })
    }

    /// Uma chamada ao OpenFGA: este usuário pode ver este registro?
    #[instrument(
        name = "authz.check",
        skip_all,
        fields(otel.kind = "client", record.id = record_id, authz.allowed = Empty, elapsed_ms = Empty)
    )]
    async fn check(&self, user_id: &str, record_id: i32) -> Result<bool> {
        let start = Instant::now();
        let body = json!({
            "authorization_model_id": self.model_id,
            "tuple_key": {
                "user": format!("user:{user_id}"),
                "relation": "viewer",
                "object": format!("record:{record_id}"),
            },
        });
        let resp: Value = self.http.post(&self.check_url).json(&body).send().await?.error_for_status()?.json().await?;
        let allowed = resp["allowed"].as_bool().context("resposta do OpenFGA sem \"allowed\"")?;
        Span::current().record("authz.allowed", allowed);
        telemetry::record_elapsed(&Span::current(), start);
        Ok(allowed)
    }
}

struct Metrics {
    request_duration: Histogram<f64>,
    db_duration: Histogram<f64>,
    check_duration: Histogram<f64>,
    candidates: Histogram<u64>,
}

impl Metrics {
    fn new() -> Self {
        let meter = global::meter("search-api");
        let seconds = vec![0.005, 0.01, 0.025, 0.05, 0.1, 0.25, 0.5, 1.0, 2.5, 5.0, 10.0, 30.0];
        Self {
            request_duration: meter
                .f64_histogram("http.server.request.duration")
                .with_unit("s")
                .with_description("Duração de cada busca, do pedido à resposta")
                .with_boundaries(seconds.clone())
                .build(),
            db_duration: meter
                .f64_histogram("db.client.operation.duration")
                .with_unit("s")
                .with_description("Duração da consulta de candidatos no Postgres")
                .with_boundaries(seconds)
                .build(),
            check_duration: meter
                .f64_histogram("authz.check.duration")
                .with_unit("s")
                .with_description("Duração de cada checagem de permissão no OpenFGA")
                .with_boundaries(vec![0.0005, 0.001, 0.002, 0.005, 0.01, 0.025, 0.05, 0.1, 0.25, 1.0])
                .build(),
            candidates: meter
                .u64_histogram("search.candidates")
                .with_unit("{record}")
                .with_description("Registros que o banco devolveu por busca; cada um vira uma checagem")
                .with_boundaries(vec![0.0, 1.0, 10.0, 50.0, 100.0, 250.0, 500.0, 1000.0])
                .build(),
        }
    }
}
