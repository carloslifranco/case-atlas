//! Script de carga: manda tarefas ao agente e grava uma linha por tarefa em results/<run>.csv.
//!
//! Uso (via docker compose):
//!   docker compose run --rm loadgen --run base-c1 --concurrency 1
//!   docker compose run --rm loadgen --run base-c5 --concurrency 5
//!
//! Opções: --run <nome> (nome do arquivo de resultado), --concurrency <N> (tarefas em
//! andamento ao mesmo tempo), --repeat <N> (quantas vezes passar pela lista).
//!
//! A carga é a lista fixa de load/workload.json (pergunta + usuário). Toda execução manda a
//! mesma lista, na mesma ordem. Assim os níveis de carga, e o antes e depois de uma melhoria,
//! ficam comparáveis. Com --concurrency N, há sempre N tarefas em andamento: quando uma
//! termina, a próxima começa (laço fechado).
//!
//! O CSV guarda os números que o agente devolve e o trace_id de cada tarefa, que liga a linha
//! ao trace no Tempo. O texto da resposta não é gravado; só o tamanho.

use std::io::Write;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use anyhow::{Context, Result, bail};
use serde::Deserialize;
use serde_json::json;

const HEADER: &str = "run,concurrency,task,question_id,category,user_id,started_unix_ms,client_ms,server_ms,\
outcome,error_type,trace_id,turns,llm_calls,tool_calls,retries,input_tokens,output_tokens,cost_usd,\
records_returned,tool_result_bytes,answer_chars";

#[derive(Deserialize, Clone)]
struct WorkItem {
    id: String,
    category: String,
    user_id: String,
    question: String,
}

/// O que o agente devolve em POST /ask (só os campos usados aqui).
#[derive(Deserialize)]
struct AgentResponse {
    answer: Option<String>,
    outcome: String,
    error_type: Option<String>,
    trace_id: String,
    duration_ms: u64,
    turns: u64,
    llm_calls: u64,
    tool_calls: u64,
    retries: u64,
    input_tokens: u64,
    output_tokens: u64,
    cost_usd: f64,
    records_returned: u64,
    tool_result_bytes: u64,
}

struct Row {
    task: usize,
    item: WorkItem,
    started_unix_ms: u128,
    client_ms: u64,
    /// Erro do lado do cliente: o agente não respondeu ou respondeu algo inesperado.
    result: Result<AgentResponse, String>,
}

struct Args {
    run: String,
    concurrency: usize,
    repeat: usize,
    workload: String,
    out_dir: String,
    agent_url: String,
}

#[tokio::main]
async fn main() -> Result<()> {
    let args = parse_args()?;
    let text = std::fs::read_to_string(&args.workload).with_context(|| format!("lendo {}", args.workload))?;
    let list: Vec<WorkItem> = serde_json::from_str(&text).context("workload.json inválido")?;
    let tasks: Arc<Vec<WorkItem>> = Arc::new((0..args.repeat).flat_map(|_| list.iter().cloned()).collect());
    println!("execução {}: {} tarefas, {} ao mesmo tempo", args.run, tasks.len(), args.concurrency);

    // N "trabalhadores" pegam a próxima tarefa da lista até ela acabar.
    let http = reqwest::Client::builder().timeout(Duration::from_secs(600)).build()?;
    let next = Arc::new(AtomicUsize::new(0));
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    for _ in 0..args.concurrency {
        let (http, next, tasks, tx) = (http.clone(), next.clone(), tasks.clone(), tx.clone());
        let url = format!("{}/ask", args.agent_url);
        tokio::spawn(async move {
            loop {
                let i = next.fetch_add(1, Ordering::SeqCst);
                let Some(item) = tasks.get(i) else { break };
                let row = run_task(&http, &url, i, item).await;
                if tx.send(row).is_err() {
                    break;
                }
            }
        });
    }
    drop(tx);

    // Cada linha é gravada assim que a tarefa termina: se a execução for interrompida,
    // o que já rodou não se perde.
    std::fs::create_dir_all(&args.out_dir)?;
    let path = format!("{}/{}.csv", args.out_dir, args.run);
    let mut out = std::fs::File::create(&path).with_context(|| format!("criando {path}"))?;
    writeln!(out, "{HEADER}")?;
    let mut rows = Vec::new();
    while let Some(row) = rx.recv().await {
        print_progress(&row, rows.len() + 1, tasks.len());
        writeln!(out, "{}", csv_line(&args, &row))?;
        out.flush()?;
        rows.push(row);
    }
    print_summary(&rows);
    println!("resultados em results/{}.csv", args.run);
    Ok(())
}

async fn run_task(http: &reqwest::Client, url: &str, task: usize, item: &WorkItem) -> Row {
    let started_unix_ms = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_millis();
    let start = Instant::now();
    let result = async {
        let resp = http
            .post(url)
            .json(&json!({ "user_id": item.user_id, "question": item.question }))
            .send()
            .await
            .map_err(|e| format!("agente indisponível: {e}"))?;
        let status = resp.status();
        if !status.is_success() {
            return Err(format!("agente respondeu {status}"));
        }
        resp.json::<AgentResponse>().await.map_err(|e| format!("resposta inválida: {e}"))
    }
    .await;
    Row { task, item: item.clone(), started_unix_ms, client_ms: start.elapsed().as_millis() as u64, result }
}

fn csv_line(args: &Args, row: &Row) -> String {
    let prefix = format!(
        "{},{},{},{},{},{},{},{}",
        args.run, args.concurrency, row.task, row.item.id, row.item.category, row.item.user_id, row.started_unix_ms, row.client_ms
    );
    match &row.result {
        Ok(r) => format!(
            "{prefix},{},{},{},{},{},{},{},{},{},{},{:.8},{},{},{}",
            r.duration_ms,
            r.outcome,
            r.error_type.as_deref().unwrap_or(""),
            r.trace_id,
            r.turns,
            r.llm_calls,
            r.tool_calls,
            r.retries,
            r.input_tokens,
            r.output_tokens,
            r.cost_usd,
            r.records_returned,
            r.tool_result_bytes,
            r.answer.as_deref().map_or(0, |a| a.chars().count()),
        ),
        Err(_) => format!("{prefix},,client_error,agent_unreachable,,,,,,,,,,,"),
    }
}

fn print_progress(row: &Row, done: usize, total: usize) {
    let status = match &row.result {
        Ok(r) => format!(
            "{} {} | {} chamadas, {} buscas, {} retries, {} tokens | trace {}",
            r.outcome,
            r.error_type.as_deref().unwrap_or(""),
            r.llm_calls,
            r.tool_calls,
            r.retries,
            r.input_tokens + r.output_tokens,
            r.trace_id
        ),
        Err(e) => format!("erro no cliente: {e}"),
    };
    println!(
        "[{done:>3}/{total}] {:<3} {:<14} {:>7} ms  {status}",
        row.item.id, row.item.category, row.client_ms
    );
}

fn print_summary(rows: &[Row]) {
    let ok: Vec<&AgentResponse> = rows.iter().filter_map(|r| r.result.as_ref().ok()).filter(|r| r.outcome == "ok").collect();
    let failed = rows.len() - ok.len();
    let mut times: Vec<u64> = rows.iter().map(|r| r.client_ms).collect();
    times.sort_unstable();
    let answered: Vec<&AgentResponse> = rows.iter().filter_map(|r| r.result.as_ref().ok()).collect();
    let sum = |f: fn(&AgentResponse) -> u64| answered.iter().map(|r| f(r)).sum::<u64>();
    let cost: f64 = answered.iter().map(|r| r.cost_usd).sum();

    println!("\nresumo: {} tarefas, {} ok, {failed} falharam", rows.len(), ok.len());
    println!(
        "duração no cliente (ms): p50={} p90={} máx={}",
        percentile(&times, 0.50),
        percentile(&times, 0.90),
        times.last().copied().unwrap_or(0)
    );
    println!(
        "chamadas ao modelo: {} | buscas: {} | retries: {} | tokens: {} entrada, {} saída | custo estimado: US$ {cost:.6}",
        sum(|r| r.llm_calls),
        sum(|r| r.tool_calls),
        sum(|r| r.retries),
        sum(|r| r.input_tokens),
        sum(|r| r.output_tokens)
    );
}

/// Percentil pelo método do "posto mais próximo": o menor valor que cobre a fração `p`.
fn percentile(sorted: &[u64], p: f64) -> u64 {
    if sorted.is_empty() {
        return 0;
    }
    let rank = ((p * sorted.len() as f64).ceil() as usize).clamp(1, sorted.len());
    sorted[rank - 1]
}

fn parse_args() -> Result<Args> {
    let mut args = Args {
        run: "run".into(),
        concurrency: 1,
        repeat: 1,
        workload: "/load/workload.json".into(),
        out_dir: "/results".into(),
        agent_url: std::env::var("AGENT_URL").unwrap_or_else(|_| "http://agent:8000".into()),
    };
    let mut it = std::env::args().skip(1);
    while let Some(flag) = it.next() {
        let value = it.next().with_context(|| format!("faltou o valor de {flag}"))?;
        match flag.as_str() {
            "--run" => args.run = value,
            "--concurrency" => args.concurrency = value.parse().context("--concurrency precisa ser um número")?,
            "--repeat" => args.repeat = value.parse().context("--repeat precisa ser um número")?,
            "--workload" => args.workload = value,
            other => bail!("opção desconhecida: {other} (use --run, --concurrency, --repeat, --workload)"),
        }
    }
    if args.concurrency == 0 {
        bail!("--concurrency precisa ser pelo menos 1");
    }
    Ok(args)
}
