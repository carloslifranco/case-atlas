# Melhoria medida: checagens de permissão em lote (AUTHZ_MODE)

Fonte: `results/<run>.csv` (gerado pelo search-load: tempo no cliente e um resumo da resposta) e
o trace de cada busca no Tempo (tempo de cada etapa no servidor, modo, pedidos ao OpenFGA).
Mesmas 14 buscas (`load/searches.json`, as que o modelo pediu no base-c1), na mesma ordem,
10 passadas por execução, depois de 1 passada de aquecimento que não é gravada. Só muda
`AUTHZ_MODE` da search-api. Ordem das execuções: sequential c1, batch c1, batch c5,
sequential c5 (A-B-B-A: uma deriva lenta da máquina afetaria os dois modos por igual).
Percentis pelo posto mais próximo. Durações pelo relógio monotônico (`elapsed_ms`).

## 1. Resumo por execução

| Execução | Modo (no trace) | Concorrência | Buscas | Erros | Cliente p50 (ms) | p90 | p99 | máx | Vazão (buscas/s) | Autorização no servidor p50 (ms) | p90 | Pedidos ao OpenFGA por busca | Pedido ao OpenFGA p50 (ms) | p95 | Spans por busca |
|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|
| authz-seq-c1 | sequential | 1 | 140 | 0 | 1136 | 2106 | 3678 | 4199 | 0.9 | 1131 | 2096 | 339.8 | 2.81 | 6.07 | 344 |
| authz-batch-c1 | batch | 1 | 140 | 0 | 132 | 336 | 797 | 946 | 6.2 | 126 | 303 | 7.4 | 15.88 | 45.61 | 11 |
| authz-batch-c5 | batch | 5 | 140 | 0 | 449 | 1144 | 2373 | 2442 | 8.8 | 433 | 1107 | 7.4 | 61.88 | 168.11 | 11 |
| authz-seq-c5 | sequential | 5 | 140 | 0 | 1294 | 3031 | 5042 | 5241 | 3.3 | 1289 | 2976 | 339.8 | 3.32 | 8.40 | 344 |

Vazão: buscas ÷ (fim da última − início da primeira), pelo relógio do sistema, que na VM do
Docker anda cerca de 2% devagar; a comparação entre execuções não é afetada.

## 2. Antes × depois, por nível de carga

| Concorrência | Medida | Antes (sequential) | Depois (batch) | Mudança |
|---|---|---|---|---|
| 1 | Cliente p50 (ms) | 1136 | 132 | 8.6× mais rápido |
| 1 | Cliente p90 (ms) | 2106 | 336 | 6.3× mais rápido |
| 1 | Cliente p99 (ms) | 3678 | 797 | 4.6× mais rápido |
| 1 | Vazão (buscas/s) | 0.9 | 6.2 | 7.2× |
| 5 | Cliente p50 (ms) | 1294 | 449 | 2.9× mais rápido |
| 5 | Cliente p90 (ms) | 3031 | 1144 | 2.6× mais rápido |
| 5 | Cliente p99 (ms) | 5042 | 2373 | 2.1× mais rápido |
| 5 | Vazão (buscas/s) | 3.3 | 8.8 | 2.6× |

## 3. Cada busca (p50 do tempo no cliente, ms)

| Busca | Checagens | authz-seq-c1 | authz-batch-c1 | authz-batch-c5 | authz-seq-c5 |
|---|---|---|---|---|---|
| e2 | 5 | 23 | 18 | 47 | 33 |
| e1 | 22 | 66 | 15 | 66 | 82 |
| c2 | 58 | 217 | 32 | 118 | 204 |
| r1 | 84 | 245 | 38 | 118 | 313 |
| m1-2 | 234 | 854 | 94 | 335 | 895 |
| c1 | 255 | 727 | 94 | 316 | 1022 |
| m1-1 | 255 | 822 | 105 | 343 | 988 |
| a2 | 382 | 1178 | 156 | 569 | 1506 |
| m2-4 | 382 | 1165 | 132 | 540 | 1360 |
| t1 | 460 | 1358 | 191 | 674 | 1815 |
| m2-2 | 487 | 1395 | 164 | 796 | 1944 |
| m2-3 | 527 | 1684 | 176 | 820 | 2069 |
| m2-1 | 606 | 1951 | 256 | 956 | 2298 |
| a1 | 1000 | 3072 | 371 | 1382 | 3925 |

## 4. Conferências

- Mesmas respostas: as 14 buscas devolveram exatamente o mesmo resultado (total_visible e ids, na ordem) nas 560 execuções, nos dois modos. A melhoria mudou o tempo, não a resposta.
- Modo de cada execução conferido no trace (atributo `authz.mode` do span `authz.filter`).
- Traces: 560 de 560 encontrados no Tempo; 0 com spans de checagem faltando.

