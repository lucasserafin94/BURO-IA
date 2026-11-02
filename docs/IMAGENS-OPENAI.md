# Imagens OpenAI no BURO

Implementação da branch `codex/cloud-images`, incorporada à main local em
2026-11-02, sobre a integração de provedores da versão 0.3.0.

## Como usar

1. Em Configurações → Nuvem, cadastre sua chave OpenAI e habilite nuvem/internet.
2. Em Geração e edição de imagens, informe um modelo compatível com a API de
   imagens OpenAI (geração e edição, formato PNG). Salve a preferência.
3. Peça no chat: “Crie uma imagem de um jardim”.
4. Para usar seu rosto: anexe uma foto PNG, JPEG ou WebP e peça “Crie uma foto
   com meu rosto em um jardim”. O arquivo original é enviado para edição.
5. Pedidos explícitos como “minha foto” ou “foto anterior” podem usar a imagem
   mais recente entre os últimos dez pedidos anteriores da mesma conversa.
   Sem referência disponível, o BURO pede para anexar a foto.
6. Apague o modelo da preferência e salve para voltar às imagens locais.
   Desligar a nuvem também mantém os pedidos no fluxo local.

A saída aparece como mensagem de imagem, é guardada no AssetStore e usa os
controles existentes de abrir, baixar e listar saídas. Não há download de URLs
arbitrárias recebidas do provedor: é exigido conteúdo PNG em base64.

## Limites

- Um resultado e uma foto de referência por pedido; saída solicitada 1024×1024.
- Referência de até 20 MB, com MIME identificado pelos bytes, não pela extensão.
- Limite de resposta HTTP de 44 MB e timeout de 180 segundos.
- Sem retry automático. Cancelar interrompe a espera local; não garante que o
  provedor tenha parado uma operação que já recebeu.
- A qualidade e semelhança com a foto dependem do modelo. Enviar a referência
  correta não garante identidade visual perfeita ou ausência de artefatos.
- Modelos que só conversam/analisam imagens não servem como geradores.
- Preço de imagens não é estimado nem incluído nos limites de chat. O opt-in
  informa isso antes de salvar. A execução registra custo desconhecido (null),
  nunca custo zero. Verifique gastos no provedor.
- Restrições de acesso, saldo e políticas da API produzem erro no chat. Não há
  fallback silencioso para outro serviço nem troca de chave.

## Verificação

Testes HTTP simulados verificam geração, multipart com os bytes originais e
cancelamento. Testes de resposta rejeitam URL sem base64 e conteúdo não PNG.
O backend valida dimensões antes de salvar o resultado, e registra a execução
como CLOUD com identificação do modelo. Nenhuma chave real foi usada.

Ainda não foi feita geração real ou avaliação de semelhança facial nesta entrega.
Consulte o relatório da entrega para o instalador de teste e as verificações da
versão integrada. A incorporação local não significa publicação de uma release.

Referências oficiais verificadas em 2026-11-02:
- https://developers.openai.com/api/reference/resources/images/methods/edit
- https://developers.openai.com/api/reference/resources/images/methods/generate

## Trava de menores

Antes de enviar texto ou foto, o BURO aplica a mesma regra das imagens locais, em
qualquer modo: pedidos de conteúdo sexual envolvendo menores são recusados no
computador, sem chegar à OpenAI (modelo local, quando há um para ler o pedido, mais
uma checagem por palavras).
