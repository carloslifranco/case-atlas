# Análise das execuções de carga

Fontes: `results/<run>.csv` (gerado pelo loadgen: tempo no cliente, categoria, resultado) e os
spans de cada trace no Tempo, salvos em `results/traces/<trace_id>.json`. Cada etapa é a soma
da duração dos spans dela (ex.: Autorização = soma dos spans `authz.filter` da tarefa).
Percentis pelo posto mais próximo. Com poucas tarefas por execução, p90 é quase o máximo.

## 1. Resumo por execução

| Execução | Concorrência | Tarefas | OK | Falhas | Cliente p50 (s) | Cliente p90 (s) | Cliente máx (s) | Chamadas ao modelo | Buscas | Checagens | Tokens entrada | Tokens saída (raciocínio) | Custo estimado (US$) |
|---|---|---|---|---|---|---|---|---|---|---|---|---|---|
| base-c1 | 1 | 10 | 10 | 0 | 4.2 | 12.7 | 27.7 | 24 | 14 | 4757 | 44632 | 5034 (3349) | 0.003483 |

## 2. Tempo por etapa e por nível de carga

Média por tarefa, percentis e participação no tempo total (soma da etapa ÷ soma das durações das tarefas).

**base-c1** (concorrência 1, 10 tarefas com trace)

| Etapa | Média (s) | p50 (s) | p90 (s) | Máx (s) | % do tempo |
|---|---|---|---|---|---|
| Modelo (chamadas ao LLM) | 7.30 | 3.91 | 12.42 | 27.53 | 91% |
| Espera por limite de uso (429) | 0.00 | 0.00 | 0.00 | 0.00 | 0% |
| Autorização (checagens no OpenFGA) | 0.72 | 0.42 | 1.50 | 2.53 | 9% |
| Banco (consulta no Postgres) | 0.01 | 0.01 | 0.02 | 0.04 | 0% |
| Resto da busca (rede, JSON) | 0.00 | 0.00 | 0.01 | 0.02 | 0% |
| Resto do agente | 0.00 | 0.00 | 0.00 | 0.00 | 0% |
| **Tarefa inteira** | 8.04 | 4.19 | 12.85 | 28.25 | 100% |

## 3. Cada tarefa (da mais lenta para a mais rápida)

| Execução | Tarefa | Categoria | Resultado | Total (s) | Modelo (s) | Autorização (s) | Banco (s) | Espera 429 (s) | Chamadas | Buscas | Checagens (% negadas) | Tokens entrada (maior chamada) | Tokens saída (raciocínio) | trace_id |
|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|
| base-c1 | t1 | texto | ok | 28.2 | 27.5 | 0.7 | 0.02 | 0.0 | 2 | 1 | 460 (73%) | 3946 (3285) | 863 (665) | `2684b4dc546f0306dbc445c04730c8c3` |
| base-c1 | a2 | ampla | ok | 12.8 | 12.4 | 0.4 | 0.00 | 0.0 | 2 | 1 | 382 (73%) | 3602 (2944) | 1515 (1297) | `b613ec7d7d454eee7b7a5f9967521752` |
| base-c1 | m2 | varias_buscas | ok | 12.7 | 10.1 | 2.5 | 0.01 | 0.0 | 5 | 4 | 2002 (73%) | 16538 (5682) | 789 (574) | `d2c129075774e3c263e28cddbdefdad2` |
| base-c1 | c1 | contagem | ok | 6.2 | 5.6 | 0.6 | 0.01 | 0.0 | 2 | 1 | 255 (76%) | 6860 (6204) | 211 (146) | `47ee7f84a441e62784f9fdb97920b5f1` |
| base-c1 | a1 | ampla | ok | 5.4 | 3.9 | 1.5 | 0.01 | 0.0 | 2 | 1 | 1000 (71%) | 1938 (1280) | 335 (146) | `62c07bdae9f4ab38e93e1ac78841d692` |
| base-c1 | e1 | estreita | ok | 4.2 | 4.0 | 0.1 | 0.04 | 0.0 | 2 | 1 | 22 (9%) | 2543 (1884) | 462 (137) | `d137ef1563fa2621ca9f7d9f5ce2828d` |
| base-c1 | m1 | varias_buscas | ok | 4.0 | 3.1 | 0.9 | 0.01 | 0.0 | 3 | 2 | 489 (69%) | 2690 (1123) | 281 (142) | `d5106f96034a06cfc991eb93a8831539` |
| base-c1 | r1 | outra_regiao | ok | 2.8 | 2.5 | 0.3 | 0.01 | 0.0 | 2 | 1 | 84 (87%) | 2404 (1748) | 253 (93) | `f3af4626b5cc0dc1c03aee37a3269f85` |
| base-c1 | e2 | estreita | ok | 2.6 | 2.6 | 0.0 | 0.01 | 0.0 | 2 | 1 | 5 (40%) | 1738 (1079) | 214 (96) | `9d2b5a6d7baed6495992eafd2b773fb4` |
| base-c1 | c2 | contagem | ok | 1.4 | 1.3 | 0.2 | 0.00 | 0.0 | 2 | 1 | 58 (7%) | 2373 (1718) | 111 (53) | `e5df4d7250c100103770846363f542f9` |

## 4. O que explica o tempo de cada etapa

| Execução | Chamadas ao modelo | Duração p50 (s) | p90 (s) | Correlação duração × tokens de saída | × tokens de entrada | Checagens | Checagem p50 (ms) | p95 (ms) | máx (ms) | Correlação autorização × nº de checagens |
|---|---|---|---|---|---|---|---|---|---|---|
| base-c1 | 24 | 1.40 | 9.78 | 0.59 | -0.01 | 4757 | 1.18 | 3.02 | 43.9 | 0.99 |

### Chamadas ao modelo mais lentas

| Execução | Tarefa | Chamada | Duração (s) | Tokens entrada | Tokens saída (raciocínio) | Tokens de saída por segundo |
|---|---|---|---|---|---|---|
| base-c1 | t1 | 1ª | 17.8 | 661 | 201 (148) | 11 |
| base-c1 | a2 | 2ª | 10.8 | 2944 | 1316 (1151) | 122 |
| base-c1 | t1 | 2ª | 9.8 | 3285 | 662 (517) | 68 |
| base-c1 | c1 | 1ª | 5.0 | 656 | 171 (119) | 34 |
| base-c1 | m2 | 1ª | 4.0 | 655 | 440 (397) | 110 |
| base-c1 | m2 | 5ª | 3.7 | 5682 | 170 (123) | 46 |
| base-c1 | a1 | 2ª | 2.9 | 1280 | 228 (68) | 80 |
| base-c1 | e1 | 2ª | 2.5 | 1884 | 344 (72) | 135 |

Velocidade mediana de todas as chamadas: 88 tokens de saída por segundo.

## 5. Conferência da medição

O span raiz usa o relógio do sistema; `server_ms` (CSV) usa um relógio monotônico, que não pula.
Diferença grande entre os dois indica salto no relógio, e aí a duração dos spans daquela tarefa não é confiável.

Tarefas com diferença acima de 100 ms: 3 de 10.
- base-c1/t1: span 28247 ms × monotônico 27657 ms (`2684b4dc546f0306dbc445c04730c8c3`)
- base-c1/c1: span 6232 ms × monotônico 5640 ms (`47ee7f84a441e62784f9fdb97920b5f1`)
- base-c1/a2: span 12850 ms × monotônico 12251 ms (`b613ec7d7d454eee7b7a5f9967521752`)
