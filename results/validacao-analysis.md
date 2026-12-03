# Análise das execuções de carga

Fontes: `results/<run>.csv` (gerado pelo loadgen: tempo no cliente, categoria, resultado) e os
spans de cada trace no Tempo, salvos em `results/traces/<trace_id>.json`. Cada etapa é a soma
da duração dos spans dela (ex.: Autorização = soma dos spans `authz.filter` da tarefa).
Duração de cada span: atributo `elapsed_ms` (relógio monotônico) quando existe; senão, fim − início do span.
Percentis pelo posto mais próximo. Com poucas tarefas por execução, p90 é quase o máximo.

## 1. Resumo por execução

| Execução | Concorrência | Tarefas | OK | Falhas | Cliente p50 (s) | Cliente p90 (s) | Cliente máx (s) | Chamadas ao modelo | Buscas | Checagens | Tokens entrada | Tokens saída (raciocínio) | Custo estimado (US$) |
|---|---|---|---|---|---|---|---|---|---|---|---|---|---|
| validacao | 1 | 1 | 1 | 0 | 2.1 | 2.1 | 2.1 | 2 | 1 | 58 | 2373 | 111 (53) | 0.000160 |

## 2. Tempo por etapa e por nível de carga

Média por tarefa, percentis e participação no tempo total (soma da etapa ÷ soma das durações das tarefas).

**validacao** (concorrência 1, 1 tarefas com trace)

| Etapa | Média (s) | p50 (s) | p90 (s) | Máx (s) | % do tempo |
|---|---|---|---|---|---|
| Modelo (chamadas ao LLM) | 1.81 | 1.81 | 1.81 | 1.81 | 88% |
| Espera por limite de uso (429) | 0.00 | 0.00 | 0.00 | 0.00 | 0% |
| Autorização (checagens no OpenFGA) | 0.19 | 0.19 | 0.19 | 0.19 | 9% |
| Banco (consulta no Postgres) | 0.03 | 0.03 | 0.03 | 0.03 | 2% |
| Resto da busca (rede, JSON) | 0.01 | 0.01 | 0.01 | 0.01 | 1% |
| Resto do agente | 0.00 | 0.00 | 0.00 | 0.00 | 0% |
| **Tarefa inteira** | 2.04 | 2.04 | 2.04 | 2.04 | 100% |

## 3. Cada tarefa (da mais lenta para a mais rápida)

| Execução | Tarefa | Categoria | Resultado | Total (s) | Modelo (s) | Autorização (s) | Banco (s) | Espera 429 (s) | Chamadas | Buscas | Checagens (% negadas) | Tokens entrada (maior chamada) | Tokens saída (raciocínio) | trace_id |
|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|
| validacao | c2 | contagem | ok | 2.0 | 1.8 | 0.2 | 0.03 | 0.0 | 2 | 1 | 58 (7%) | 2373 (1718) | 111 (53) | `e0cac4f059a34a595f8f5f49348f6bcf` |

## 4. O que explica o tempo de cada etapa

| Execução | Chamadas ao modelo | Duração p50 (s) | p90 (s) | Correlação duração × tokens de saída | × tokens de entrada | Checagens | Checagem p50 (ms) | p95 (ms) | máx (ms) | Correlação autorização × nº de checagens |
|---|---|---|---|---|---|---|---|---|---|---|
| validacao | 2 | 0.66 | 1.14 | - | - | 58 | 2.37 | 6.97 | 26.7 | - |

### Chamadas ao modelo mais lentas

| Execução | Tarefa | Chamada | Duração (s) | Tokens entrada | Tokens saída (raciocínio) | Tokens de saída por segundo |
|---|---|---|---|---|---|---|
| validacao | c2 | 1ª | 1.1 | 655 | 72 (30) | 63 |
| validacao | c2 | 2ª | 0.7 | 1718 | 39 (23) | 59 |

Velocidade mediana de todas as chamadas: 59 tokens de saída por segundo.

## 5. Conferência da medição

O início e o fim de cada span vêm do relógio do sistema, que pode pular. Desde que os spans passaram
a gravar `elapsed_ms` (duração pelo relógio monotônico), a análise usa esse valor. Execuções
anteriores usam a duração do span e são conferidas pelo tempo monotônico do agente (`server_ms` no CSV).

- Com `elapsed_ms` (1 tarefas): 6 spans em que o relógio do sistema divergiu mais de 100 ms (maior divergência: 676 ms). Esses saltos não afetam os números acima.
