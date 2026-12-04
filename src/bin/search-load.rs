//! Carga direta na API de busca, sem o agente e sem o modelo.
//!
//! Serve para medir uma mudança na busca (como o modo de autorização) nas mesmas condições:
//! a mesma lista de buscas (load/searches.json), na mesma ordem e com a mesma concorrência, sem o
//! ruído do modelo (cujo tempo varia muito de uma chamada para outra) e sem gastar a cota dele.
//!
//! A lista são as 14 buscas que o modelo pediu na execução base-c1. Filtros, tipo, etapa e limite
//! vêm dos traces. Os valores de texto livre (cidade, texto) a telemetria não guarda; foram
//! preenchidos pela pergunta e conferidos no banco: cada busca dá o mesmo número de candidatos
//! (`authz.checks`) que no trace original.
//!
//! Uso (o modo de autorização é da search-api, não deste programa):
//!   AUTHZ_MODE=batch docker compose up -d search-api
//!   docker compose run --rm --no-deps search-load --run authz-batch-c1 --concurrency 1 --repeat 10
//!
//! Opções: --run <nome>, --concurrency <N>, --repeat <N> (passadas pela lista que são medidas),
//! --warmup <N> (passadas antes da medição, não gravadas: conexões e caches frios; padrão 1).
//!
//! Grava uma linha por busca em results/<run>.csv. Cada busca abre um span "search-load" e manda
//! o `traceparent`, então o trace_id do CSV leva ao tempo de cada etapa no servidor. A coluna
//! result_hash resume a resposta (total_visible e ids devolvidos, em ordem): se ela muda entre os
//! modos, a mudança alterou o resultado, e não só o tempo.

use std::io::Write;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use anyhow::{Context, Result, bail};
use axum::http::HeaderMap;
use case_atlas::telemetry;
use opentelemetry::trace::TraceContextExt;
use serde::Deserialize;
use serde_json::Value;
use sha2::{Digest, Sha256};
use tracing::field::Empty;
use tracing::{Instrument, Span, info_span};
use tracing_opentelemetry::OpenTelemetrySpanExt;

const HEADER: &str =
    "run,concurrency,task,search_id,user_id,started_unix_ms,client_ms,outcome,total_visible,returned,result_hash,trace_id";

#[derive(Deserialize, Clone)]
struct SearchItem {
    id: String,
    /// Corpo do POST /search, como o agente mandaria (com o user_id).
    request: Value,
}

struct Summary {
    total_visible: u64,
    returned: usize,
    hash: String,
}

struct Row {
    task: usize,
    item: SearchItem,
    started_unix_ms: u128,
    client_ms: f64,
    trace_id: String,
    result: Result<Summary, String>,
}

struct Args {
    run: String,
    concurrency: usize,
    repeat: usize,
    warmup: usize,
    workload: String,
    out_dir: String,
    search_url: String,
}

#[tokio::main]
async fn main() -> Result<()> {
    let args = parse_args()?;
    let _telemetry = telemetry::init("search-load")?;
    let text = std::fs::read_to_string(&args.workload).with_context(|| format!("lendo {}", args.workload))?;
    let list: Vec<SearchItem> = serde_json::from_str(&text).context("searches.json inválido")?;
    let http = reqwest::Client::builder().timeout(Duration::from_secs(60)).build()?;
    let url = format!("{}/search", args.search_url);

    // Aquecimento: as mesmas buscas, uma de cada vez, sem gravar.
    for _ in 0..args.warmup {
        for (i, item) in list.iter().enumerate() {
            if let Err(e) = run_search(&http, &url, i, item).await.result {
                bail!("aquecimento falhou na busca {}: {e}", item.id);
            }
        }
    }

    let tasks: Arc<Vec<SearchItem>> = Arc::new((0..args.repeat).flat_map(|_| list.iter().cloned()).collect());
    println!(
        "execução {}: {} buscas, {} ao mesmo tempo ({} passada(s) de aquecimento antes)",
        args.run,
        tasks.len(),
        args.concurrency,
        args.warmup
    );

    // Laço fechado, como no loadgen: N trabalhadores pegam a próxima busca até a lista acabar.
    let next = Arc::new(AtomicUsize::new(0));
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    let run_start = Instant::now();
    for _ in 0..args.concurrency {
        let (http, next, tasks, tx, url) = (http.clone(), next.clone(), tasks.clone(), tx.clone(), url.clone());
        tokio::spawn(async move {
            loop {
                let i = next.fetch_add(1, Ordering::SeqCst);
                let Some(item) = tasks.get(i) else { break };
                if tx.send(run_search(&http, &url, i, item).await).is_err() {
                    break;
                }
            }
        });
    }
    drop(tx);

    std::fs::create_dir_all(&args.out_dir)?;
    let path = format!("{}/{}.csv", args.out_dir, args.run);
    let mut out = std::fs::File::create(&path).with_context(|| format!("criando {path}"))?;
    writeln!(out, "{HEADER}")?;
    let mut rows = Vec::new();
    while let Some(row) = rx.recv().await {
        writeln!(out, "{}", csv_line(&args, &row))?;
        rows.push(row);
    }
    out.flush()?;
    print_summary(&rows, run_start.elapsed());
    println!("resultados em results/{}.csv", args.run);
    Ok(())
}

async fn run_search(http: &reqwest::Client, url: &str, task: usize, item: &SearchItem) -> Row {
    let span = info_span!(
        "search-load",
        otel.kind = "client",
        search.id = %item.id,
        http.response.status_code = Empty,
        elapsed_ms = Empty,
    );
    let trace_id = span.context().span().span_context().trace_id().to_string();
    let mut headers = HeaderMap::new();
    telemetry::inject_context(&span.context(), &mut headers);

    let started_unix_ms = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_millis();
    let start = Instant::now();
    let result = async {
        let resp = http
            .post(url)
            .headers(headers)
            .json(&item.request)
            .send()
            .await
            .map_err(|e| format!("search-api indisponível: {e}"))?;
        let status = resp.status();
        Span::current().record("http.response.status_code", status.as_u16() as i64);
        let body = resp.text().await.map_err(|e| format!("resposta incompleta: {e}"))?;
        if !status.is_success() {
            return Err(format!("search-api respondeu {status}"));
        }
        summarize(&body)
    }
    .instrument(span.clone())
    .await;
    let client_ms = start.elapsed().as_secs_f64() * 1000.0;
    telemetry::record_elapsed(&span, start);
    Row { task, item: item.clone(), started_unix_ms, client_ms, trace_id, result }
}

/// O que identifica a resposta: total_visible e os ids devolvidos, na ordem.
fn summarize(body: &str) -> Result<Summary, String> {
    let json: Value = serde_json::from_str(body).map_err(|e| format!("resposta inválida: {e}"))?;
    let total_visible = json["total_visible"].as_u64().ok_or("resposta sem total_visible")?;
    let ids: Vec<i64> =
        json["records"].as_array().ok_or("resposta sem records")?.iter().filter_map(|r| r["id"].as_i64()).collect();
    let digest = Sha256::digest(format!("{total_visible}:{ids:?}"));
    let hash = digest[..8].iter().map(|b| format!("{b:02x}")).collect();
    Ok(Summary { total_visible, returned: ids.len(), hash })
}

fn csv_line(args: &Args, row: &Row) -> String {
    let user = row.item.request["user_id"].as_str().unwrap_or("");
    let prefix = format!(
        "{},{},{},{},{user},{},{:.2}",
        args.run, args.concurrency, row.task, row.item.id, row.started_unix_ms, row.client_ms
    );
    match &row.result {
        Ok(s) => format!("{prefix},ok,{},{},{},{}", s.total_visible, s.returned, s.hash, row.trace_id),
        Err(_) => format!("{prefix},error,,,,{}", row.trace_id),
    }
}

fn print_summary(rows: &[Row], wall: Duration) {
    let errors: Vec<&String> = rows.iter().filter_map(|r| r.result.as_ref().err()).collect();
    let mut times: Vec<f64> = rows.iter().map(|r| r.client_ms).collect();
    times.sort_by(f64::total_cmp);
    println!("\nresumo: {} buscas, {} erros", rows.len(), errors.len());
    if let Some(first) = errors.first() {
        println!("primeiro erro: {first}");
    }
    println!(
        "duração no cliente (ms): p50={:.1} p90={:.1} p99={:.1} máx={:.1}",
        percentile(&times, 0.50),
        percentile(&times, 0.90),
        percentile(&times, 0.99),
        times.last().copied().unwrap_or(0.0)
    );
    println!("vazão: {:.1} buscas/s em {:.1} s", rows.len() as f64 / wall.as_secs_f64(), wall.as_secs_f64());
}

/// Percentil pelo método do "posto mais próximo", como no loadgen.
fn percentile(sorted: &[f64], p: f64) -> f64 {
    if sorted.is_empty() {
        return 0.0;
    }
    let rank = ((p * sorted.len() as f64).ceil() as usize).clamp(1, sorted.len());
    sorted[rank - 1]
}

fn parse_args() -> Result<Args> {
    let mut args = Args {
        run: "search".into(),
        concurrency: 1,
        repeat: 1,
        warmup: 1,
        workload: "/load/searches.json".into(),
        out_dir: "/results".into(),
        search_url: std::env::var("SEARCH_API_URL").unwrap_or_else(|_| "http://search-api:8001".into()),
    };
    let mut it = std::env::args().skip(1);
    while let Some(flag) = it.next() {
        let value = it.next().with_context(|| format!("faltou o valor de {flag}"))?;
        let number = || value.parse::<usize>().with_context(|| format!("{flag} precisa ser um número"));
        match flag.as_str() {
            "--run" => args.run = value.clone(),
            "--concurrency" => args.concurrency = number()?,
            "--repeat" => args.repeat = number()?,
            "--warmup" => args.warmup = number()?,
            "--workload" => args.workload = value.clone(),
            other => bail!("opção desconhecida: {other} (use --run, --concurrency, --repeat, --warmup, --workload)"),
        }
    }
    if args.concurrency == 0 {
        bail!("--concurrency precisa ser pelo menos 1");
    }
    Ok(args)
}
