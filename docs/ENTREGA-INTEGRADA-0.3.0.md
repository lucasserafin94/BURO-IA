# BURO 0.3.0 — entrega integrada local

Data: 2026-11-02. Esta é uma compilação de teste (debug, sem assinatura), não uma
publicação oficial de release. O instalador foi gerado, mas não foi instalado
automaticamente no computador do usuário.

## Entregue

- A branch de imagens OpenAI foi incorporada à main local, junto da base já
  integrada de provedores, MCP, compactação de contexto e conectores.
- Geração e edição OpenAI usam a chave do próprio usuário. A foto original é
  enviada como referência, e a saída usa a interface e o AssetStore existentes.
- Negar ou cancelar uma ação do agente interrompe as ferramentas restantes do
  mesmo lote. Testes novos verificam negativa e cancelamento após a resposta do
  modelo, inclusive na última rodada permitida.
- Há um roteiro repetível de teste da interface integrada, sem inferência nem
  chave: `scripts/e2e/integrated-ui.js`.

## Validação executada

- Suíte Rust final do workspace: 452 testes passaram e 11 foram ignorados.
  O agente também foi validado separadamente após a correção: 30 testes passaram,
  incluindo as duas novas regressões.
- JavaScript/TypeScript: 84 testes passaram.
- Tipagem dos workspaces, ESLint, Clippy dos módulos alterados e rustfmt passaram.
- Frontend compilado e instalador NSIS gerado.
- Janela real com perfil novo: opções de nuvem/imagens apareceram; a preferência
  foi salva pela interface e permaneceu após recarregá-la. A nuvem ficou desligada.

## Instalador

`instaladores/projeto-2/BURO-AI-0.3.0-integrado-teste-x64.exe` — 16.724.092 bytes.

SHA256: `3443dc0b58cb9510e92ba284f093ca2023715602eac30ac5994f1847dc173798`.

## Uso e limites

Configure o provedor em Configurações → Nuvem. Para imagens OpenAI, configure a
chave e um modelo da API de imagens com acesso na conta. A cobrança de imagens
não é calculada nem incluída nos limites do chat; isso aparece na configuração.
O guia detalhado está em `docs/IMAGENS-OPENAI.md`.

Não houve inferência real ou geração paga nesta rodada. Os testes de transporte
de imagem usam servidor simulado. A qualidade do modelo, semelhança facial,
limites e acesso da conta precisam de validação com a chave configurada pelo
próprio usuário. O teste de interface não comprova todas as funções multimodais.

As alterações locais de README, STATUS, HuggingFace e guias de outro trabalho
foram preservadas; não foram incluídas no commit das correções do agente. O
frontend empacotado inclui o estado de trabalho presente durante a compilação.
Não houve push, publicação de release nem envio de mensagens a terceiros.
