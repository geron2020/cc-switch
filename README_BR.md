# CC Switch — versão personalizada (feat/codex-turn-compactor)

Fork pessoal baseado em [farion1231/cc-switch](https://github.com/farion1231/cc-switch) v4.0.66, com compactação automática de conversas do Codex embutida no proxy local (127.0.0.1:15721). Funcionalidades, documentação e downloads originais ficam no repositório upstream.

## O que esta branch muda

- **Compactação automática do Codex (padrão: 85 turnos)**: quando o Codex passa pelo roteamento local do CC Switch, a cada N requisições a parte mais antiga da conversa é condensada em um resumo (dispara por padrão no 85º turno, mantendo os 25 turnos mais recentes). Também suporta o modo "passagem leve para nova sessão" e a restauração por snapshot `previous_response_id`. A configuração é lida e gravada em `~/.xingchi-compactor/config.json` e passa a valer na hora, sem reiniciar.
- **Compactação automática de imagens inline**: imagens inline acima de ~950 KB são comprimidas em etapas via `sips` do macOS até ficarem abaixo do limite.
- **Rotação do identificador de sessão para a Xingchi**: ao condensar o prefixo do histórico, os identificadores de sessão (cabeçalhos da requisição e `client_metadata`) também são rotacionados, evitando o 400 do upstream por "retrocesso de histórico / alteração da janela deslizante do prefixo".
- **Novas entradas na interface**: página própria "Compactação automática" como primeiro item no fim da barra lateral da janela principal (acima do MCP) e uma nova aba "Compactação" ao lado de "Uso" no painel da barra de menus. Ambas mostram três números de estatística e permitem ativar atualização em tempo real a cada 2 segundos.
- **Atualização interna desativada**: o aviso "Nova versão encontrada" permanece, mas não há atualização com um clique, download automático nem sugestão de instalação.

## Prévia da interface

Página "Compactação automática" no topo da barra lateral da janela principal:

![compactor page](docs/images/fork/compactor-page.png)

Aba "Compactação" no painel da barra de menus:

<img src="docs/images/fork/tray-compactor-tab.png" alt="tray compactor tab" width="320">

## Build

```bash
cd src
CARGO_PROFILE_RELEASE_STRIP=none CARGO_BUILD_JOBS=3 pnpm tauri build --bundles app
```

O resultado fica em `src-tauri/target/release/bundle/macos/CC Switch.app` (o erro de chave privada ausente na assinatura do updater pode ser ignorado).

## Original

Projeto original do CC Switch: [farion1231/cc-switch](https://github.com/farion1231/cc-switch). O README original está no repositório upstream (`README.md` / `README_BR.md` etc.).
