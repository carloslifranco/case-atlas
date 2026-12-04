# Piores casos e falhas

Cada caso abaixo vem de um trace salvo em `results/traces/<trace_id>.json`; o mesmo id abre o
trace no Grafana (Explore → Tempo). Números medidos nos spans; o que é hipótese está marcado.
Execuções: `base-c1` (1 tarefa por vez), `base-c5` (5 ao mesmo tempo), `after-c5` (5 ao mesmo
tempo, com a melhoria). Ao todo, 30 tarefas de carga, com 67 chamadas ao modelo que deram certo
e 1 falha, mais 2 falhas vistas durante o desenvolvimento.

Para comparar os casos: as chamadas que deram certo levaram 1,6 s na mediana (p90 de 8,1 s,
máximo de 18,3 s). A velocidade foi de 11 a 135 tokens de saída por segundo (mediana de 80). A
tarefa mediana custou US$ 0,0002 (preço estimado da versão paga do modelo).

## Resumo

| # | Caso | Tipo | Causa | Onde aparece na telemetria |
|---|---|---|---|---|
| 1 | Provedor travou a resposta | Falha | Externa | span `chat` com status 200 e 120.006 ms, sem tokens |
| 2 | Limite de uso do provedor | Falha | Externa | 3 spans `llm.retry_wait`, depois `error.type=rate_limited` |
| 3 | Limite de voltas | Falha | Ferramenta + modelo | 6 spans `chat` e 6 `execute_tool`, `error.type=max_turns` |
| 4 | Provedor lento | Lento | Externa | 11 tokens/s numa chamada, contra a mediana de 80 |
| 5 | Muito raciocínio | Lento | Ferramenta + modelo | 1.151 de 1.316 tokens de saída são de raciocínio |
| 6 | Busca sem filtro | Lento | Nosso sistema (corrigido) | 1.000 checagens no `authz.filter`, 4,1 s |
| 7 | Resultado grande demais | Caro | Escolha do modelo | `search.limit=50` e 17,8 KB devolvidos, para uma contagem |
| 8 | Histórico que cresce | Caro | Desenho do agente | tokens de entrada por chamada: 655 → 5.682 |

## Falhas

### 1. O provedor travou a resposta por 120 s (`base-c5/a2`)
Trace `5f05b4447ac7702611c7a48a1f5e520e`, pergunta "Quais são os maiores negócios em negociação?".
- A 1ª chamada levou 2,2 s e a busca, 1,5 s. A 2ª chamada recebeu **status 200 logo**, mas o
  corpo não chegou. Ela parou no nosso limite de 120 s (span de 120.006 ms). Tarefa: 123,7 s.
- Não foi o tamanho da entrada: em outra tarefa, uma chamada com 6.204 tokens de entrada levou
  0,6 s. O travamento custou 6,5 vezes a chamada mais lenta que deu certo (18,3 s).
- **A telemetria classificava errado:** o erro aparecia como `bad_response`. O timeout ao ler o
  corpo agora vira `timeout` (`src/bin/agent.rs`). Sem essa correção, um alerta de timeout não
  veria esse caso.
- O que fazer: limite de 30 a 45 s com uma nova tentativa, porque 120 s é muito acima de
  qualquer chamada saudável. Com streaming, dá para detectar o travamento pelo tempo até o
  primeiro token.

### 2. Limite de uso do provedor (desenvolvimento, modelo `gemma-4-31b-it:free`)
Trace `7b4e588896b9cb03c660357a957bda57`.
- 4 tentativas, todas com 429. Esperas de 2, 4 e 8 s (spans `llm.retry_wait`); falhou com
  `rate_limited` depois de 15,5 s. O limite era do provedor de origem (Google AI Studio), não da
  nossa conta. Foi por isso que trocamos de modelo.
- Com o modelo atual, **nenhum 429 nas 30 tarefas de carga**, nem com 5 ao mesmo tempo. Dos 4 suspeitos
  do início, este foi o único que não apareceu sob carga.
- O que fazer: um modelo reserva quando um provedor recusa; o plano pago tem limites maiores.

### 3. Limite de voltas: a ferramenta não sabe filtrar "abertos" (desenvolvimento)
Trace `56aa1fa04f9fff302bce341f32247566`, pergunta "Quantos negócios abertos temos?".
- O modelo buscou todos os negócios e depois uma etapa por vez. Foram 6 buscas e **3.257
  checagens**. Na 6ª chamada ainda pedia outra busca, e a tarefa parou no limite de 6 voltas.
  Tokens de entrada por chamada: 655, 1.218, 1.600, 1.856, 2.041, 2.247.
- Causa: "aberto" são 4 etapas, e a ferramenta aceita uma etapa só por vez.
- **A mesma pergunta teve 4 estratégias nas 4 vezes em que rodou:**

  | Execução | Estratégia | Buscas | Chamadas ao modelo | Tokens |
  |---|---|---|---|---|
  | Desenvolvimento | todos os negócios, depois etapa por etapa | 6 | 6 | 9.617 de entrada (falhou) |
  | `base-c1` | soma das 4 etapas abertas | 4 | 5 | 17.327 no total |
  | `base-c5` | total menos ganhos e perdidos | 3 | 4 | 7.204 no total |
  | `after-c5` | só o total, sem filtro de etapa | 1 | 2 | 3.291 no total |

  Com temperatura 0, eu esperava a mesma estratégia; o provedor não garante isso entre execuções.
- Hipótese que a telemetria não confirma: no `after-c5`, o total sem filtro de etapa inclui
  ganhos e perdidos, então a resposta provavelmente está errada. Não dá para conferir, porque por
  decisão de privacidade o texto da resposta não é guardado.
- O que fazer: deixar o filtro `stage` aceitar uma lista, ou criar um filtro aberto/fechado. Uma
  busca resolveria; menos voltas, tokens e checagens.

## Lentos

### 4. Provedor lento: mesma chamada, de 2 a 18 s (`t1`, nas 3 execuções)
Traces `2684b4dc546f0306dbc445c04730c8c3` (`base-c1`), `b882ae944b345c0e9cc064e9726eb6b3`
(`base-c5`) e `4738551e05714d056fffc18a8ed1c302` (`after-c5`).
- `t1` ficou entre as 3 tarefas mais lentas nas 3 execuções (28,2 s, 15,7 s e 21,4 s).
- Duas causas, separadas pelos tokens por segundo:
  - **Lentidão do provedor.** A 1ª chamada, com os mesmos 661 tokens de entrada e uns 150 a 200
    de saída, levou 17,8 s no `base-c1` (11 tokens/s) e 2,2 s no `after-c5` (60 tokens/s).
  - **Trabalho real.** A 2ª chamada recebe 20 registros com notas (8 KB, uns 3.200 tokens) e
    escreve um resumo de 500 a 660 tokens.
- Não depende de nós. Daí a métrica de tokens por segundo: ela separa "o provedor está lento" de
  "a tarefa gera muito".

### 5. Muito raciocínio: "os maiores negócios" (`a2`)
Traces `b613ec7d7d454eee7b7a5f9967521752` (`base-c1`) e `7169cf8e8467fb17b1de30fa5643681a`
(`after-c5`).
- A 2ª chamada gerou 1.316 tokens, **1.151 deles de raciocínio (87%)**, a 122 tokens/s, uma
  velocidade normal: levou 10,8 s porque gerou muito, não porque o provedor estava lento.
- Hipótese: a busca ordena por data, então o modelo recebe os 20 negócios mais recentes e
  precisa ordenar por valor sozinho. Pior: há 102 negócios visíveis e ele vê só 20, então a
  resposta pode deixar de fora os maiores de verdade. A telemetria mostra 20 devolvidos de 102
  visíveis (`tool.records`, `tool.total_visible`).
- O que fazer: um parâmetro de ordenação por valor na ferramenta.

### 6. Busca sem filtro: 1.000 checagens (`base-c5/a1`), o caso que a melhoria corrigiu
Trace `f194e765119530a9b94c9a6da4cbd7c2`.
- Sem filtro, o banco devolve 1.000 candidatos e cada um vira uma chamada ao OpenFGA: **4,1 s
  de autorização numa tarefa de 8,2 s**. O banco levou 0,06 s.
- Com as checagens em lote (`after-c5/a1`, trace `403e8ee87d91016b76e3cf996c592451`):
  autorização de 0,7 s e tarefa de 5,7 s. Medição completa em `results/improvement.md`.

## Caros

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

### 8. O histórico inteiro é reenviado a cada volta (`base-c1/m2`)
Trace `d2c129075774e3c263e28cddbdefdad2`.
- Tokens de entrada por chamada: **655 → 2.185 → 3.447 → 4.569 → 5.682**, somando 16.538. Cada
  volta reenvia tudo o que veio antes, inclusive os resultados de busca.
- Foi a tarefa mais cara do `base-c1`: US$ 0,00112, ou 5,2 vezes a mediana. O custo cresce mais
  rápido que o número de voltas: com N voltas, a última reenvia N resultados.
- O que fazer: as mesmas medidas dos casos 3 e 7 (menos voltas e resultados menores) e, com
  mais tempo, resumir resultados antigos antes de reenviar.

## O que os casos dizem sobre os 4 suspeitos do início

| Suspeito | Veredito |
|---|---|
| Checagem de permissão um registro por vez | Confirmado: até 50% do tempo de uma tarefa (caso 6). Corrigido com lotes. |
| Tokens que crescem | Confirmado: até 5,2 vezes o custo da mediana (casos 7 e 8). |
| Número de voltas | Confirmado, e varia para a mesma pergunta: de 1 a 6 buscas (caso 3). |
| Limite de uso (429) e fila | Só com outro modelo, no desenvolvimento (caso 2). Não apareceu sob carga. |
| **Novo:** provedor lento ou travado | É a maior fonte de cauda: de 11 a 135 tokens/s e um travamento de 120 s (casos 1 e 4). |
