# Telemetria de um agente de IA (case Atlas)

Relatório de uma página: [docs/relatorio.md](docs/relatorio.md) (também em [PDF](docs/relatorio.pdf)). Piores casos e falhas, com os traces: [results/worst-cases.md](results/worst-cases.md). SLOs e alertas: [docs/slos-e-alertas.md](docs/slos-e-alertas.md).

## Como rodar

Pré-requisito: Docker (com Docker Compose). Não é preciso ter Rust instalado: tudo compila dentro do Docker.

1. Crie uma chave em https://openrouter.ai/keys. A conta gratuita basta.
2. Copie `.env.example` para `.env` e preencha `OPENROUTER_API_KEY`.
3. Suba tudo:

```bash
docker compose up -d --build
```

Modelo padrão: `nvidia/nemotron-3.5-lightning:free`, que é gratuito e tem tool calling. Para trocar, defina `LLM_MODEL` no `.env`. O custo de cada tarefa é estimado com o preço da versão paga do mesmo modelo (`LLM_PRICE_INPUT_PER_MTOK` e `LLM_PRICE_OUTPUT_PER_MTOK`), porque no modelo gratuito o custo cobrado é zero.

### Fazer uma pergunta ao agente

```bash
curl -s localhost:8000/ask -H 'content-type: application/json' \
  -d '{"user_id":"u01","question":"Quais negócios em proposta temos em Curitiba?"}'
```

A resposta traz o texto, o `trace_id` e um resumo da tarefa: chamadas ao modelo, buscas, tokens e custo estimado.

Tempo para subir do zero, medido em 08/12 num clone limpo (12 CPUs e 3,9 GB de memória para o Docker):
- build da imagem sem nenhum cache, incluindo baixar a imagem do Rust: 2,4 min;
- subida dos serviços (banco, OpenFGA, seed, APIs): 44 s até a busca responder, 83 s até o Grafana;
- download das outras imagens (Grafana/LGTM, Postgres, OpenFGA): cerca de 1,1 GB comprimido, de 1,5 a 3 min entre 50 e 100 Mbit/s.

No total, de 5 a 7 minutos. Depois disso:

| Serviço | O que é | Endereço |
|---|---|---|
| `postgres` | Banco do CRM (`crm`) e do OpenFGA (`openfga`) | `localhost:5432` (usuário/senha `crm`) |
| `openfga` | Serviço de autorização | `http://localhost:8080` |
| `lgtm` | Grafana com Tempo (traces), Prometheus (métricas) e Loki (logs) | `http://localhost:3000` |
| `seed` | Gera os dados e as permissões, depois sai (não faz nada se os dados já existem) | — |
| `search-api` | API de busca: Postgres + checagem de permissão no OpenFGA para cada registro (em lotes de 50) | `http://localhost:8001/search` |
| `agent` | Agente: modelo de IA via OpenRouter + ferramenta de busca (tool calling) | `http://localhost:8000/ask` |

Para recriar tudo do zero: `docker compose down -v && docker compose up -d --build`.

### Testar a API de busca

```bash
curl -s localhost:8001/search -H 'content-type: application/json' \
  -d '{"user_id":"u01","kind":"negocio","stage":"proposta","city":"Curitiba","limit":3}'
```

Filtros opcionais: `text` (procura no título, na empresa e nas notas), `kind` (`conta`, `contato` ou `negocio`), `stage`, `city`, `min_amount` e `limit` (padrão 10, máximo 50). A resposta traz os registros permitidos e `total_visible`.

### Rodar a carga e analisar

A carga é a lista fixa de `load/workload.json`: 10 tarefas, cada uma com pergunta, categoria e usuário. Toda execução manda a mesma lista, na mesma ordem.

```bash
docker compose run --rm loadgen --run base-c1 --concurrency 1   # 1 tarefa por vez
docker compose run --rm loadgen --run base-c5 --concurrency 5   # 5 ao mesmo tempo
python analysis/analyze.py results/base-c1.csv results/base-c5.csv
```

- O loadgen grava uma linha por tarefa em `results/<run>.csv`, com os números da tarefa e o `trace_id`.
- O `analyze.py` usa só a biblioteca padrão do Python 3.10 ou mais novo. Ele busca cada trace no Tempo, salva uma cópia em `results/traces/` e gera `results/analysis.md` com o tempo por etapa e por nível de carga.

Limite do plano gratuito do OpenRouter: 20 chamadas por minuto e 50 por dia. Uma tarefa faz de 2 a 6 chamadas, então cabem umas 15 tarefas por dia.

### A melhoria: checagens de permissão em lote

A telemetria mostrou que a autorização é a parte do nosso sistema que mais pesa e a que mais piora com carga: uma chamada ao OpenFGA por registro candidato, uma de cada vez (até 1.000 por busca). A melhoria troca isso por chamadas `batch-check` com até 50 registros cada. As perguntas e as respostas são as mesmas, com até 50 vezes menos idas e voltas.

A chave `AUTHZ_MODE` da `search-api` escolhe o modo: `batch` (padrão) ou `sequential` (o ponto de partida). Para medir sem o ruído e sem a cota do modelo, o `search-load` manda direto à `search-api` as 14 buscas que o modelo pediu no `base-c1` (`load/searches.json`):

```bash
AUTHZ_MODE=sequential docker compose up -d search-api
docker compose run --rm --no-deps search-load --run authz-seq-c1 --concurrency 1 --repeat 10
AUTHZ_MODE=batch docker compose up -d search-api
docker compose run --rm --no-deps search-load --run authz-batch-c1 --concurrency 1 --repeat 10
python analysis/compare.py results/authz-seq-c1.csv results/authz-batch-c1.csv
```

- O `--no-deps` impede que o `run` recrie a `search-api` com a configuração padrão no meio da medição.
- O `compare.py` gera `results/improvement.md`. Além do tempo, ele confere três coisas: que as respostas foram idênticas nos dois modos (hash do resultado de cada busca), que o modo de cada execução é o que o trace diz e que nenhum span se perdeu.
- Para medir o custo da própria telemetria, desligue os traces de um serviço com `OTEL_TRACES_SAMPLER=always_off docker compose up -d search-api`. Medido em 04/12 com as mesmas 14 buscas (`results/notrace-*.csv` × `results/authz-*-c1.csv`): no modo `sequential`, em que cada checagem vira um span, os traces custam cerca de 10% (p50 de 1.136 ms com traces e 1.025 ms sem); no modo `batch`, a diferença fica dentro do ruído (132 ms com traces e 153 ms sem).

### SLOs e alertas

Os 3 alertas (tarefas falhando, tarefas lentas e custo por tarefa alto) estão em `infra/grafana/alerts.yaml` e aparecem no Grafana em **Alerting → Alert rules**, na pasta "Case Atlas". As metas, os limites e o porquê de cada número estão em [docs/slos-e-alertas.md](docs/slos-e-alertas.md), junto com uma demonstração do alerta de falhas que não gasta cota do modelo.

### Onde ver a telemetria

No Grafana (`http://localhost:3000`), menu **Explore**:
- **Tempo**: traces. Busque pelo serviço `search-api` ou pelo trace id.
- **Loki**: logs (`{service_name="search-api"}`). Cada linha traz `trace_id` e `span_id`, e no terminal a linha começa com `trace_id=...`.
- **Prometheus**: métricas `authz_filter_duration_seconds` (etapa de autorização de cada busca, por `authz_mode`), `authz_check_duration_seconds` (cada checagem, no modo `sequential`), `search_candidates`, `db_client_operation_duration_seconds` e `http_server_request_duration_seconds`.

## Dados (sintéticos e determinísticos)

- 5 times, um por região: `sul`, `sudeste`, `nordeste`, `centro-oeste` e `norte`.
- 50 usuários, `u01` a `u50`, com 10 por time (`u01`–`u10` no `sul`, `u11`–`u20` no `sudeste` e assim por diante).
- 5.000 registros de CRM: negócios (50%), contas (25%) e contatos (25%). 10% dos registros são públicos.
- Regra de acesso (`openfga/model.fga`): o usuário vê os registros do próprio time e os públicos, cerca de 27,5% do total.

O seed usa uma semente fixa e gera sempre os mesmos dados. Assim, as medições de antes e depois rodam nas mesmas condições.
