# Linux Soundboard (Myinstants Fork)

Fork não comercial da **v2.4.4** do [germanua/Linux-SoundBoard](https://github.com/germanua/Linux-SoundBoard) (último commit open-source `9a95990`, antes do `main` original ser fechado), com uma aba nativa do **Myinstants** integrada em Rust + GTK4 + PipeWire.

## Novidades deste fork

- **Aba Myinstants nativa** ao lado da **Biblioteca**
- **Prévia segura só no fone (`🎧 Só eu (prévia)`)** antes de soltar na call (desligando, toca no fone + microfone virtual)
- **Busca sem atropelo** com cancelamento lógico via `request_id` atômico e tratamento UTF-8 seguro para acentos e emojis
- **Listas rápidas e paginação**: `Em alta (BR)`, `Global (US)`, `Recentes` e botão **Carregar mais** (`?page=N`)
- **Importação organizada**: escolha a aba de destino da biblioteca e acompanhe quais sons já foram baixados
- **Gestão de cache** de `~/Músicas/Myinstants/` (tamanho, botão abrir pasta e botão limpar)
- **Parser isolado com testes unitários** em `src/app/ui/myinstants_parser.rs`

## Build e instalação (Linux)

```bash
cargo test --lib myinstants_parser
cargo build --release
install -m 755 target/release/linux-soundboard ~/.local/bin/linux-soundboard
```

Dependências de build: `gtk4`, `libadwaita-1`, `libpipewire-0.3`, `gstreamer-1.0`, `glib-2.0`, `curl` (e `gst-play-1.0` ou `ffplay` para a prévia só no fone).

## Licença

Este fork é distribuído sob os mesmos termos da licença original: **[PolyForm Noncommercial License 1.0.0](LICENSE)** (`https://polyformproject.org/licenses/noncommercial/1.0.0`).

> Required Notice: Copyright (c) 2026 germanua

Permitido usar, modificar, fazer fork e distribuir apenas para **fins não comerciais**, mantendo a licença e o aviso acima.
