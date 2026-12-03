# Telemetria de um agente de IA (case Atlas)

> Em construção. Este README é atualizado a cada fase.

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

O primeiro build leva uns 3 minutos. Depois disso:

| Serviço | O que é | Endereço |
|---|---|---|
| `postgres` | Banco do CRM (`crm`) e do OpenFGA (`openfga`) | `localhost:5432` (usuário/senha `crm`) |
| `openfga` | Serviço de autorização | `http://localhost:8080` |
| `lgtm` | Grafana com Tempo (traces), Prometheus (métricas) e Loki (logs) | `http://localhost:3000` |
| `seed` | Gera os dados e as permissões, depois sai (não faz nada se os dados já existem) | — |
| `search-api` | API de busca: Postgres + uma checagem no OpenFGA por registro | `http://localhost:8001/search` |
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

### Onde ver a telemetria

No Grafana (`http://localhost:3000`), menu **Explore**:
- **Tempo**: traces. Busque pelo serviço `search-api` ou pelo trace id.
- **Loki**: logs (`{service_name="search-api"}`). Cada linha traz `trace_id` e `span_id`, e no terminal a linha começa com `trace_id=...`.
- **Prometheus**: métricas `authz_check_duration_seconds`, `search_candidates`, `db_client_operation_duration_seconds` e `http_server_request_duration_seconds`.

## Dados (sintéticos e determinísticos)

- 5 times, um por região: `sul`, `sudeste`, `nordeste`, `centro-oeste` e `norte`.
- 50 usuários, `u01` a `u50`, com 10 por time (`u01`–`u10` no `sul`, `u11`–`u20` no `sudeste` e assim por diante).
- 5.000 registros de CRM: negócios (50%), contas (25%) e contatos (25%). 10% dos registros são públicos.
- Regra de acesso (`openfga/model.fga`): o usuário vê os registros do próprio time e os públicos, cerca de 27,5% do total.

O seed usa uma semente fixa e gera sempre os mesmos dados. Assim, as medições de antes e depois rodam nas mesmas condições.
