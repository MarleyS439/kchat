<div align="center">
  <img src="app/kchat/assets/kchat.svg" width="96" height="96" alt="Ícone do KChat" />
  <h1>KChat</h1>
  <p><strong>Converse com quem está por perto via Bluetooth, sem precisar de internet, direto do KDE Plasma</strong></p>
  <p>
    <img src="https://img.shields.io/badge/Desktop-KDE%20Plasma%206-1D99F3.svg" alt="KDE Plasma 6" />
    <img src="https://img.shields.io/badge/N%C3%BAcleo-Rust-B7410E.svg" alt="Núcleo em Rust" />
    <img src="https://img.shields.io/badge/Interface-PySide6-41CD52.svg" alt="Interface em PySide6" />
    <img src="https://img.shields.io/badge/Rede-BitChat%20%2B%20Nostr-8A2BE2.svg" alt="BitChat e Nostr" />
    <a href="LICENSE"><img src="https://img.shields.io/badge/Licen%C3%A7a-Propriet%C3%A1ria%2C%20uso%20gratuito-lightgrey.svg" alt="Licença: proprietária, uso gratuito" /></a>
  </p>
  <p>
    <a href="https://marleys439.github.io/kchat/"><strong>Site</strong></a> ·
    <a href="https://marleys439.github.io/">Mais apps</a> ·
    <a href="#instalar"><strong>Baixar / Instalar</strong></a> ·
    <a href="README.md">English</a>
  </p>
</div>

---

O **KChat** é um aplicativo de chat para o **KDE Plasma 6** que conversa com quem está por perto via **Bluetooth LE**, sem internet, rede móvel ou conta, no canal público `#mesh` ou em conversas privadas criptografadas de ponta a ponta. Ele é compatível com a rede mesh do **BitChat**, então conversa com os apps BitChat para Android e iOS. Pela internet, ele também entra em canais regionais do **Nostr** (geohash), que você escolhe num globo 3D dos relays.

A interface é nativa em Qt e segue o tema do Plasma, tem ícone na bandeja e um modo terminal para sessões SSH ou máquinas sem desktop. Ela está disponível em **inglês** e **português do Brasil** e segue o idioma do sistema.

## Capturas de tela

<p align="center">
  <img src="docs/screenshots/chat.png" width="49%" alt="O canal #mesh com pessoas por perto, uma foto e uma mensagem de voz" />
  <img src="docs/screenshots/channel.png" width="49%" alt="Um canal regional da internet (geohash) com as pessoas ativas" />
  <img src="docs/screenshots/globe.png" width="49%" alt="O globo 3D dos relays, usado para escolher um canal regional" />
  <img src="docs/screenshots/settings-dark.png" width="49%" alt="Configurações de internet com os seus relays, no Breeze Escuro" />
</p>

As capturas mostram a interface em inglês; com o sistema em português, ela aparece em português.

## Recursos

* **Mesh por Bluetooth (`#mesh`).** Chat público com todo mundo ao alcance do Bluetooth, e com quem está mais longe por meio de outros aparelhos BitChat que repassam as mensagens. Funciona sem internet. As pessoas por perto aparecem num painel lateral; clique duas vezes em alguém para abrir uma conversa privada.
* **Conversas privadas.** Pelo Bluetooth, usam uma sessão Noise XX (`Noise_XX_25519_ChaChaPoly_SHA256`); pela internet, mensagens Nostr embrulhadas (NIP-17/NIP-44/NIP-59), nos mesmos formatos dos apps BitChat.
* **Canais regionais da internet.** Canais geohash pelo Nostr: 2 letras são uma região grande, 4 um estado, 5 uma cidade, 6 um bairro. Dá para entrar num canal como visitante ("teleportar"), e as outras pessoas veem que você não está fisicamente lá.
* **Globo dos relays** (`Ctrl+G` ou `/globe`). Um globo 3D com as regiões onde ficam os relays Nostr embutidos. Gire, aproxime, pesquise uma cidade, um país, o endereço de um relay ou um geohash (a busca funciona sem internet) e entre no canal de qualquer região. Dados do mapa: [Natural Earth](https://www.naturalearthdata.com).
* **Fotos, mensagens de voz e arquivos por Bluetooth.** Anexe um arquivo, arraste-o para a janela ou cole uma imagem com `Ctrl+V` (até 2 MB). As fotos são reduzidas para 512 px, como faz o app BitChat, e por isso são enviadas bem mais rápido. As mensagens de voz são gravadas em M4A/AAC (até 40 s), o formato do BitChat. Os arquivos recebidos aparecem no chat (foto em miniatura, voz com botão de play) e ficam em `~/Downloads/KChat`; você escolhe se o KChat pergunta antes, salva sempre ou não recebe arquivos. Mídia só vai por Bluetooth, nunca pela internet.
* **Seus relays.** Adicione até 20 relays Nostr em *Configurações → Internet*. Eles são usados em qualquer região, além dos que o KChat escolhe perto do canal, e a lista mostra se cada um está conectado.
* **Tor.** *Automático* usa o Tor quando ele está rodando em `127.0.0.1:9050/9150`; *Sempre via Tor* nunca se conecta à internet sem ele.
* **Integração com o Plasma.** Segue o tema Breeze (claro e escuro), mostra o estado do Bluetooth com um botão *Ligar Bluetooth*, notifica mensagens privadas e menções, tem ícone opcional na bandeja (simbólico ou colorido) e a opção *Iniciar com o sistema*.
* **Modo terminal.** `kchat --no-ui` abre o mesmo chat no terminal, inclusive o globo desenhado em caracteres Braille. Sem tela gráfica (por exemplo, via SSH), o `kchat` abre nele sozinho.
* **Resiliente.** A interface roda o núcleo em Rust como processo filho: se o núcleo parar, ele é reiniciado e as mensagens na tela continuam lá; se a interface fechar, o núcleo percebe e desliga o Bluetooth.

### Compatibilidade com os apps BitChat

Os apps BitChat de celular mostram **fotos e áudios**; outros arquivos só aparecem entre KChats. Os apps BitChat aceitam até cerca de 112 KB em conversas privadas e 1 MB no `#mesh`; entre dois KChats, funciona até 2 MB de qualquer tipo. A transferência por Bluetooth chega a uns 20 KB/s no melhor caso (uma foto reduzida leva cerca de um segundo; 2 MB, cerca de um minuto e meio). O protocolo BitChat não reenvia partes perdidas: se uma parte do arquivo se perder, o KChat avisa que o arquivo ficou incompleto para você pedir o reenvio.

## Instalar

Uma linha, sem `sudo`, em `~/.local`:

```bash
curl -fsSL https://raw.githubusercontent.com/MarleyS439/kchat/main/install.sh | bash
```

O instalador mostra o que vai fazer e pergunta antes de continuar. Ele baixa o código-fonte para uma pasta temporária (ou usa a cópia do repositório de onde você o rodou), compila o núcleo em Rust e instala o aplicativo, o lançador `kchat`, o atalho no menu, os ícones, os metadados AppStream e as traduções. Ele nunca roda `sudo`: se faltar algum pacote do sistema, mostra o comando exato para a sua distribuição e para.

Opções (num pipe, coloque-as depois de `bash -s --`):

| Opção | O que faz |
| --- | --- |
| `--dry-run` | Mostra o que seria feito, sem mudar nada |
| `--yes`, `-y` | Não pede confirmação |
| `--uninstall` | Remove o KChat (mantém sua identidade, configurações e arquivos recebidos) |
| `--prefix PASTA` | Instala em `PASTA` em vez de `~/.local` |

```bash
curl -fsSL https://raw.githubusercontent.com/MarleyS439/kchat/main/install.sh | bash -s -- --dry-run
```

A partir de um clone do repositório:

```bash
git clone https://github.com/MarleyS439/kchat.git && cd kchat
./install.sh
```

### Requisitos

O KDE Plasma 6 é recomendado (o KChat é um aplicativo Qt 6 e também roda em outros desktops). Para compilar, é preciso **Rust 1.89 ou mais novo**, um compilador C, o `pkg-config` e os arquivos de desenvolvimento do D-Bus; para rodar, **Python 3 com PySide6**, o **BlueZ** com o serviço `bluetooth` ativo e, opcionalmente, o Qt Multimedia (mensagens de voz) e o `notify-send`.

| Distribuição | Comando |
| --- | --- |
| Arch Linux, CachyOS, EndeavourOS, Manjaro | `sudo pacman -S --needed rust base-devel dbus pyside6 qt6-multimedia bluez bluez-utils libnotify git` |
| Debian, Ubuntu | `sudo apt install cargo rustc build-essential pkg-config libdbus-1-dev python3-pyside6.qtwidgets python3-pyside6.qtnetwork python3-pyside6.qtdbus python3-pyside6.qtmultimedia bluez libnotify-bin git` |
| Fedora | `sudo dnf install cargo rust gcc pkgconf-pkg-config dbus-devel python3-pyside6 qt6-qtmultimedia bluez libnotify git` |
| openSUSE | `sudo zypper install cargo rust gcc pkgconf-pkg-config dbus-1-devel python3-pyside6 qt6-multimedia bluez libnotify-tools git` |

Se a sua distribuição traz um Rust mais antigo (comum no Debian e nas versões LTS do Ubuntu), instale um atual com o [rustup](https://rustup.rs). Ative o Bluetooth com `sudo systemctl enable --now bluetooth`.

### Atualizar e desinstalar

Para atualizar, rode o mesmo comando de novo; um KChat aberto continua funcionando até ser reiniciado. Para desinstalar:

```bash
curl -fsSL https://raw.githubusercontent.com/MarleyS439/kchat/main/install.sh | bash -s -- --uninstall
```

A desinstalação mantém seus dados. Para apagá-los também, remova `~/.local/share/kchat` (identidade e configurações), `~/.config/KChat` (configurações da janela), `~/.local/state/kchat` (registros) e, se quiser, `~/Downloads/KChat`.

## Uso

```bash
kchat                 # interface gráfica (ou abra o KChat pelo menu do Plasma)
kchat --no-ui         # modo terminal
kchat --no-ui 6g      # modo terminal, já no canal #6g
kchat --probe         # diagnóstico: relays da internet e dispositivos Bluetooth
kchat --help
```

* **Canal** (`Ctrl+J`) entra num canal geohash ou volta ao `#mesh`; **Conversa** (`Ctrl+N`) abre uma conversa privada pelo apelido, pelo id Bluetooth ou por um `npub` do Nostr; **Globo** (`Ctrl+G`) abre o globo dos relays.
* `Ctrl+PgUp`/`Ctrl+PgDown` trocam de sala, `Ctrl+P` mostra o painel de pessoas, `Ctrl+L` limpa a sala, `F1` lista os comandos.
* Mensagens que começam com `/` são comandos, tanto na janela quanto no terminal: `/mesh`, `/net [geohash]`, `/j <geohash>`, `/tp <geohash>` (teleportar), `/nick <nome>`, `/dm <destino> <mensagem>`, `/chat <destino>`, `/close`, `/npub`, `/who`, `/relays`, `/relay add|remove <endereço>`, `/globe [busca]`, `/blescan`, `/tor [auto|on|off]`, `/pow <bits>`, `/fav <npub>`, `/block <id>`, `/unblock <id>`, `/files [auto|ask|off]`, `/accept`, `/reject`, `/clear` e, no terminal, `/send <arquivo>` e `/quit`.
* No globo do terminal: `/` pesquisa, `Tab` passa pelas regiões, `Enter` entra, as setas giram, `+`/`-` aproximam, `2` a `7` mudam o tamanho do canal, `T` teleporta, `Q` fecha.

Só um KChat roda por vez (janela **ou** terminal), porque os dois usariam o mesmo adaptador Bluetooth.

## Privacidade e segurança

* **Sem conta e sem servidor próprio.** Sua identidade é uma chave aleatória criada na primeira execução e guardada em `~/.local/share/kchat` (`seed.hex`, que só você pode ler). Não há telemetria.
* **As mensagens são efêmeras**, como no BitChat: ficam só na memória enquanto o app está aberto e não são gravadas em disco. Os arquivos recebidos só são salvos conforme a opção *Arquivos recebidos*.
* **Canais públicos são públicos.** As mensagens do `#mesh` podem ser lidas por qualquer pessoa ao alcance do Bluetooth, e as dos canais geohash por qualquer pessoa que use os mesmos relays Nostr. Entrar num canal revela que você tem interesse naquela região; para cada canal geohash, o KChat deriva da sua identidade uma chave Nostr diferente, então seus canais não ficam ligados por uma única chave pública.
* **As conversas privadas são criptografadas de ponta a ponta** (Noise pelo Bluetooth, NIP-44/NIP-59 pelo Nostr). Os relays ainda veem que mensagens criptografadas foram trocadas, e quando.
* **Privacidade na rede.** Sem o Tor, os relays Nostr veem o seu endereço IP. Use *Sempre via Tor* para escondê-lo.
* **O diagnóstico fica no seu computador.** O registro do Bluetooth (`~/.local/state/kchat/ble-debug.log`, *Ajuda → Abrir registro do Bluetooth*) guarda tamanhos e tipos de pacote, nunca o conteúdo. A saída de erros do núcleo vai para `~/.local/state/kchat/core-stderr.log`.
* Você pode bloquear pessoas (elas somem do chat), e a prova de trabalho (NIP-13) reduz o spam nos canais da internet.
* Não dependa do KChat em emergências: o rádio e os relays podem perder ou atrasar mensagens.

## Compilar a partir do código-fonte

```bash
cd core && cargo build --release        # o núcleo (kchat-core)
cd ../app && python3 -m kchat.main      # a interface acha o núcleo em core/target/
python3 -m unittest discover tests      # testes da interface (em app/)
cd ../core && cargo test                # testes do núcleo: criptografia, protocolo, globo, traduções
```

A licença permite compilar e instalar o código-fonte oficial, sem alterações, para uso próprio.

Como está organizado:

```
core/    Núcleo em Rust: mesh Bluetooth LE, Noise, Nostr, criptografia, modo terminal.
         `kchat-core --ipc` fala JSON Lines em stdin/stdout com a interface.
app/     Interface em PySide6 (segue o tema do Plasma); inicia e supervisiona o núcleo.
po/      Traduções da interface (gettext); o núcleo tem um catálogo embutido.
data/    Atalho do menu e metadados AppStream.
tools/   Ferramentas de tradução (update_po.py, msgfmt.py) e o script das capturas de tela.
```

**Traduções.** O inglês é o idioma de origem. A interface usa gettext: `tools/update_po.py` extrai os textos para `po/kchat.pot` e atualiza `po/pt_BR.po`, e o instalador os compila com `tools/msgfmt.py` (Python puro, sem ferramentas extras). Os textos do núcleo ficam em `core/src/i18n.rs`. O idioma segue `LANGUAGE`, `LC_ALL`, `LC_MESSAGES` e `LANG`; defina `KCHAT_LANG=en` ou `KCHAT_LANG=pt_BR` para escolher outro. Os testes falham se algum texto ficar sem tradução.

**Capturas de tela.** As imagens em `docs/screenshots/` são geradas com dados de exemplo e uma pasta pessoal temporária, no Breeze Claro e no Breeze Escuro, pelo `tools/screenshots.sh` (nada se conecta ao Bluetooth nem à internet durante a captura).

## Licença

Copyright © 2026 MarleyS439. Todos os direitos reservados.

O KChat é **software proprietário**. Qualquer pessoa ou empresa pode baixar, instalar e usar gratuitamente, em quantos computadores quiser. **Não** é permitido redistribuí-lo (inclusive no AUR, no Flathub ou em lojas de aplicativos), vendê-lo, modificá-lo, criar versões derivadas ou reaproveitar o código em outros projetos sem autorização por escrito. O código-fonte é público apenas para consulta e auditoria de segurança. Os termos completos estão em [LICENSE](LICENSE); para pedir outras autorizações, abra uma issue.

O KChat implementa os protocolos BitChat, Noise e Nostr para fins de interoperabilidade e não é afiliado ao projeto BitChat nem endossado por ele. Componentes de terceiros (Qt, PySide6, BlueZ, crates Rust, dados do Natural Earth) continuam sob suas próprias licenças; veja [THIRD-PARTY-NOTICES.md](THIRD-PARTY-NOTICES.md).
