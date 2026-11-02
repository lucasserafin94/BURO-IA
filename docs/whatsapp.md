# Conector WhatsApp

Estado: código pronto (2026-11-01), validação com número real pendente. Código em
`apps/desktop/src-tauri/src/whatsapp.rs`; tela em Configurações → Conexões.

## O que é

O BURO entra no WhatsApp da pessoa como um **aparelho conectado** (o protocolo multi-device
que o WhatsApp Web usa). A pessoa escaneia um QR em WhatsApp → Aparelhos conectados e conversa
com o BURO pela conversa **"Mensagem para você"** (self-chat). Tudo roda no PC: o WhatsApp só
transporta as mensagens.

**É um método não oficial.** O WhatsApp não autoriza clientes de terceiros e pode restringir ou
banir a conta. A tela avisa isso e sugere um número dedicado ao BURO.

### Por que não a API oficial

A WhatsApp Business Cloud API exige conta empresarial, um webhook público recebendo conexões da
Meta (o BURO não abre portas) e, desde 15/01/2026, os termos da Meta proíbem assistentes de IA de
uso geral nela. Não é o caminho principal e não foi implementada.

## A escolha da implementação

| Opção | Prós | Contras |
|---|---|---|
| Sidecar Node + Baileys (o que o OpenClaw usa) | Biblioteca mais popular | Exige Node no usuário ou um executável empacotado de 60–90 MB; mais um processo, mais um binário para hospedar e fixar por sha256; `npm` com centenas de dependências transitivas |
| Sidecar Go + whatsmeow | Muito madura (base do mautrix-whatsapp), binário estático de ~20 MB | Precisa de toolchain Go no build e de um lugar para hospedar o binário fixado (as releases do BURO ainda não existem no GitHub); IPC extra entre processos |
| **Rust: `whatsapp-rust` 0.7 (escolhida)** | Compila dentro do BURO: **nada para baixar, nenhum processo extra, nenhum runtime**; MIT; tokio, como o resto do app; inspirada em whatsmeow e Baileys; ~1000 estrelas, ~2000 commits, releases frequentes (0.4 → 0.7 em 2026), ~87 mil downloads recentes | Projeto mais novo que whatsmeow; Windows "não qualificado" pelo autor (testado aqui); mudança de protocolo do WhatsApp exige atualizar o BURO |

O último contra vale para qualquer opção: um sidecar fixado por sha256 também precisaria de uma
nova versão do BURO para trocar o hash. Como o BURO é local-first e não quer Node obrigatório,
a biblioteca em Rust é a que menos aumenta a superfície (sem download, sem porta, sem processo).

Detalhes da integração:

- `whatsapp-rust = { version = "0.7", default-features = false, features = ["sqlite-storage",
  "tokio-transport", "tokio-runtime", "ureq-client", "tokio-native"] }`. A feature `simd` fica
  desligada (exige Rust nightly).
- O armazenamento SQLite dela (diesel) usa `libsqlite3-sys` 0.37; por isso o workspace passou do
  `rusqlite` 0.32 para o 0.39, que usa a mesma versão. Os dois linkam um único SQLite embutido.
- A biblioteca loga pelo crate `log` com dezenas de alvos próprios (alguns com números de
  telefone). O BURO limita o `log` a `warn` (`lib.rs`); ela não emite `tracing`.

## Regras

- **Desligado por padrão.** Nada conecta antes de a pessoa clicar em Conectar.
- **Sessão**: as chaves do aparelho ficam em `<pasta de dados>/whatsapp/session.db`, nunca no log,
  nas configurações ou no git. "Desconectar e apagar a sessão" remove o aparelho no WhatsApp
  (quando conectado) e apaga a pasta. Se o aparelho for removido pelo celular, o BURO apaga a
  sessão sozinho e desliga o conector.
- **Quem o BURO responde** (escolha da pessoa):
  - *Só comigo* (padrão): só o self-chat, endereçado pelo número ou pelo LID da própria conta;
  - *Comigo e os números da lista*: lista explícita (com tolerância ao 9º dígito de celulares do
    Brasil, que contas antigas não têm no WhatsApp);
  - *Qualquer conversa individual*: para atender clientes, por exemplo.
  - **Grupos, listas de transmissão, status e canais nunca** são respondidos.
- **Sem loop**: toda resposta começa com `[BURO]`; mensagens com esse prefixo e ids enviados pelo
  próprio BURO são ignorados. Mensagens que a pessoa manda a outros contatos são ignoradas.
- **Fila antiga**: mensagens com mais de 10 minutos (acumuladas com o PC desligado) não são
  respondidas. Histórico não é baixado (`skip_history_sync`).
- **Tudo passa pelo `orchestrate`**, como a janela, o celular e o Telegram; a janela do PC mostra a
  conversa ao vivo. Cada chat do WhatsApp vira uma conversa "WhatsApp · Nome".
- **Aprovações do agente** são pedidas no PC ou no app BURO do celular, nunca pelo WhatsApp: a
  mensagem só avisa que há uma autorização esperando. Uma mensagem de WhatsApp é fácil de
  falsificar ou mandar sem querer.
- **Contatos que não são o dono** rodam como *convidados* (`whatsapp::is_guest`): o `orchestrate`
  leva direto para conversa, sem agente, skills, tarefas, memória, mudar configurações, abrir
  programas, internet, guia do app nem a memória de longo prazo do dono no prompt, que ganha uma
  instrução para não revelar nada do dono nem do computador.
- **Auditoria**: `whatsapp.*` no registro, com números mascarados (`…5678`) e sem conteúdo.
- Lembretes criados numa conversa do WhatsApp chegam por lá (se o conector estiver conectado).
- Imagens geradas vão como foto; vídeos (WebM) vão como documento.

## Não feito

- Áudio, fotos e documentos recebidos (o BURO responde que por enquanto entende só texto).
- Pareamento por código de 8 letras (a biblioteca suporta; a tela usa só QR).
- Respostas de convidados não passam por moderação de conteúdo.
