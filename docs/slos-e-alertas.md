# SLOs e alertas

Os alertas estão em `infra/grafana/alerts.yaml` e são carregados pelo Grafana quando o container
`lgtm` sobe (Alerting → Alert rules, pasta "Case Atlas"). Os números "medidos" vêm das 30 tarefas
das execuções de carga (`base-c1`, `base-c5` e `after-c5`, em `results/`). É uma amostra pequena:
os limites são um ponto de partida, a recalibrar com tráfego real.

## SLOs (janela de 28 dias)

| SLO | Evento bom | Meta | Medido | Métrica |
|---|---|---|---|---|
| Sucesso | A tarefa respondeu, e nenhuma busca dela falhou | 95% | 29 de 30 (96,7%) | `agent_tasks_total`: bom = `error_type` vazio |
| Latência | Uma tarefa respondida termina em até 30 s | 95% | 29 de 29 (100%); em até 20 s, 27 de 29 | `agent_task_duration_seconds`, bucket `le="30"` |
| Custo (meta de orçamento) | Custo médio por tarefa até US$ 0,0005 | — | US$ 0,00027 em média; a mais cara, US$ 0,0011 | `agent_task_cost_USD` |

**Por que essas metas:**
- **95% de sucesso, e não 99%.** O sistema depende de um provedor gratuito, e a única falha medida
  (1 em 30) foi dele: aceitou a chamada e travou a resposta por 120 s. Uma meta de 99% seria quebrada
  por algo que hoje não controlamos. Com um modelo reserva, um timeout menor e uma nova tentativa,
  dá para subir a meta.
- **Uma busca com erro conta como falha.** Quando a busca falha (por exemplo, com o OpenFGA fora do
  ar), o erro volta ao modelo como texto, e ele responde mesmo assim, sem os dados. Para o usuário,
  isso não é sucesso. Antes desse ajuste, a autorização fora do ar não apareceria em nenhum alerta.
- **30 s, e não 20 s.** A tarefa mais lenta que deu certo levou 27,7 s, com o provedor a 11 tokens/s.
  Com 20 s, 2 das 29 tarefas já estourariam só pela velocidade do provedor. O SLO de latência conta
  só as tarefas respondidas; as que falharam já contam no de sucesso, sem contar duas vezes.
- **Custo não é um SLO do usuário**, é uma meta de orçamento. O custo é estimado com o preço da
  versão paga do modelo, porque a gratuita cobra zero.

## Os 3 alertas

Os três alertam pelo sintoma (falha, lentidão, custo), e não pela causa. As métricas e os spans
por etapa (modelo, autorização, banco, esperas por 429) servem para achar a causa depois que o
alerta toca; a descrição de cada alerta no Grafana traz esse roteiro.

### 1. Tarefas falhando (página)
- **Limite e janela:** mais de 30% das tarefas sem resposta boa nos últimos 15 min, com pelo
  menos 10 tarefas na janela, por 1 min seguido.
- **Quem recebe:** o plantão do time do agente, a qualquer hora (`severidade=pagina`). Usuários
  estão ficando sem resposta, e as ações abaixo estão ao alcance do time.
- **O que faz:** olha o tipo de erro (`sum by (error_type) (increase(agent_tasks_total[15m]))`):
  - `rate_limited`: reduz a concorrência ou troca para o modelo reserva;
  - `timeout` ou `provider_error`: confere o status do OpenRouter e troca de modelo ou de provedor;
  - `llm_http_error`: chave, créditos ou nome do modelo;
  - `network_error`: o agente não alcança o provedor;
  - `max_turns` ou `empty_answer`: volta a última mudança de prompt, modelo ou ferramenta;
  - `tool_error`: a busca falhou; olha os spans `execute_tool` com erro (search-api, Postgres, OpenFGA).
- **Por que esse limite:**
  - 30% é 6 vezes o orçamento de erro (5%); se durar, o orçamento do mês acaba em menos de 5 dias.
  - O mínimo de 10 tarefas evita página por acaso. Com a taxa de falha medida (1 em 30), a chance
    de 4 falhas em 10 tarefas é de 0,02% por janela: cerca de um alarme falso a cada 47 dias,
    contando uma janela cheia a cada 15 min. Com o limite que escrevi primeiro (mais de 25% de pelo
    menos 4 tarefas), seria um a cada 1,6 dia (conta no fim deste documento).
  - Uma falha isolada, como a do `base-c5` (1 em 10), não acorda ninguém; ela fica no orçamento.
  - Testado: com o provedor inalcançável, o alerta ficou pendente em ~30 s e disparou em ~80 s.

### 2. Tarefas lentas (aviso)
- **Limite e janela:** mais de 10% das tarefas respondidas levaram mais de 30 s nos últimos 30 min,
  com pelo menos 10 tarefas, por 5 min seguidos.
- **Quem recebe:** o canal do time do agente, em horário comercial (`severidade=aviso`). Os
  usuários ainda recebem resposta, e a causa mais provável, o provedor, é externa: a ação é uma
  decisão (trocar de modelo), não um conserto de madrugada.
- **O que faz:** abre no Tempo as tarefas lentas (`{ name = "agent.task" && span.elapsed_ms > 30000 }`)
  e vê qual etapa cresceu:
  - chamada ao modelo longa, com poucos tokens por segundo: provedor degradado; troca de modelo;
  - muitos tokens de raciocínio, com velocidade normal: pergunta ou prompt novo; revê;
  - spans `llm.retry_wait`: limite de uso; reduz a concorrência;
  - `authz.filter` longo: OpenFGA; confere `authz_filter_duration_seconds` por `authz_mode`.
- **Por que esse limite:** 10% é o dobro do orçamento do SLO de latência. Uma janela de 30 min e
  pelo menos 10 tarefas pedem 2 tarefas lentas, e não uma só: uma chamada lenta isolada do
  provedor (como a de 17,8 s no `base-c1`) não deve tocar. Medido: 0 de 29 passaram de 30 s.

### 3. Custo por tarefa alto (aviso)
- **Limite e janela:** custo médio por tarefa acima de US$ 0,0005 na última hora, com pelo menos
  10 tarefas, por 15 min seguidos.
- **Quem recebe:** o time do agente e o dono do orçamento, em horário comercial
  (`severidade=aviso`). Não há impacto imediato no usuário: o custo se acumula em dias, então
  algumas horas para reagir não mudam nada.
- **O que faz:** procura o que mudou por tarefa:
  - mais chamadas ao modelo (`agent_task_llm_calls`): o modelo repete buscas porque a ferramenta
    não resolve a pergunta numa busca só;
  - mais tokens por chamada (`gen_ai_client_token_usage`): resultados de busca maiores (limite
    alto, campos grandes);
  - preço: confere `LLM_MODEL` e os preços configurados.

  No Tempo, `{ span.agent.cost_usd > 0.001 }` mostra as tarefas caras.
- **Por que esse limite:** US$ 0,0005 é quase o dobro da média medida (US$ 0,00027) e 1,4 vez a
  execução mais cara (`base-c1`, US$ 0,00035 por tarefa). Uma tarefa cara isolada não dispara:
  9 tarefas normais (US$ 0,0002) e 1 como a `m2` (US$ 0,0011) dão US$ 0,00029. Precisa de 4 caras
  em 10 (US$ 0,00056), ou seja, uma mudança de comportamento, não um caso isolado.

## Decisões e armadilhas

- **Contador que começa em zero.** O histograma de duração das tarefas cria a série de um erro
  só na primeira vez que ele acontece, já valendo 1. O `increase()` do Prometheus não vê essa
  primeira subida. Na prática, a falha do `base-c5` não aparecia em `increase()` (dava 0). Por
  isso o agente tem o contador `agent.tasks`, que nasce em zero para cada combinação de resultado
  e tipo de erro (`TASK_ERROR_TYPES` em `src/bin/agent.rs`). No teste, as 10 falhas apareceram.
- **Sem alerta direto na autorização.** O usuário só sente a autorização lenta se a tarefa ficar
  lenta, e o alerta 2 cobre isso. O tempo de autorização, inclusive por modo, fica para o
  diagnóstico (`authz_filter_duration_seconds`).
- **Pouco tráfego.** Com menos de 10 tarefas a cada 15 min, o alerta 1 nunca toca, nem com tudo
  falhando. É a troca por não acordar ninguém à toa. Com o tráfego real, os mínimos e as janelas
  devem ser recalibrados. Com tráfego maior, o caminho é o alerta por velocidade de queima do
  orçamento em duas janelas: página com 14,4 vezes em 1 h, confirmada em 5 min; aviso com 1 vez
  em 3 dias.
- **Para onde vai o alerta.** Neste ambiente local não há para onde mandar (e-mail, Slack ou
  pager); o alerta aparece no Grafana. Os rótulos `equipe` e `severidade` são o que uma política
  de notificação usaria para rotear.
- **Ainda não conferido com dados reais:** os valores das consultas dos alertas 2 e 3. Os dados de
  métricas anteriores se perderam quando o container `lgtm` foi recriado (agora ele tem volume).
  Conferir na próxima execução de carga contra o `analyze.py`.

## Demonstração do alerta 1 (sem gastar cota do modelo)

```bash
LLM_BASE_URL=http://127.0.0.1:9 docker compose up -d agent    # provedor inalcançável
docker compose run --rm --no-deps loadgen --run demo-falhas --concurrency 5 --repeat 2
# Grafana → Alerting → Alert rules: "Tarefas falhando" fica Pending em ~30 s e Firing em ~1,5 min
docker compose up -d agent                                     # volta ao normal
```

O `--repeat 2` manda 20 tarefas. Como o `increase()` extrapola, 10 falhas podem virar 9,9 e ficar
abaixo do mínimo de 10 tarefas. A chave do modelo não sai da máquina: a porta 9 local recusa a
conexão.

### Conta do alarme falso

Com taxa de falha p = 1/30, a chance de pelo menos k falhas em n tarefas é a soma de
C(n, i) · pⁱ · (1 − p)ⁿ⁻ⁱ para i de k a n:

| Regra | Falhas necessárias | Chance por janela | Alarme falso a cada |
|---|---|---|---|
| Mais de 25%, pelo menos 4 tarefas | 2 em 4 | 0,64% | ~1,6 dia |
| Mais de 25%, pelo menos 10 tarefas | 3 em 10 | 0,37% | ~2,8 dias |
| **Mais de 30%, pelo menos 10 tarefas (escolhida)** | 4 em 10 | 0,02% | ~47 dias |
| Mais de 50%, pelo menos 10 tarefas | 6 em 10 | ~0% | nunca, mas perde degradações parciais |
