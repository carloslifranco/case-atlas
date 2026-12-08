# Piores casos e falhas

Cada caso abaixo vem de um trace salvo em `results/traces/<trace_id>.json`; o mesmo id abre o
trace no Grafana (Explore → Tempo). Números medidos nos spans; o que é hipótese está marcado.

Execuções (10 tarefas cada): `base-c1` (03/12), `base-c5` (04/12), `after-c5` (04/12, com a
melhoria), `base2-c1` e `base2-c5` (08/12, mesmo dia e na tomada; são as da tabela por nível de
carga). Ao todo, 50 tarefas: 49 deram certo e 1 falhou. Mais 2 falhas vistas durante o
desenvolvimento.

Para comparar os casos:
- As chamadas ao modelo que deram certo levaram 1,7 s na mediana e 7,4 s no p90. A mais lenta,
  sem contar esperas por 429, levou 18,6 s.
- A velocidade foi de 11 a 135 tokens de saída por segundo, com mediana de 75.
- A tarefa mediana custou US$ 0,0002 (preço estimado da versão paga do modelo).

## Resumo

| # | Caso | Tipo | Causa | Onde aparece na telemetria |
|---|---|---|---|---|
| 1 | Provedor travou a resposta | Falha | Externa | span `chat` com status 200 e 120.006 ms, sem tokens |
| 2 | Limite de uso do provedor (429) | Falha / lento | Externa + carga | spans `llm.retry_wait`, de 2 a 51 s |
| 3 | Pergunta que a ferramenta não resolve numa busca | Lento e caro | Ferramenta + modelo | de 1 a 6 buscas para a mesma pergunta |
| 4 | Provedor lento | Lento | Externa | 11 tokens/s numa chamada, contra a mediana de 75 |
| 5 | Muito raciocínio | Lento | Ferramenta + modelo | 1.151 de 1.316 tokens de saída são de raciocínio |
| 6 | Busca sem filtro | Lento | Nosso sistema (corrigido) | 1.000 checagens no `authz.filter` |
| 7 | Resultado grande demais | Caro | Escolha do modelo | `search.limit=50` e 17,8 KB devolvidos, para uma contagem |
| 8 | Histórico que cresce | Caro | Desenho do agente | tokens de entrada por chamada: 655 → 7.239 |

## Falhas

### 1. O provedor travou a resposta por 120 s (`base-c5/a2`)
Trace `5f05b4447ac7702611c7a48a1f5e520e`, pergunta "Quais são os maiores negócios em negociação?".
- A 1ª chamada levou 2,2 s e a busca, 1,5 s. A 2ª chamada recebeu **status 200 logo**, mas o
  corpo não chegou. Ela parou no nosso limite de 120 s (span de 120.006 ms). Tarefa: 123,7 s.
- Não foi o tamanho da entrada: em outra tarefa, uma chamada com 6.204 tokens de entrada levou
  0,6 s. O travamento custou 6,5 vezes a chamada mais lenta que deu certo (18,6 s).
- **A telemetria classificava errado:** o erro aparecia como `bad_response`. O timeout ao ler o
  corpo agora vira `timeout` (`src/bin/agent.rs`). Sem essa correção, um alerta de timeout não
  veria esse caso.
- O que fazer: limite de 30 a 45 s com uma nova tentativa, porque 120 s é muito acima de
  qualquer chamada saudável. Com streaming, dá para detectar o travamento pelo tempo até o
  primeiro token.

### 2. Limite de uso do provedor: 429
**Sob carga** (`base2-c5/m2`, trace `bdb046a7a877db710d9278136c8b4e96`):
- A 2ª chamada recebeu 429. O cabeçalho mandou esperar **50,8 s** (span `llm.retry_wait`), até a
  virada do minuto, e a nova tentativa deu certo.
- A tarefa respondeu, mas levou **79 s**. Nessa execução, a espera por 429 foi **38% do tempo
  total**.
- Causa: o limite gratuito é de 20 chamadas por minuto. A execução com 5 tarefas ao mesmo tempo
  veio logo depois da com 1 tarefa, somando 48 chamadas em uns 6 minutos.
- Em 04/12, a execução com 5 tarefas rodou sozinha e não recebeu nenhum 429. **O limite depende
  do ritmo total de chamadas, não só da concorrência.**

**No desenvolvimento** (modelo `gemma-4-31b-it:free`, trace `7b4e588896b9cb03c660357a957bda57`):
- 4 tentativas, todas com 429, e esperas de 2, 4 e 8 s. Falhou com `rate_limited` depois de
  15,5 s.
- O limite era do provedor de origem (Google AI Studio), não da nossa conta. Foi por isso que
  trocamos de modelo.

O que fazer: limitar o ritmo de chamadas no próprio agente (fila com até 20 por minuto), em vez
de descobrir o limite pelo 429. Ter um modelo reserva. Com créditos, o limite sobe.

## Lentos e caros

### 3. "Quantos negócios abertos temos?": a ferramenta não resolve numa busca só (`m2`)
"Aberto" são 4 etapas, e a busca aceita uma etapa por vez. **A mesma pergunta teve 4 estratégias
em 6 execuções:**

| Execução | Estratégia | Buscas | Chamadas ao modelo | Tokens de entrada | Tempo | Custo |
|---|---|---|---|---|---|---|
| Desenvolvimento | todos, depois etapa por etapa | 6 | 6 | 9.617 | falhou (`max_turns`) | US$ 0,0008 |
| `base2-c1` | todos, depois as 4 etapas abertas | 5 | 6 | 24.938 | 43,3 s | US$ 0,0017 |
| `base-c1` | soma das 4 etapas abertas | 4 | 5 | 16.538 | 12,7 s | US$ 0,0011 |
| `base-c5` | total menos ganhos e perdidos | 3 | 4 | 6.082 | 16,5 s | US$ 0,0005 |
| `base2-c5` | total menos ganhos e perdidos | 3 | 4 | 11.444 | 78,9 s (com 429) | US$ 0,0008 |
| `after-c5` | só o total, sem filtro de etapa | 1 | 2 | 2.607 | 7,6 s | US$ 0,0003 |

- Traces: `56aa1fa04f9fff302bce341f32247566` (falha), `ac3eec3d4384aeedd029865ced4a49fb`
  (`base2-c1`) e `d2c129075774e3c263e28cddbdefdad2` (`base-c1`).
- Foi a tarefa mais cara em 4 das 5 execuções e ficou entre as 3 mais lentas em todas. As 2
  tarefas respondidas acima de 30 s foram dela.
- Com temperatura 0, eu esperava a mesma estratégia; o provedor não garante isso entre execuções.
- Hipótese que a telemetria não confirma: no `after-c5`, o total sem filtro de etapa inclui
  ganhos e perdidos, então a resposta provavelmente está errada. Não dá para conferir, porque por
  decisão de privacidade o texto da resposta não é guardado.
- O que fazer: deixar o filtro `stage` aceitar uma lista, ou criar um filtro aberto/fechado. Uma
  busca resolveria.

### 4. Provedor lento: mesma chamada, de 2 a 18 s (`t1`)
Traces `2684b4dc546f0306dbc445c04730c8c3` (`base-c1`) e `4738551e05714d056fffc18a8ed1c302` (`after-c5`).
- `t1` ficou entre as 3 tarefas mais lentas nas 5 execuções (de 11 a 28 s).
- Duas causas, separadas pelos tokens por segundo:
  - **Lentidão do provedor.** A 1ª chamada, com os mesmos 661 tokens de entrada e uns 150 a 200
    de saída, levou 17,8 s no `base-c1` (11 tokens/s) e 2,2 s no `after-c5` (60 tokens/s).
  - **Trabalho real.** A 2ª chamada recebe 20 registros com notas (8 KB, uns 3.200 tokens) e
    escreve um resumo de 500 a 660 tokens.
- Não depende de nós. Daí a métrica de tokens por segundo: ela separa "o provedor está lento" de
  "a tarefa gera muito".

### 5. Muito raciocínio: "os maiores negócios" (`a2`)
Traces `b613ec7d7d454eee7b7a5f9967521752` (`base-c1`) e `7169cf8e8467fb17b1de30fa5643681a` (`after-c5`).
- A 2ª chamada gerou 1.316 tokens, **1.151 deles de raciocínio (87%)**, a 122 tokens/s, uma
  velocidade normal: levou 10,8 s porque gerou muito, não porque o provedor estava lento.
- Hipótese: a busca ordena por data, então o modelo recebe os 20 negócios mais recentes e
  precisa ordenar por valor sozinho. Pior: há 102 negócios visíveis e ele vê só 20, então a
  resposta pode deixar de fora os maiores de verdade. A telemetria mostra 20 devolvidos de 102
  visíveis (`tool.records`, `tool.total_visible`).
- O que fazer: um parâmetro de ordenação por valor na ferramenta.

### 6. Busca sem filtro: 1.000 checagens (`a1`), o caso que a melhoria corrigiu
Trace `f194e765119530a9b94c9a6da4cbd7c2` (`base-c5`).
- Sem filtro, o banco devolve 1.000 candidatos e cada um vira uma chamada ao OpenFGA: **4,1 s
  de autorização numa tarefa de 8,2 s**. O banco levou 0,06 s.
- Sob carga, piora: no `base2-c5/m2`, uma busca com só 255 checagens levou 8,7 s de autorização,
  porque disputava o OpenFGA com as outras 4 tarefas.
- Com as checagens em lote (`after-c5/a1`, trace `403e8ee87d91016b76e3cf996c592451`): autorização
  de 0,7 s e tarefa de 5,7 s. Medição completa em `results/improvement.md`.

### 7. Resultado grande demais para uma contagem (`c1`)
Traces `47ee7f84a441e62784f9fdb97920b5f1` (`base-c1`) e `dc56244eecc09d688884de053b210888`
(`base-c5`). Mesma pergunta, mesmo usuário: "Quantos negócios ganhos nós temos?".

| Execução | `limit` pedido pelo modelo | Bytes devolvidos | Tokens de entrada na 2ª chamada | Custo |
|---|---|---|---|---|
| `base-c1` | 50 | 17.824 | 6.204 | US$ 0,000445 |
| `base-c5` | padrão (10) | 3.551 | 1.844 | US$ 0,000172 |

- **2,6 vezes o custo para a mesma resposta.** A contagem vem de `total_visible`; os registros
  nem são necessários.
- 77% do custo vem dos tokens de entrada, e o resultado da busca é a maior parte deles.
- O que fazer: devolver só os campos necessários (as notas são o grosso dos bytes), limitar o
  tamanho do resultado ou ter um modo que só conta.

### 8. O histórico inteiro é reenviado a cada volta (`base2-c1/m2`)
Trace `ac3eec3d4384aeedd029865ced4a49fb`.
- Tokens de entrada por chamada: **655 → 2.232 → 3.679 → 5.006 → 6.127 → 7.239**, somando
  24.938. Cada volta reenvia tudo o que veio antes, inclusive os resultados de busca.
- Foi a tarefa mais cara das 50: US$ 0,0017, ou 8,3 vezes a mediana. O custo cresce mais rápido
  que o número de voltas: com N voltas, a última reenvia N resultados.
- O que fazer: as mesmas medidas dos casos 3 e 7 (menos voltas e resultados menores) e, com
  mais tempo, resumir resultados antigos antes de reenviar.

## O que os casos dizem sobre os 4 suspeitos do início

| Suspeito | Veredito |
|---|---|
| Checagem de permissão um registro por vez | Confirmado: até 50% do tempo de uma tarefa, e dobra com 5 ao mesmo tempo (caso 6). Corrigido com lotes. |
| Tokens que crescem | Confirmado: até 8,3 vezes o custo da mediana (casos 7 e 8). |
| Número de voltas | Confirmado, e varia para a mesma pergunta: de 1 a 6 buscas (caso 3). |
| Limite de uso (429) | Confirmado sob carga: uma espera de 51 s, 38% do tempo da execução (caso 2). Depende do ritmo total de chamadas. |
| **Novo:** provedor lento ou travado | É a maior fonte de cauda: de 11 a 135 tokens/s e um travamento de 120 s (casos 1 e 4). |
