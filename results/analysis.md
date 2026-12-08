# Análise das execuções de carga

Fontes: `results/<run>.csv` (gerado pelo loadgen: tempo no cliente, categoria, resultado) e os
spans de cada trace no Tempo, salvos em `results/traces/<trace_id>.json`. Cada etapa é a soma
da duração dos spans dela (ex.: Autorização = soma dos spans `authz.filter` da tarefa).
Duração de cada span: atributo `elapsed_ms` (relógio monotônico) quando existe; senão, fim − início do span.
Percentis pelo posto mais próximo. Com poucas tarefas por execução, p90 é quase o máximo.

## 1. Resumo por execução

| Execução | Concorrência | Autorização | Tarefas | OK | Falhas | Cliente p50 (s) | Cliente p90 (s) | Cliente máx (s) | Chamadas ao modelo | Buscas | Checagens | Tokens entrada | Tokens saída (raciocínio) | Custo estimado (US$) |
|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|
| base2-c1 | 1 | sequential | 10 | 10 | 0 | 6.9 | 20.7 | 43.3 | 25 | 15 | 5757 | 48709 | 4736 (2946) | 0.003680 |
| base2-c5 | 5 | sequential | 10 | 10 | 0 | 5.1 | 11.1 | 79.0 | 23 | 13 | 4244 | 35620 | 4036 (2355) | 0.002783 |
| base-c1 | 1 | sequential | 10 | 10 | 0 | 4.2 | 12.7 | 27.7 | 24 | 14 | 4757 | 44632 | 5034 (3349) | 0.003483 |
| base-c5 | 5 | sequential | 10 | 9 | 1 | 4.7 | 16.5 | 123.7 | 23 | 13 | 4244 | 27942 | 3742 (2358) | 0.002275 |
| after-c5 | 5 | batch | 10 | 10 | 0 | 3.9 | 16.6 | 21.5 | 21 | 11 | 3755 | 26355 | 4415 (2975) | 0.002288 |

## 2. Tempo por etapa e por nível de carga

Média por tarefa, percentis e participação no tempo total (soma da etapa ÷ soma das durações das tarefas).

**base2-c1** (concorrência 1, 10 tarefas com trace)

| Etapa | Média (s) | p50 (s) | p90 (s) | Máx (s) | % do tempo |
|---|---|---|---|---|---|
| Modelo (chamadas ao LLM) | 9.78 | 6.35 | 19.65 | 31.35 | 84% |
| Espera por limite de uso (429) | 0.00 | 0.00 | 0.00 | 0.00 | 0% |
| Autorização (checagens no OpenFGA) | 1.76 | 0.56 | 2.34 | 11.69 | 15% |
| Banco (consulta no Postgres) | 0.04 | 0.01 | 0.07 | 0.18 | 0% |
| Resto da busca (rede, JSON) | 0.01 | 0.00 | 0.02 | 0.04 | 0% |
| Resto do agente | 0.00 | 0.00 | 0.00 | 0.00 | 0% |
| **Tarefa inteira** | 11.59 | 6.92 | 20.71 | 43.26 | 100% |

**base2-c5** (concorrência 5, 10 tarefas com trace)

| Etapa | Média (s) | p50 (s) | p90 (s) | Máx (s) | % do tempo |
|---|---|---|---|---|---|
| Modelo (chamadas ao LLM) | 5.45 | 4.92 | 9.32 | 12.56 | 41% |
| Espera por limite de uso (429) | 5.08 | 0.00 | 0.00 | 50.79 | 38% |
| Autorização (checagens no OpenFGA) | 2.64 | 1.25 | 4.15 | 14.50 | 20% |
| Banco (consulta no Postgres) | 0.13 | 0.03 | 0.13 | 0.73 | 1% |
| Resto da busca (rede, JSON) | 0.05 | 0.00 | 0.08 | 0.32 | 0% |
| Resto do agente | 0.00 | 0.00 | 0.01 | 0.03 | 0% |
| **Tarefa inteira** | 13.35 | 5.03 | 11.08 | 78.93 | 100% |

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

**base-c5** (concorrência 5, 10 tarefas com trace)

| Etapa | Média (s) | p50 (s) | p90 (s) | Máx (s) | % do tempo |
|---|---|---|---|---|---|
| Modelo (chamadas ao LLM) | 17.33 | 4.06 | 13.75 | 122.25 | 91% |
| Espera por limite de uso (429) | 0.00 | 0.00 | 0.00 | 0.00 | 0% |
| Autorização (checagens no OpenFGA) | 1.54 | 1.23 | 4.07 | 4.07 | 8% |
| Banco (consulta no Postgres) | 0.06 | 0.01 | 0.18 | 0.23 | 0% |
| Resto da busca (rede, JSON) | 0.02 | 0.00 | 0.06 | 0.06 | 0% |
| Resto do agente | 0.00 | 0.00 | 0.00 | 0.00 | 0% |
| **Tarefa inteira** | 18.94 | 4.65 | 16.47 | 123.72 | 100% |

**after-c5** (concorrência 5, 10 tarefas com trace)

| Etapa | Média (s) | p50 (s) | p90 (s) | Máx (s) | % do tempo |
|---|---|---|---|---|---|
| Modelo (chamadas ao LLM) | 6.67 | 3.60 | 16.48 | 20.54 | 94% |
| Espera por limite de uso (429) | 0.00 | 0.00 | 0.00 | 0.00 | 0% |
| Autorização (checagens no OpenFGA) | 0.39 | 0.20 | 0.77 | 1.07 | 5% |
| Banco (consulta no Postgres) | 0.05 | 0.01 | 0.08 | 0.27 | 1% |
| Resto da busca (rede, JSON) | 0.02 | 0.00 | 0.04 | 0.10 | 0% |
| Resto do agente | 0.00 | 0.00 | 0.01 | 0.01 | 0% |
| **Tarefa inteira** | 7.13 | 3.85 | 16.63 | 21.40 | 100% |

## 3. Cada tarefa (da mais lenta para a mais rápida)

| Execução | Tarefa | Categoria | Resultado | Total (s) | Modelo (s) | Autorização (s) | Banco (s) | Espera 429 (s) | Chamadas | Buscas | Checagens (% negadas) | Tokens entrada (maior chamada) | Tokens saída (raciocínio) | trace_id |
|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|
| base-c5 | a2 | ampla | failed (bad_response) | 123.7 | 122.3 | 1.5 | 0.01 | 0.0 | 2 | 1 | 382 (73%) | 658 (658) | 226 (173) | `5f05b4447ac7702611c7a48a1f5e520e` |
| base2-c5 | m2 | varias_buscas | ok | 78.9 | 12.6 | 14.5 | 0.73 | 50.8 | 4 | 3 | 1489 (72%) | 11444 (4838) | 948 (792) | `bdb046a7a877db710d9278136c8b4e96` |
| base2-c1 | m2 | varias_buscas | ok | 43.3 | 31.4 | 11.7 | 0.18 | 0.0 | 6 | 5 | 3002 (72%) | 24938 (7239) | 1315 (1068) | `ac3eec3d4384aeedd029865ced4a49fb` |
| base-c1 | t1 | texto | ok | 28.2 | 27.5 | 0.7 | 0.02 | 0.0 | 2 | 1 | 460 (73%) | 3946 (3285) | 863 (665) | `2684b4dc546f0306dbc445c04730c8c3` |
| after-c5 | t1 | texto | ok | 21.4 | 20.5 | 0.8 | 0.08 | 0.0 | 2 | 1 | 460 (73%) | 3879 (3218) | 722 (469) | `4738551e05714d056fffc18a8ed1c302` |
| base2-c1 | t1 | texto | ok | 20.7 | 19.7 | 1.0 | 0.03 | 0.0 | 2 | 1 | 460 (73%) | 3927 (3266) | 578 (380) | `5e61055e9029f4ac9bf43b4d653271e6` |
| after-c5 | a2 | ampla | ok | 16.6 | 16.5 | 0.1 | 0.00 | 0.0 | 2 | 1 | 382 (73%) | 3634 (2976) | 1291 (1064) | `7169cf8e8467fb17b1de30fa5643681a` |
| base-c5 | m2 | varias_buscas | ok | 16.5 | 12.4 | 4.1 | 0.02 | 0.0 | 4 | 3 | 1489 (72%) | 6082 (2054) | 1122 (944) | `d642d04e09c146ba81604b68f4c9aa48` |
| base-c5 | t1 | texto | ok | 15.7 | 13.7 | 1.9 | 0.03 | 0.0 | 2 | 1 | 460 (73%) | 3892 (3231) | 660 (430) | `b882ae944b345c0e9cc064e9726eb6b3` |
| base-c1 | a2 | ampla | ok | 12.8 | 12.4 | 0.4 | 0.00 | 0.0 | 2 | 1 | 382 (73%) | 3602 (2944) | 1515 (1297) | `b613ec7d7d454eee7b7a5f9967521752` |
| base-c1 | m2 | varias_buscas | ok | 12.7 | 10.1 | 2.5 | 0.01 | 0.0 | 5 | 4 | 2002 (73%) | 16538 (5682) | 789 (574) | `d2c129075774e3c263e28cddbdefdad2` |
| base2-c1 | a2 | ampla | ok | 12.6 | 12.1 | 0.6 | 0.00 | 0.0 | 2 | 1 | 382 (73%) | 3627 (2969) | 856 (670) | `bb596c8db49fe81b2b0c531cfd80add8` |
| base2-c5 | t1 | texto | ok | 11.1 | 9.3 | 1.7 | 0.03 | 0.0 | 2 | 1 | 460 (73%) | 3941 (3280) | 803 (532) | `f0d68e24a5f5380ef308aee572576bda` |
| base2-c5 | a1 | ampla | ok | 10.2 | 6.0 | 4.1 | 0.03 | 0.0 | 2 | 1 | 1000 (71%) | 2392 (1734) | 374 (148) | `76876b7a4998a8e3a4b1367e65cc8519` |
| base2-c1 | r1 | outra_regiao | ok | 8.7 | 8.6 | 0.1 | 0.00 | 0.0 | 2 | 1 | 84 (87%) | 2412 (1756) | 263 (103) | `b1438dacb245142266662592944ba520` |
| base2-c5 | m1 | varias_buscas | ok | 8.4 | 6.1 | 2.2 | 0.09 | 0.0 | 3 | 2 | 489 (69%) | 2755 (1171) | 299 (159) | `a2a6a3c76de3b16d23226d2be6b7d8aa` |
| base-c5 | a1 | ampla | ok | 8.2 | 4.1 | 4.1 | 0.06 | 0.0 | 2 | 1 | 1000 (71%) | 1966 (1308) | 353 (159) | `f194e765119530a9b94c9a6da4cbd7c2` |
| base2-c5 | a2 | ampla | ok | 8.1 | 6.8 | 1.3 | 0.01 | 0.0 | 2 | 1 | 382 (73%) | 2557 (1899) | 545 (271) | `00ec89bccd9b061805cca5b1f611a4e7` |
| base2-c1 | c1 | contagem | ok | 7.6 | 6.9 | 0.6 | 0.07 | 0.0 | 2 | 1 | 255 (76%) | 2491 (1835) | 131 (72) | `8ce057ebaa22259e429711bed3cdd309` |
| after-c5 | m2 | varias_buscas | ok | 7.6 | 7.2 | 0.3 | 0.03 | 0.0 | 2 | 1 | 1000 (71%) | 2607 (1952) | 684 (639) | `0ae06b6e3cb9c79170790a2ec5bd380a` |
| base2-c1 | e1 | estreita | ok | 6.9 | 6.3 | 0.5 | 0.07 | 0.0 | 2 | 1 | 22 (9%) | 2543 (1884) | 532 (188) | `bbb7f1924aeac798762ae83cfa3a4d1f` |
| base-c1 | c1 | contagem | ok | 6.2 | 5.6 | 0.6 | 0.01 | 0.0 | 2 | 1 | 255 (76%) | 6860 (6204) | 211 (146) | `47ee7f84a441e62784f9fdb97920b5f1` |
| base2-c1 | a1 | ampla | ok | 6.2 | 3.8 | 2.3 | 0.02 | 0.0 | 2 | 1 | 1000 (71%) | 1926 (1268) | 390 (129) | `bca80668063642164b44966e36722e40` |
| after-c5 | a1 | ampla | ok | 5.7 | 4.8 | 0.7 | 0.27 | 0.0 | 2 | 1 | 1000 (71%) | 1970 (1312) | 414 (194) | `403e8ee87d91016b76e3cf996c592451` |
| base-c1 | a1 | ampla | ok | 5.4 | 3.9 | 1.5 | 0.01 | 0.0 | 2 | 1 | 1000 (71%) | 1938 (1280) | 335 (146) | `62c07bdae9f4ab38e93e1ac78841d692` |
| base2-c1 | m1 | varias_buscas | ok | 5.4 | 4.8 | 0.6 | 0.01 | 0.0 | 3 | 2 | 489 (69%) | 2739 (1148) | 338 (193) | `e9cbc9c374e05b130da6f4c23b00a404` |
| base2-c5 | e1 | estreita | ok | 5.0 | 4.9 | 0.1 | 0.01 | 0.0 | 2 | 1 | 22 (9%) | 3589 (2930) | 354 (132) | `7ae2ebe7db57e90ce90be2a0e15423f3` |
| base-c5 | m1 | varias_buscas | ok | 4.8 | 3.6 | 1.2 | 0.01 | 0.0 | 3 | 2 | 489 (69%) | 2725 (1141) | 302 (162) | `cd04d3e34ff0d2f9b4850e73d182470b` |
| after-c5 | e1 | estreita | ok | 4.7 | 4.4 | 0.2 | 0.01 | 0.0 | 2 | 1 | 22 (9%) | 2544 (1885) | 337 (136) | `6b9b8b334820f2f4ea584e47f06adfc3` |
| base-c5 | e1 | estreita | ok | 4.7 | 4.4 | 0.2 | 0.01 | 0.0 | 2 | 1 | 22 (9%) | 3591 (2932) | 378 (144) | `fe2b91fa9e0932f606fde2878b939d31` |
| base-c5 | e2 | estreita | ok | 4.3 | 4.3 | 0.0 | 0.01 | 0.0 | 2 | 1 | 5 (40%) | 1739 (1080) | 210 (97) | `87ecf299865e20db900a16823cd3291f` |
| base-c5 | c1 | contagem | ok | 4.3 | 2.5 | 1.5 | 0.23 | 0.0 | 2 | 1 | 255 (76%) | 2500 (1844) | 139 (81) | `dc56244eecc09d688884de053b210888` |
| base-c1 | e1 | estreita | ok | 4.2 | 4.0 | 0.1 | 0.04 | 0.0 | 2 | 1 | 22 (9%) | 2543 (1884) | 462 (137) | `d137ef1563fa2621ca9f7d9f5ce2828d` |
| base-c5 | r1 | outra_regiao | ok | 4.1 | 3.0 | 0.9 | 0.18 | 0.0 | 2 | 1 | 84 (87%) | 2416 (1760) | 241 (115) | `4f8cf1034b3d9fcbdf85c2104530e323` |
| base-c1 | m1 | varias_buscas | ok | 4.0 | 3.1 | 0.9 | 0.01 | 0.0 | 3 | 2 | 489 (69%) | 2690 (1123) | 281 (142) | `d5106f96034a06cfc991eb93a8831539` |
| after-c5 | r1 | outra_regiao | ok | 3.9 | 3.4 | 0.4 | 0.02 | 0.0 | 2 | 1 | 84 (87%) | 2421 (1765) | 217 (95) | `816ab6981a5fefd6f20c2bd60352a9df` |
| after-c5 | m1 | varias_buscas | ok | 3.8 | 3.6 | 0.2 | 0.01 | 0.0 | 3 | 2 | 489 (69%) | 2693 (1125) | 280 (141) | `fa379e00628564a0cc9dd3b0df9c0a58` |
| base2-c5 | r1 | outra_regiao | ok | 3.7 | 3.0 | 0.6 | 0.10 | 0.0 | 2 | 1 | 84 (87%) | 2328 (1672) | 258 (107) | `9097fa89a3bda53ba604a8dea5b963b1` |
| base2-c5 | c1 | contagem | ok | 3.7 | 2.2 | 1.4 | 0.11 | 0.0 | 2 | 1 | 255 (76%) | 2494 (1838) | 134 (75) | `a4c50d4ac8e97362dc66965ed13d1ced` |
| after-c5 | c1 | contagem | ok | 3.6 | 2.3 | 1.1 | 0.08 | 0.0 | 2 | 1 | 255 (76%) | 2500 (1844) | 139 (85) | `c81954ae41408b59a44881710e37fb1d` |
| base-c5 | c2 | contagem | ok | 3.3 | 3.1 | 0.2 | 0.01 | 0.0 | 2 | 1 | 58 (7%) | 2373 (1718) | 111 (53) | `eaef97577271a519e343d97a958a8251` |
| base-c1 | r1 | outra_regiao | ok | 2.8 | 2.5 | 0.3 | 0.01 | 0.0 | 2 | 1 | 84 (87%) | 2404 (1748) | 253 (93) | `f3af4626b5cc0dc1c03aee37a3269f85` |
| base-c1 | e2 | estreita | ok | 2.6 | 2.6 | 0.0 | 0.01 | 0.0 | 2 | 1 | 5 (40%) | 1738 (1079) | 214 (96) | `9d2b5a6d7baed6495992eafd2b773fb4` |
| after-c5 | e2 | estreita | ok | 2.3 | 2.3 | 0.0 | 0.01 | 0.0 | 2 | 1 | 5 (40%) | 1733 (1074) | 204 (80) | `b21495cb5c4f39f85691b0e07517744c` |
| base2-c1 | e2 | estreita | ok | 2.2 | 2.2 | 0.0 | 0.01 | 0.0 | 2 | 1 | 5 (40%) | 1733 (1074) | 206 (74) | `ce3e1f293e90affe56535c8955cb6f5e` |
| base2-c5 | e2 | estreita | ok | 2.2 | 2.1 | 0.0 | 0.13 | 0.0 | 2 | 1 | 5 (40%) | 1747 (1088) | 210 (86) | `2a3528486213c1b66435603ad46a358f` |
| base2-c5 | c2 | contagem | ok | 2.2 | 1.7 | 0.5 | 0.01 | 0.0 | 2 | 1 | 58 (7%) | 2373 (1718) | 111 (53) | `7e685c5c7a3a8c97c6109ee1170e4088` |
| base2-c1 | c2 | contagem | ok | 2.2 | 2.0 | 0.2 | 0.01 | 0.0 | 2 | 1 | 58 (7%) | 2373 (1718) | 127 (69) | `c5ea832ccab843cee53b0fc0457d1624` |
| after-c5 | c2 | contagem | ok | 1.7 | 1.7 | 0.0 | 0.00 | 0.0 | 2 | 1 | 58 (7%) | 2374 (1719) | 127 (72) | `0dcc1a9ca8a893f80e694d654fbc77e7` |
| base-c1 | c2 | contagem | ok | 1.4 | 1.3 | 0.2 | 0.00 | 0.0 | 2 | 1 | 58 (7%) | 2373 (1718) | 111 (53) | `e5df4d7250c100103770846363f542f9` |

## 4. O que explica o tempo de cada etapa

| Execução | Chamadas ao modelo | Duração p50 (s) | p90 (s) | Correlação duração × tokens de saída | × tokens de entrada | Checagens | Autorização ÷ checagens (ms) | Pedidos ao OpenFGA | Pedido p50 (ms) | p95 (ms) | máx (ms) | Correlação autorização × nº de checagens |
|---|---|---|---|---|---|---|---|---|---|---|---|---|
| base2-c1 | 25 | 1.78 | 9.60 | 0.72 | 0.01 | 5757 | 3.06 | 5757 | 2.49 | 5.80 | 360.2 | 0.98 |
| base2-c5 | 23 | 1.81 | 5.18 | 0.25 | 0.18 | 4244 | 6.22 | 4244 | 3.37 | 11.72 | 931.0 | 0.92 |
| base-c1 | 24 | 1.40 | 9.78 | 0.59 | -0.01 | 4757 | 1.52 | 4757 | 1.18 | 3.02 | 43.9 | 0.99 |
| base-c5 | 22 | 1.72 | 3.51 | 0.88 | 0.23 | 4244 | 3.64 | 4244 | 2.88 | 7.23 | 200.6 | 0.95 |
| after-c5 | 21 | 1.81 | 4.94 | 0.86 | 0.79 | 3755 | 1.03 | 81 | 21.36 | 210.96 | 352.7 | 0.34 |

Autorização ÷ checagens: tempo total da etapa dividido pelo número de registros checados; vale para
os dois modos. Um pedido ao OpenFGA é uma checagem (sequential) ou um lote de até 50 (batch).

### Chamadas ao modelo mais lentas

| Execução | Tarefa | Chamada | Duração (s) | Tokens entrada | Tokens saída (raciocínio) | Tokens de saída por segundo |
|---|---|---|---|---|---|---|
| base2-c5 | m2 | 2ª | 54.6 | 2262 | 251 (210) | 5 |
| base2-c1 | m2 | 1ª | 18.6 | 655 | 462 (432) | 25 |
| after-c5 | t1 | 2ª | 18.3 | 3218 | 588 (388) | 32 |
| base-c1 | t1 | 1ª | 17.8 | 661 | 201 (148) | 11 |
| base2-c1 | t1 | 2ª | 16.9 | 3266 | 396 (251) | 23 |
| after-c5 | a2 | 2ª | 14.2 | 2976 | 1060 (886) | 75 |
| base-c1 | a2 | 2ª | 10.8 | 2944 | 1316 (1151) | 122 |
| base-c5 | t1 | 2ª | 10.2 | 3231 | 513 (336) | 50 |

Velocidade mediana de todas as chamadas: 75 tokens de saída por segundo.

## 5. Conferência da medição

O início e o fim de cada span vêm do relógio do sistema, que pode pular. Desde que os spans passaram
a gravar `elapsed_ms` (duração pelo relógio monotônico), a análise usa esse valor. Execuções
anteriores usam a duração do span e são conferidas pelo tempo monotônico do agente (`server_ms` no CSV).

- Com `elapsed_ms` (40 tarefas): 9 spans em que o relógio do sistema divergiu mais de 100 ms (maior divergência: 605 ms). Esses saltos não afetam os números acima.
- Sem `elapsed_ms` (10 tarefas): 3 com diferença acima de 100 ms entre o span raiz e o tempo monotônico. Nelas, alguma etapa está inflada por um salto do relógio:
  - base-c1/t1: span 28247 ms × monotônico 27657 ms (+590 ms) `2684b4dc546f0306dbc445c04730c8c3`
  - base-c1/c1: span 6232 ms × monotônico 5640 ms (+592 ms) `47ee7f84a441e62784f9fdb97920b5f1`
  - base-c1/a2: span 12850 ms × monotônico 12251 ms (+599 ms) `b613ec7d7d454eee7b7a5f9967521752`
