//! Seed: gera os dados sintéticos do CRM e as permissões.
//!
//! Postgres (banco "crm"): 5 times, 50 usuários (10 por time) e 5.000 registros.
//! OpenFGA (store "crm"): o modelo de autorização e as tuplas que dizem
//!   - quem é membro de cada time         team:sul    #member     @ user:u01
//!   - qual time é dono de cada registro  record:42   #owner_team @ team:sul
//!   - quais registros são públicos       record:42   #public     @ user:*
//!
//! Os dados são determinísticos (semente fixa): rodar de novo gera exatamente os
//! mesmos registros. Isso importa para medir "antes e depois" nas mesmas condições.
//! Se os dados já existem, o seed não faz nada; senão, apaga e recria tudo.
//! (Para recriar do zero: `docker compose down -v`.)

use anyhow::{Context, Result, bail};
use serde_json::{Value, json};
use sqlx::PgPool;
use sqlx::postgres::PgPoolOptions;

const NUM_RECORDS: i32 = 5_000;
const USERS_PER_TEAM: usize = 10;
const PUBLIC_PERCENT: u64 = 10;
const STORE_NAME: &str = "crm";

/// (id, nome, cidades da região). Cada time cuida de uma região.
const TEAMS: [(&str, &str, [&str; 4]); 5] = [
    ("sul", "Time Sul", ["Porto Alegre", "Curitiba", "Florianópolis", "Joinville"]),
    ("sudeste", "Time Sudeste", ["São Paulo", "Rio de Janeiro", "Belo Horizonte", "Campinas"]),
    ("nordeste", "Time Nordeste", ["Recife", "Salvador", "Fortaleza", "Natal"]),
    ("centro-oeste", "Time Centro-Oeste", ["Brasília", "Goiânia", "Campo Grande", "Cuiabá"]),
    ("norte", "Time Norte", ["Manaus", "Belém", "Porto Velho", "Palmas"]),
];
const INDUSTRIES: [&str; 8] = [
    "tecnologia", "varejo", "saúde", "indústria", "finanças", "educação", "agronegócio", "logística",
];
const COMPANY_PREFIX: [&str; 16] = [
    "Alfa", "Beta", "Delta", "Ômega", "Prime", "Nova", "Vértice", "Horizonte", "Atlântica",
    "Pioneira", "Central", "União", "Global", "Real", "Solar", "Aurora",
];
const COMPANY_SUFFIX: [&str; 8] = [
    "Tecnologia", "Comércio", "Alimentos", "Saúde", "Logística", "Serviços", "Indústria", "Digital",
];
const FIRST_NAMES: [&str; 12] = [
    "Ana", "Bruno", "Carla", "Diego", "Elisa", "Felipe", "Gabriela", "Henrique", "Isabela", "João",
    "Larissa", "Marcos",
];
const LAST_NAMES: [&str; 12] = [
    "Silva", "Souza", "Oliveira", "Santos", "Lima", "Pereira", "Costa", "Rodrigues", "Almeida",
    "Nascimento", "Carvalho", "Ribeiro",
];
const ROLES: [&str; 6] = ["Compras", "Financeiro", "TI", "Diretoria", "Operações", "Jurídico"];
const DEAL_KINDS: [&str; 6] = [
    "Nova licença", "Renovação de contrato", "Expansão", "Projeto piloto", "Upgrade de plano",
    "Serviços profissionais",
];
/// Etapas do funil de vendas e o peso (em %) de cada uma.
const STAGES: [(&str, u64); 6] = [
    ("prospeccao", 25), ("qualificacao", 20), ("proposta", 20), ("negociacao", 15), ("ganho", 10),
    ("perdido", 10),
];
const NOTES: [&str; 12] = [
    "Cliente pediu desconto de 10% para fechar ainda neste trimestre.",
    "Reunião de alinhamento marcada com o time técnico do cliente.",
    "Concorrente apresentou proposta com preço menor.",
    "Aguardando aprovação do jurídico para assinar o contrato.",
    "Contato prefere ser abordado por e-mail, não por telefone.",
    "Histórico de atraso em dois pagamentos no último ano.",
    "Interesse em integração com o ERP que já usam.",
    "O decisor mudou recentemente; é preciso reapresentar a proposta.",
    "Pediu estudo de caso de cliente do mesmo setor.",
    "Orçamento do próximo ano ainda não foi aprovado.",
    "Elogiou o atendimento do suporte na última renovação.",
    "Quer começar com um piloto de três meses antes de expandir.",
];

const SCHEMA: &str = "
DROP TABLE IF EXISTS records, users, teams;
CREATE TABLE teams (id TEXT PRIMARY KEY, name TEXT NOT NULL);
CREATE TABLE users (id TEXT PRIMARY KEY, team_id TEXT NOT NULL REFERENCES teams(id));
CREATE TABLE records (
    id         INTEGER PRIMARY KEY,
    kind       TEXT    NOT NULL,  -- conta | contato | negocio
    title      TEXT    NOT NULL,
    company    TEXT    NOT NULL,
    industry   TEXT    NOT NULL,
    city       TEXT    NOT NULL,
    stage      TEXT,              -- só negócios: prospeccao ... ganho | perdido
    amount     BIGINT,            -- só negócios, em reais
    team_id    TEXT    NOT NULL REFERENCES teams(id),  -- time dono (dado de negócio)
    is_public  BOOLEAN NOT NULL,
    notes      TEXT    NOT NULL,
    updated_at DATE    NOT NULL
);";

/// Cada coluna chega como um array; o UNNEST transforma os arrays de volta em linhas.
/// Assim os 5.000 registros entram numa consulta só.
const INSERT_RECORDS: &str = "
INSERT INTO records (id, kind, title, company, industry, city, stage, amount, team_id, is_public, notes, updated_at)
SELECT id, kind, title, company, industry, city, stage, amount, team_id, is_public, notes,
       DATE '2026-12-01' - days_ago
FROM UNNEST($1::int[], $2::text[], $3::text[], $4::text[], $5::text[], $6::text[], $7::text[],
            $8::bigint[], $9::text[], $10::bool[], $11::text[], $12::int[])
     AS t(id, kind, title, company, industry, city, stage, amount, team_id, is_public, notes, days_ago)";

struct Record {
    id: i32,
    kind: &'static str,
    title: String,
    company: String,
    industry: &'static str,
    city: &'static str,
    stage: Option<&'static str>,
    amount: Option<i64>,
    team: &'static str,
    is_public: bool,
    notes: String,
    days_ago: i32,
}

#[tokio::main]
async fn main() -> Result<()> {
    let database_url = std::env::var("DATABASE_URL").context("defina DATABASE_URL")?;
    let fga_url = std::env::var("OPENFGA_URL").context("defina OPENFGA_URL")?;
    let db = PgPoolOptions::new()
        .max_connections(1)
        .connect(&database_url)
        .await
        .context("conectando no Postgres")?;

    if already_seeded(&db, &fga_url).await {
        println!("seed: os dados já existem, nada a fazer");
        return Ok(());
    }

    let records = generate_records();
    let public = records.iter().filter(|r| r.is_public).count();
    println!("gerados {} registros ({public} públicos)", records.len());

    load_postgres(&db, &records).await?;
    println!("postgres: tabelas teams, users e records carregadas");

    let store_id = load_openfga(&fga_url, &records).await?;
    smoke_test(&fga_url, &store_id, &records).await?;
    println!("seed concluído");
    Ok(())
}

/// u01..u10 -> sul, u11..u20 -> sudeste, ... (10 usuários por time)
fn users() -> impl Iterator<Item = (String, &'static str)> {
    (0..TEAMS.len() * USERS_PER_TEAM)
        .map(|i| (format!("u{:02}", i + 1), TEAMS[i / USERS_PER_TEAM].0))
}

fn generate_records() -> Vec<Record> {
    let mut rng = Rng(42);
    (1..=NUM_RECORDS)
        .map(|id| {
            let team = rng.pick(&TEAMS);
            // 90% dos registros ficam na região do time; 10% numa região qualquer.
            let city = if rng.percent(90) {
                rng.pick(&team.2)
            } else {
                let other = rng.pick(&TEAMS);
                rng.pick(&other.2)
            };
            let c = rng.below((COMPANY_PREFIX.len() * COMPANY_SUFFIX.len()) as u64) as usize;
            let company = format!(
                "{} {}",
                COMPANY_PREFIX[c % COMPANY_PREFIX.len()],
                COMPANY_SUFFIX[c / COMPANY_PREFIX.len()]
            );
            let industry = INDUSTRIES[(c + c / COMPANY_PREFIX.len()) % INDUSTRIES.len()];

            let (kind, title, stage, amount) = match rng.below(100) {
                0..50 => {
                    let deal = rng.pick(&DEAL_KINDS);
                    let stage = pick_stage(&mut rng);
                    let amount = random_amount(&mut rng);
                    ("negocio", format!("{deal} - {company}"), Some(stage), Some(amount))
                }
                50..75 => ("conta", company.clone(), None, None),
                _ => {
                    let first = rng.pick(&FIRST_NAMES);
                    let last = rng.pick(&LAST_NAMES);
                    let role = rng.pick(&ROLES);
                    ("contato", format!("{first} {last} ({role})"), None, None)
                }
            };
            // De 1 a 4 frases: registros com notas longas pesam mais quando vão para o modelo.
            let n = 1 + rng.below(4);
            let notes = (0..n).map(|_| rng.pick(&NOTES)).collect::<Vec<_>>().join(" ");

            Record {
                id,
                kind,
                title,
                company,
                industry,
                city,
                stage,
                amount,
                team: team.0,
                is_public: rng.percent(PUBLIC_PERCENT),
                notes,
                days_ago: rng.below(700) as i32,
            }
        })
        .collect()
}

fn pick_stage(rng: &mut Rng) -> &'static str {
    let mut roll = rng.below(100);
    for (stage, weight) in STAGES {
        if roll < weight {
            return stage;
        }
        roll -= weight;
    }
    unreachable!("os pesos somam 100")
}

/// Cauda longa: a maioria dos negócios é pequena e poucos são grandes (R$ 5 mil a R$ 1 milhão).
fn random_amount(rng: &mut Rng) -> i64 {
    let u = rng.below(10_000) as f64 / 10_000.0;
    let reais = 5_000.0 + 995_000.0 * u.powi(3);
    (reais / 100.0).round() as i64 * 100
}

/// Já foi feito se o Postgres tem os 5.000 registros e o OpenFGA tem o store "crm".
async fn already_seeded(db: &PgPool, fga: &str) -> bool {
    let rows: Result<i64, _> = sqlx::query_scalar("SELECT count(*) FROM records").fetch_one(db).await;
    let stores = send(reqwest::Client::new().get(format!("{fga}/stores"))).await;
    let has_store = stores.is_ok_and(|s| {
        s["stores"].as_array().is_some_and(|list| list.iter().any(|s| s["name"] == STORE_NAME))
    });
    matches!(rows, Ok(n) if n == NUM_RECORDS as i64) && has_store
}

async fn load_postgres(db: &PgPool, records: &[Record]) -> Result<()> {
    sqlx::raw_sql(SCHEMA).execute(db).await.context("criando tabelas")?;
    for (id, name, _) in TEAMS {
        sqlx::query("INSERT INTO teams (id, name) VALUES ($1, $2)")
            .bind(id)
            .bind(name)
            .execute(db)
            .await?;
    }
    for (user_id, team_id) in users() {
        sqlx::query("INSERT INTO users (id, team_id) VALUES ($1, $2)")
            .bind(user_id)
            .bind(team_id)
            .execute(db)
            .await?;
    }
    sqlx::query(INSERT_RECORDS)
        .bind(records.iter().map(|r| r.id).collect::<Vec<_>>())
        .bind(records.iter().map(|r| r.kind).collect::<Vec<_>>())
        .bind(records.iter().map(|r| r.title.as_str()).collect::<Vec<_>>())
        .bind(records.iter().map(|r| r.company.as_str()).collect::<Vec<_>>())
        .bind(records.iter().map(|r| r.industry).collect::<Vec<_>>())
        .bind(records.iter().map(|r| r.city).collect::<Vec<_>>())
        .bind(records.iter().map(|r| r.stage).collect::<Vec<_>>())
        .bind(records.iter().map(|r| r.amount).collect::<Vec<_>>())
        .bind(records.iter().map(|r| r.team).collect::<Vec<_>>())
        .bind(records.iter().map(|r| r.is_public).collect::<Vec<_>>())
        .bind(records.iter().map(|r| r.notes.as_str()).collect::<Vec<_>>())
        .bind(records.iter().map(|r| r.days_ago).collect::<Vec<_>>())
        .execute(db)
        .await
        .context("inserindo registros")?;
    Ok(())
}

/// Cria o store "crm" no OpenFGA, grava o modelo e as tuplas. Devolve o id do store.
async fn load_openfga(fga: &str, records: &[Record]) -> Result<String> {
    let http = reqwest::Client::new();

    // Apaga stores antigos com o mesmo nome, para o seed poder rodar várias vezes.
    let stores = send(http.get(format!("{fga}/stores"))).await?;
    for store in stores["stores"].as_array().into_iter().flatten() {
        if store["name"] == STORE_NAME {
            let id = store["id"].as_str().unwrap_or_default();
            send(http.delete(format!("{fga}/stores/{id}"))).await?;
        }
    }

    let store = send(http.post(format!("{fga}/stores")).json(&json!({ "name": STORE_NAME }))).await?;
    let store_id = store["id"].as_str().context("store sem id")?.to_string();

    let model: Value = serde_json::from_str(include_str!("../../openfga/model.json"))?;
    let model = send(http.post(format!("{fga}/stores/{store_id}/authorization-models")).json(&model)).await?;
    let model_id = model["authorization_model_id"].as_str().context("modelo sem id")?.to_string();

    let mut tuples = Vec::new();
    for (user_id, team_id) in users() {
        tuples.push(json!({ "user": format!("user:{user_id}"), "relation": "member", "object": format!("team:{team_id}") }));
    }
    for r in records {
        let object = format!("record:{}", r.id);
        tuples.push(json!({ "user": format!("team:{}", r.team), "relation": "owner_team", "object": object }));
        if r.is_public {
            tuples.push(json!({ "user": "user:*", "relation": "public", "object": object }));
        }
    }
    // O OpenFGA aceita no máximo 100 tuplas por escrita (configuração padrão).
    for chunk in tuples.chunks(100) {
        send(http.post(format!("{fga}/stores/{store_id}/write")).json(&json!({
            "writes": { "tuple_keys": chunk },
            "authorization_model_id": model_id,
        })))
        .await?;
    }
    println!("openfga: store {store_id}, modelo {model_id}, {} tuplas", tuples.len());
    Ok(store_id)
}

/// Confere três casos conhecidos, para falhar cedo se o modelo ou as tuplas estiverem errados.
async fn smoke_test(fga: &str, store_id: &str, records: &[Record]) -> Result<()> {
    let http = reqwest::Client::new();
    let own = records.iter().find(|r| r.team == "sul" && !r.is_public).context("sem registro")?;
    let other = records.iter().find(|r| r.team != "sul" && !r.is_public).context("sem registro")?;
    let public = records.iter().find(|r| r.team != "sul" && r.is_public).context("sem registro")?;

    // u01 é do time sul.
    for (record, expected) in [(own, true), (other, false), (public, true)] {
        let resp = send(http.post(format!("{fga}/stores/{store_id}/check")).json(&json!({
            "tuple_key": { "user": "user:u01", "relation": "viewer", "object": format!("record:{}", record.id) }
        })))
        .await?;
        let allowed = resp["allowed"].as_bool().unwrap_or(false);
        if allowed != expected {
            bail!("checagem errada para record:{} (esperado {expected}, veio {allowed})", record.id);
        }
    }
    println!("openfga: teste ok (u01 vê o próprio time e os públicos, e não vê os outros)");
    Ok(())
}

/// Envia a requisição e devolve o JSON da resposta, ou um erro com o corpo se o status não for 2xx.
async fn send(req: reqwest::RequestBuilder) -> Result<Value> {
    let resp = req.send().await?;
    let status = resp.status();
    let body = resp.text().await?;
    if !status.is_success() {
        bail!("OpenFGA respondeu {status}: {body}");
    }
    Ok(if body.is_empty() { Value::Null } else { serde_json::from_str(&body)? })
}

/// Gerador pseudoaleatório SplitMix64: determinístico e sem dependência externa.
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }
    fn below(&mut self, n: u64) -> u64 {
        self.next() % n
    }
    fn pick<T: Copy>(&mut self, items: &[T]) -> T {
        items[self.below(items.len() as u64) as usize]
    }
    fn percent(&mut self, p: u64) -> bool {
        self.below(100) < p
    }
}
