# Telemetria de um agente de IA — relatório

**O que construí.** Um agente em Rust que deixa o modelo (`nvidia/nemotron-3.5-lightning:free`,
via OpenRouter) decidir as buscas por tool calling. A busca é uma API em Rust sobre Postgres
(5.000 registros sintéticos) que pergunta ao OpenFGA se o usuário pode ver cada registro (50
usuários em 5 times; cada um vê o próprio time e os públicos, cerca de 27,5%). Traces, métricas e
logs vão por OpenTelemetry para o Grafana. Um trace por tarefa, e cada log traz o `trace_id`. Tudo
sobe com `docker compose up -d --build`.

**O que medi e por quê.** Por tarefa: tempo por etapa (modelo, espera por 429, autorização,
banco), chamadas ao modelo, tokens (entrada, saída, raciocínio), custo, buscas, checagens,
candidatos × permitidos, bytes devolvidos ao modelo e tipo de erro. Cada medida testa uma hipótese
(checagem um registro por vez, tokens que crescem, voltas demais, limite de uso); tokens por
segundo separam "provedor lento" de "a tarefa gera muito". **A telemetria não guarda** o texto da
pergunta e da resposta, filtros de texto livre (podem trazer nome de cliente) nem o id do usuário,
que vira um pseudônimo (HMAC): só tamanhos, contagens e valores de lista fechada.

**Carga.** 10 perguntas fixas em 6 categorias, com 1 e com 5 tarefas ao mesmo tempo; 5 execuções,
50 tarefas. Basta para explicar as causas: cada trace mostra o mecanismo inteiro, e as mesmas
causas se repetem entre execuções. Não basta para percentis de cauda precisos (com 10 tarefas, o
p90 é quase o máximo). O limite é a cota gratuita: 50 chamadas por dia, e cada execução gasta
cerca de 24. A melhoria, que não depende do modelo, teve 560 buscas.

**Tabela** (`base2-c1` × `base2-c5`, mesmo dia; média por tarefa e % do tempo;
`results/analysis.md`):

| Etapa | 1 tarefa por vez | 5 ao mesmo tempo |
|---|---|---|
| Modelo | 9,8 s (84%) | 5,5 s (41%) |
| Espera por limite de uso (429) | 0 | 5,1 s (38%): uma espera de 51 s |
| Autorização (OpenFGA) | 1,8 s (15%); 3,1 ms por checagem | 2,6 s (20%); 6,2 ms por checagem |
| Banco | 0,04 s | 0,13 s |
| Tarefa: p50 / p90 / máximo | 6,9 / 20,7 / 43,3 s | 5,0 / 11,1 / 78,9 s |
| Custo estimado das 10 tarefas | US$ 0,0037 | US$ 0,0028 |

**Por que demoram:** o modelo domina, e a velocidade do provedor vai de 11 a 135 tokens/s (houve
um travamento de 120 s, a única falha). Perguntas que a ferramenta não resolve numa busca geram
voltas: "negócios abertos" teve de 1 a 6 buscas. Com 5 ao mesmo tempo, aparecem esperas por 429, e
cada checagem fica 2 vezes mais lenta; cada chamada ao modelo, não (p50 de 1,8 s nos dois níveis).
**Por que custam caro:** 77% do custo é entrada, e cada volta reenvia o histórico (655 → 7.239
tokens por chamada); a tarefa mais cara custou 8,3 vezes a mediana. Piores casos e falhas, com os
traces: `results/worst-cases.md`.

**Melhoria: checagens em lote.** A autorização era o maior tempo que é nosso (o modelo é externo)
e o que piorava com carga. Troquei uma chamada ao OpenFGA por registro por `batch-check` de até 50
(chave `AUTHZ_MODE`). Medi sem o modelo: reenviei à API as 14 buscas do agente, 10 vezes por modo,
em ordem A-B-B-A (`results/improvement.md`):

| Medida | Antes | Depois |
|---|---|---|
| Busca: p50 com 1 / 5 ao mesmo tempo | 1.136 / 1.294 ms | 132 / 449 ms |
| Pedidos ao OpenFGA por busca | 340 | 7,4 |
| Telemetria por tarefa do agente | ~460 spans, ~410 KB; ~10% do tempo da busca | 16 spans, 22 KB; sem custo medível |

As 560 respostas foram idênticas nos dois modos. Na tarefa inteira (`base-c5` × `after-c5`, mesmo
dia), a autorização caiu de 1,54 para 0,39 s em média; o p90 não mudou, porque é do modelo. **O que
piorou:** com 5 buscas ao mesmo tempo o OpenFGA satura (p50 em lote de 132 para 449 ms), e o trace
deixa de mostrar a decisão de cada registro, só o total por lote.

**SLOs e alertas** (`docs/slos-e-alertas.md`). SLOs: 95% das tarefas com resposta boa (sem falha e
sem busca com erro; medido 98%) e 95% das respondidas em até 30 s (medido 95,9%). Meta de custo:
até US$ 0,0005 por tarefa (medido US$ 0,00029).

| Alerta | Limite e janela | Quem recebe | O que faz | Por que |
|---|---|---|---|---|
| Tarefas falhando | > 30% em 15 min (mín. 10) | Plantão (página) | Age pelo `error_type` | 6× o orçamento; alarme falso a cada ~47 dias |
| Tarefas lentas | > 10% acima de 30 s em 30 min | Canal do time | Acha a etapa no trace | 2× o orçamento; 1 caso isolado não toca |
| Custo por tarefa | média > US$ 0,0005 em 1 h | Time e dono do orçamento | Vê voltas, tokens, preço | 1,7× a média; 1 tarefa cara não dispara |

**Medido × suposto.** Medido: tudo nas tabelas, com o trace de origem. Suposto: o custo (preço da
versão paga; a gratuita cobra zero), se as respostas estão certas (não guardo o texto) e o tráfego
real, de que dependem os mínimos dos alertas. Ressalvas medidas: o relógio da VM do Docker anda
2,1% devagar e pula (por isso cada span grava a duração pelo relógio monotônico); e o tempo por
checagem variou entre dias (1,5 ms em 03/12 e 3,1 ms em 08/12, ambos na tomada) por uma causa que
não isolei, então só comparo execuções do mesmo dia.

**Com mais tempo:** melhorar a ferramenta (filtro com várias etapas, ordenação por valor, um modo
que só conta); limitar o ritmo de chamadas no agente em vez de descobrir o limite pelo 429; timeout
de 30 a 45 s com nova tentativa e um modelo reserva; amostragem que guarde todas as falhas e as
tarefas lentas e só parte das outras; mais tarefas, com créditos, para medir a cauda.

**Outra linguagem.** A análise (`analysis/*.py`) é Python, só com a biblioteca padrão: junta os
CSVs da carga com os traces do Tempo e gera as tabelas. É código de exploração, que mudou muito e
não faz parte do sistema que roda.

**IA e horas.** Cerca de 6 h minhas. O Claude Code escreveu a maior parte do código e dos
documentos; eu decidi o caminho (modelos gratuitos, tudo no Docker, qual melhoria), rodei cada fase
e revisei até saber explicar. Ele também ajudou a achar erros de medição: o relógio da VM, a
variação entre dias e alertas que não viam a primeira falha de um tipo novo.
