# Segurança — modelo de ameaças e controles

Princípio: **defense-in-depth, local-first, nada silencioso.**

## Superfícies

| Superfície | Risco | Controle atual |
|---|---|---|
| WebView (UI) | XSS via saída de modelo → acesso a comandos | CSP restrita (`script-src 'self'`, sem eval). O Markdown é renderizado por `react-markdown` sem HTML bruto. Links e imagens de saída de modelo **não** são navegáveis nem buscados |
| Comandos IPC | Entrada maliciosa | Toda entrada é validada em Rust (tamanho de mensagem, referência de modelo, caminho de exportação, URL HTTPS) |
| Permissões Tauri | Frontend com poder demais | Capabilities: só `core:default` + `dialog:allow-save`. Sem shell, sem fs, sem opener no frontend |
| Abertura de URLs | Abrir URL arbitrária | Só o backend abre URLs, e apenas as páginas oficiais de download fixas em cada adapter |
| Processos | Execução arbitrária | Só `ollama serve` é iniciado, sem argumentos vindos da UI. Os probes de hardware são fixos (`nvidia-smi`, `powershell` com script embutido, `system_profiler`) |
| Rede | Exfiltração | Sem telemetria. Conexões: Ollama local, `registry.ollama.ai` (manifestos) e a URL de catálogo, se configurada (somente HTTPS) |
| Downloads de modelos | Arquivo adulterado / disco cheio | HTTPS via Ollama, verificação sha256 pelo runtime, checagem de espaço antes de iniciar, origem registrada no audit log |
| Exportação | Path traversal | O caminho precisa ser absoluto, sem `..` e com a extensão do formato, e é escolhido no diálogo nativo |
| Banco local | Vazamento de segredos | Nenhum segredo no SQLite. Segredos futuros vão para o keychain do SO |
| Agentes (Fase 3) | Ações destrutivas pedidas pelo LLM | `PermissionsEngine` (abaixo) |

## PermissionsEngine

Ele já está implementado e testado em `crates/permissions`, mas ainda não é usado pela UI,
porque não há ferramentas agentic na Fase 1.

- Níveis de risco: `READ_ONLY < SAFE_ACTION < WRITE < DESTRUCTIVE < PRIVILEGED`.
- Escopos de concessão: `Once`, `Conversation`, `Always`.
- `DESTRUCTIVE` e `PRIVILEGED` **pedem confirmação todas as vezes**. Uma concessão de
  conversa para esses níveis vira uma concessão única, presa ao alvo específico.
- `Always` só é permitido até o nível `WRITE`; pedir `Always` para deleção retorna erro.
- `payments` e `system.privileged` ficam bloqueados por padrão.
- Um pedido do LLM nunca é, sozinho, motivo para permitir algo: a decisão é sempre
  `Allow | Ask | Deny` e vem das concessões do usuário.

Cenário E (deleção de arquivo exige confirmação) é coberto por
`delete_always_requires_confirmation`.

## Audit log

A tabela `audit_log` registra download de modelo, remoção de modelo e exclusão de conversa.
Na Fase 3, toda ação agentic será registrada com a decisão tomada.

## Sidecars / runtimes

O BURO não embute o Ollama. Ele usa a instalação oficial do usuário, sem privilégios
elevados. A instalação é **guiada** (abre a página oficial), não silenciosa: instalar
software de sistema exige ação explícita do usuário.

## Pendências de segurança conhecidas

- Atualizador assinado (Tauri updater + chaves de assinatura) — Fase 5.
- Assinatura de código dos instaladores (Authenticode / Apple notarization) — Fase 5.
- Proteções contra prompt injection em ferramentas e navegador — chegam com essas ferramentas (Fase 3).
- Integração com o keychain do SO — entra junto com o primeiro segredo (conectores, Fase 4).

## Fase 2 — novos controles

| Superfície | Controle |
|---|---|
| Binários nativos (sd-cli, whisper-cli) | Release fixado, sha256 verificado antes de extrair, extração sem path traversal, executados sem janela, sem argumentos vindos da UI além do prompt/arquivo |
| Pesos de modelos (Hugging Face) | Tamanho e sha256 fixados no catálogo; arquivo parcial apagado se o hash não bater |
| Anexos | Copiados para a pasta do BURO; limite de 50 MB por arquivo e 10 por envio; nome sanitizado; o frontend só envia ids |
| Abrir/salvar arquivos | Abrir só por id de asset registrado; salvar só em caminho absoluto escolhido no diálogo; executáveis recusados |
| Internet | Desligada por padrão; somente hosts públicos (bloqueia localhost/rede privada); limite de tamanho; resultados injetados como dados não confiáveis com instrução explícita para ignorar comandos; cada pesquisa vai para o audit log |
| Microfone | Gravação só enquanto o botão está ativo; áudio processado localmente e apagado após a transcrição; uso registrado no audit log |
