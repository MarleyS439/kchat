(function () {
  const root = document.documentElement;
  const themeBtn = document.getElementById("themeToggle");
  const themeLabel = document.getElementById("themeLabel");
  const sunIcon = document.getElementById("themeIconSun");
  const moonIcon = document.getElementById("themeIconMoon");
  const langBtn = document.getElementById("langToggle");
  const langLabel = document.getElementById("langLabel");

  const previewImg = document.getElementById("previewImage");
  const lightbox = document.getElementById("lightbox");
  const lightboxImg = document.getElementById("lightboxImg");
  const lightboxClose = document.getElementById("lightboxClose");

  // English comes from the page itself; these are the texts that are not in
  // the markup, plus the Portuguese translation.
  const extra = {
    en: {
      themeLight: "Light",
      themeDark: "Dark",
      btnCopied: "Copied",
      shots: {
        chat: "The #mesh channel with people nearby, a photo and a voice message",
        channel: "A regional internet channel (geohash) with its active people",
        globe: "The 3D relay globe, used to pick a regional channel",
        settings: "Internet settings with Tor, proof of work and your own relays"
      }
    },
    pt: {
      themeLight: "Claro",
      themeDark: "Escuro",
      btnCopied: "Copiado",
      shots: {
        chat: "O canal #mesh com pessoas por perto, uma foto e uma mensagem de voz",
        channel: "Um canal regional da internet (geohash) com as pessoas ativas",
        globe: "O globo 3D dos relays, usado para escolher um canal regional",
        settings: "Configurações de internet com Tor, prova de trabalho e os seus relays"
      }
    }
  };

  const pt = {
    panelBadge: "Linux · KDE Plasma",
    navFeatures: "Recursos",
    navPrivacy: "Privacidade",
    navTerminal: "Terminal",
    navCompat: "Requisitos",
    navInstall: "Instalar",
    navApps: "Mais apps",
    heroKicker: "Chat mesh por Bluetooth · sem precisar de internet · v1.3.0",
    heroTitle: "Converse com quem está por perto via Bluetooth, direto do KDE Plasma",
    heroLead: "O KChat conversa com quem está ao seu redor via Bluetooth LE, sem internet, rede móvel ou conta, no canal público #mesh ou em conversas privadas criptografadas de ponta a ponta. Ele é compatível com a rede mesh do BitChat, então conversa com os apps BitChat para Android e iOS. Pela internet, ele também entra em canais regionais do Nostr, que você escolhe num globo 3D dos relays.",
    ctaInstall: "Instalar",
    ctaSource: "Código-fonte",
    chipBle: "Mesh por Bluetooth LE",
    chipE2e: "Conversas privadas criptografadas de ponta a ponta",
    chipNostr: "Compatível com BitChat · Nostr",
    chipStack: "Núcleo em Rust · interface em PySide6",
    tabChannel: "Canal",
    tabGlobe: "Globo",
    tabSettings: "Configurações",
    zoomHint: "Clique para ampliar",
    featEyebrow: "O que ele faz",
    featTitle: "Converse com quem está ao seu redor, mesmo quando a rede cai",
    featSub: "Bluetooth para quem está por perto, Nostr para os canais regionais pela internet e uma interface nativa em Qt que segue o tema do seu Plasma.",
    f1Title: "Mesh por Bluetooth (#mesh)",
    f1Desc: "Chat público com todo mundo ao alcance do Bluetooth, e com quem está mais longe por meio de outros aparelhos BitChat que repassam as mensagens. Funciona sem internet, e as pessoas por perto aparecem num painel lateral.",
    f2Title: "Conversas Privadas",
    f2Desc: "Criptografadas de ponta a ponta: uma sessão Noise XX pelo Bluetooth e mensagens Nostr embrulhadas (NIP-17/NIP-44/NIP-59) pela internet, nos mesmos formatos dos apps BitChat.",
    f3Title: "Canais Regionais",
    f3Desc: "Canais geohash pelo Nostr: 2 letras são uma região grande, 4 um estado, 5 uma cidade, 6 um bairro. Dá para entrar como visitante (“teleportar”), e os outros veem que você não está fisicamente lá.",
    f4Title: "Globo dos Relays",
    f4Desc: "Um globo 3D com as regiões dos relays Nostr embutidos (Ctrl+G). Gire, aproxime, pesquise uma cidade, um país, um relay ou um geohash (a busca funciona sem internet) e entre no canal de qualquer região.",
    f5Title: "Fotos, Voz & Arquivos",
    f5Desc: "Anexe, arraste ou cole arquivos de até 2 MB. As fotos são reduzidas para 512 px e as mensagens de voz são gravadas em M4A/AAC (até 40 s), como no BitChat. Mídia só vai por Bluetooth, nunca pela internet.",
    f6Title: "Feito para o Plasma",
    f6Desc: "Segue o Breeze claro e escuro, mostra o estado do Bluetooth com um botão Ligar Bluetooth, notifica mensagens privadas e menções e tem ícone opcional na bandeja e a opção Iniciar com o sistema.",
    bcEyebrow: "Funciona com o BitChat",
    bcTitle: "Conversa com os apps BitChat para Android e iOS",
    bcSub: "O KChat implementa o protocolo mesh do BitChat e o uso que o BitChat faz do Nostr, então um notebook e um celular podem dividir o mesmo #mesh e os mesmos canais regionais.",
    b1Title: "O Que Passa",
    b1Desc: "Os apps BitChat de celular mostram fotos e áudios; outros arquivos só aparecem entre KChats. Eles aceitam até cerca de 112 KB em conversas privadas e 1 MB no #mesh; entre dois KChats, funciona até 2 MB de qualquer tipo.",
    b2Title: "Velocidade do Bluetooth",
    b2Desc: "A transferência chega a uns 20 KB/s no melhor caso: uma foto reduzida leva cerca de um segundo, e 2 MB, cerca de um minuto e meio.",
    b3Title: "Transparente com Perdas",
    b3Desc: "O protocolo BitChat não reenvia partes perdidas. Se uma parte do arquivo se perder, o KChat avisa que o arquivo ficou incompleto para você pedir o reenvio.",
    bcNote: "O KChat é uma implementação independente, feita para interoperabilidade. Ele não é afiliado ao projeto BitChat, nem endossado ou apoiado por ele; o nome é usado só para descrever a compatibilidade.",
    privEyebrow: "Privacidade e segurança",
    privTitle: "Sem conta, sem servidor próprio e claro sobre o que é público",
    p1Title: "Sem Conta, Sem Telemetria",
    p1Desc: "Sua identidade é uma chave aleatória criada na primeira execução e guardada em <code>~/.local/share/kchat</code>, que só você pode ler. Não há servidor próprio nem telemetria.",
    p2Title: "Mensagens Efêmeras",
    p2Desc: "Como no BitChat, as mensagens ficam só na memória enquanto o app está aberto e não são gravadas em disco. Os arquivos recebidos só são salvos de acordo com a sua configuração de Arquivos recebidos.",
    p3Title: "Conversas Privadas Criptografadas",
    p3Desc: "As conversas privadas são criptografadas de ponta a ponta (Noise pelo Bluetooth, NIP-44/NIP-59 pelo Nostr). Os relays ainda veem que mensagens criptografadas são trocadas, e quando.",
    p4Title: "Canais Públicos São Públicos",
    p4Desc: "Qualquer pessoa ao alcance do Bluetooth pode ler o #mesh, e qualquer pessoa nos mesmos relays pode ler um canal geohash. Cada canal geohash usa uma chave Nostr separada, derivada da sua identidade, então seus canais não ficam ligados por uma única chave pública.",
    p5Title: "Seu IP e o Tor",
    p5Desc: "Sem o Tor, os relays Nostr veem o seu endereço IP. Automático usa o Tor quando ele está rodando no computador; Sempre via Tor nunca se conecta à internet sem ele.",
    p6Title: "Diagnóstico Local",
    p6Desc: "O registro do Bluetooth anota o tamanho e o tipo dos pacotes, nunca o conteúdo, e fica no seu computador. Você pode bloquear pessoas, e a prova de trabalho (NIP-13) reduz o spam nos canais da internet.",
    tColWhat: "O que você envia",
    tColHow: "Por onde vai e quem pode ler",
    tRowMeshLabel: "Mensagens no #mesh",
    tRowMeshVal: "Bluetooth LE, repassadas por aparelhos BitChat próximos. Públicas: qualquer pessoa ao alcance pode ler. Não passam pela internet.",
    tRowBleDmLabel: "Conversa privada pelo Bluetooth",
    tRowBleDmVal: "Noise XX (Noise_XX_25519_ChaChaPoly_SHA256), criptografada de ponta a ponta. Só você e a outra pessoa podem ler.",
    tRowGeoLabel: "Mensagens em canais geohash",
    tRowGeoVal: "Internet, pelos relays Nostr. Públicas: qualquer pessoa nos mesmos relays pode ler, e os relays veem o seu IP, a menos que você use o Tor.",
    tRowNetDmLabel: "Conversa privada pela internet",
    tRowNetDmVal: "Mensagens Nostr embrulhadas (NIP-17/NIP-44/NIP-59), criptografadas de ponta a ponta. Os relays veem que mensagens criptografadas são trocadas, e quando.",
    tRowMediaLabel: "Fotos, voz e arquivos",
    tRowMediaVal: "Só por Bluetooth, nunca pela internet. No #mesh chegam a todos ao alcance; numa conversa privada, vão dentro da sessão Noise criptografada.",
    privNote: "Não dependa do KChat em emergências: as conexões por rádio e os relays podem perder ou atrasar mensagens.",
    termEyebrow: "Modo terminal",
    termTitle: "O mesmo chat via SSH ou numa máquina sem desktop",
    termSub: "A janela e o terminal usam o mesmo núcleo em Rust, os mesmos comandos e a mesma identidade.",
    w1Title: "No Terminal",
    w1Desc: "<code>kchat --no-ui</code> abre o chat no terminal, inclusive o globo desenhado em caracteres Braille. Sem tela gráfica, por exemplo via SSH, o <code>kchat</code> abre nele sozinho.",
    w2Title: "Teclado e Comandos",
    w2Desc: "Mensagens que começam com <code>/</code> são comandos, tanto na janela quanto no terminal: <code>/mesh</code>, <code>/j &lt;geohash&gt;</code>, <code>/tp</code>, <code>/dm</code>, <code>/nick</code>, <code>/relays</code>, <code>/tor</code>, <code>/block</code> e outros. O <code>F1</code> lista todos.",
    w3Title: "Resiliente",
    w3Desc: "A interface roda o núcleo em Rust como processo filho: se o núcleo parar, ele é reiniciado e as mensagens na tela continuam lá; se a interface fechar, o núcleo percebe e desliga o Bluetooth.",
    termDemo: "kchat                 # interface gráfica (ou o menu do Plasma)\nkchat --no-ui         # modo terminal\nkchat --no-ui 6g      # modo terminal, já no canal #6g\nkchat --probe         # diagnóstico: relays da internet e dispositivos Bluetooth\nkchat --help",
    termNote: "Só um KChat roda por vez (janela ou terminal), porque os dois usariam o mesmo adaptador Bluetooth.",
    compatEyebrow: "Requisitos",
    compatTitle: "Um app Qt 6 para Linux, em casa no Plasma 6",
    cColComponent: "Requisito",
    cColDetails: "Suporte",
    cRowDeskLabel: "Desktop",
    cRowDeskVal: "O KDE Plasma 6 é recomendado. O KChat é um app Qt 6 e também roda em outros desktops; o modo terminal nem precisa de desktop.",
    cRowDistroLabel: "Distribuições",
    cRowDistroVal: "O instalador mostra o comando de pacotes exato para Arch Linux, CachyOS, EndeavourOS, Manjaro, Debian, Ubuntu, Fedora e openSUSE.",
    cRowBuildLabel: "Para compilar",
    cRowBuildVal: "Rust 1.89 ou mais novo, um compilador C, o <code>pkg-config</code> e os arquivos de desenvolvimento do D-Bus. Se a sua distribuição traz um Rust mais antigo (comum no Debian e nas versões LTS do Ubuntu), use o <a href=\"https://rustup.rs\" target=\"_blank\" rel=\"noopener noreferrer\">rustup</a>.",
    cRowRunLabel: "Para rodar",
    cRowRunVal: "Python 3 com PySide6 e o BlueZ com o serviço <code>bluetooth</code> ativo. Opcional: Qt Multimedia (mensagens de voz) e <code>notify-send</code>.",
    cRowNetLabel: "Rede",
    cRowNetVal: "Um adaptador Bluetooth LE para o #mesh e as conversas privadas por perto. A internet é opcional, só para os canais do Nostr; o Tor também é opcional.",
    cRowLangLabel: "Idioma",
    cRowLangVal: "Inglês e português do Brasil, seguindo o idioma do sistema. Use <code>KCHAT_LANG=en</code> ou <code>KCHAT_LANG=pt_BR</code> para escolher outro.",
    cRowLicLabel: "Licença",
    cRowLicVal: "Proprietária, de download e uso gratuitos: qualquer pessoa, inclusive empresas, pode instalá-lo em quantos computadores quiser. Redistribuir, vender ou modificar depende de autorização por escrito. Veja a <a href=\"https://github.com/MarleyS439/kchat/blob/main/LICENSE\" target=\"_blank\" rel=\"noopener noreferrer\">LICENSE</a>; os componentes de terceiros mantêm as próprias licenças (<a href=\"https://github.com/MarleyS439/kchat/blob/main/THIRD-PARTY-NOTICES.md\" target=\"_blank\" rel=\"noopener noreferrer\">avisos</a>).",
    instEyebrow: "Instalação",
    instTitle: "Uma linha, sem sudo, em ~/.local",
    instSub: "O instalador mostra o que vai fazer e pergunta antes. Ele compila o núcleo em Rust e instala o aplicativo, o lançador kchat, o atalho no menu, os ícones e as traduções. Ele nunca roda sudo: se faltar algum pacote do sistema, mostra o comando exato para a sua distribuição e para.",
    tabScript: "Script de instalação",
    tabOptions: "Opções",
    tabSource: "Pelo código",
    tabDeps: "Pacotes do sistema",
    scriptTitle: "Instalar com curl",
    scriptNote: "Compila o núcleo em Rust (Rust 1.89 ou mais novo). Para atualizar, rode o mesmo comando de novo.",
    btnReadScript: "Ler o script",
    optTitle: "Opções do instalador",
    optNote: "Num pipe, coloque-as depois de <code>bash -s --</code>. <code>--dry-run</code> mostra o que seria feito, <code>--yes</code> pula a confirmação, <code>--prefix PASTA</code> instala em PASTA em vez de <code>~/.local</code> e <code>--uninstall</code> remove o KChat, mas mantém sua identidade, configurações e arquivos recebidos.",
    optDry: "Ver o que seria feito, sem mudar nada",
    optUninstall: "Desinstalar",
    optData: "Para apagar também os seus dados, remova <code>~/.local/share/kchat</code> (identidade e configurações), <code>~/.config/KChat</code> (configurações da janela), <code>~/.local/state/kchat</code> (registros) e, se quiser, <code>~/Downloads/KChat</code>.",
    sourceTitle: "Pelo repositório",
    sourceNote: "O mesmo instalador, a partir de um clone que você pode ler antes. A licença permite compilar e instalar o código-fonte oficial, sem alterações, para uso próprio.",
    sourceManual: "Ou compile e rode manualmente, a partir do clone",
    depsTitle: "Pacotes do sistema",
    depsNote: "O instalador avisa o que falta; estas são as listas completas. Depois, ative o Bluetooth com <code>sudo systemctl enable --now bluetooth</code>.",
    btnCopy: "Copiar",
    footLicense: "Proprietário, de download e uso gratuitos",
    footRepo: "Repositório",
    footLicenseLink: "Licença",
    footNotices: "Avisos de terceiros",
    footApps: "Todos os apps",
    footNote: "O KChat é um projeto independente, não feito pelo KDE, e não é afiliado ao projeto BitChat. KDE® e Plasma® são marcas registradas da KDE e.V."
  };

  // Snapshot of the English texts that ship in the markup.
  const en = {};
  document.querySelectorAll("[data-i18n]").forEach((el) => {
    en[el.getAttribute("data-i18n")] = el.textContent.trim();
  });
  document.querySelectorAll("[data-i18n-html]").forEach((el) => {
    en[el.getAttribute("data-i18n-html")] = el.innerHTML.trim();
  });
  const strings = { en: en, pt: pt };

  let currentLang = "en";
  let currentScreen = "chat";

  function resolvedDark() {
    const mode = root.getAttribute("data-theme");
    if (mode === "dark") return true;
    if (mode === "light") return false;
    return window.matchMedia && window.matchMedia("(prefers-color-scheme: dark)").matches;
  }

  function shotSrc(name) {
    return "screenshots/" + name + (resolvedDark() ? "-dark" : "") + ".png";
  }

  function syncShots() {
    document.querySelectorAll("img[data-shot]").forEach((img) => {
      const src = shotSrc(img.getAttribute("data-shot"));
      if (img.getAttribute("src") !== src) img.setAttribute("src", src);
    });
    previewImg.alt = extra[currentLang].shots[currentScreen] || "";
  }

  function syncThemeUI() {
    const isDark = resolvedDark();
    sunIcon.style.display = isDark ? "block" : "none";
    moonIcon.style.display = isDark ? "none" : "block";
    themeLabel.textContent = isDark ? extra[currentLang].themeLight : extra[currentLang].themeDark;
    syncShots();
  }

  function applyLang(lang) {
    currentLang = lang;
    root.setAttribute("data-lang", lang);
    root.lang = lang === "pt" ? "pt-BR" : "en";
    langLabel.textContent = lang === "pt" ? "EN" : "PT";
    const dict = strings[lang];
    document.querySelectorAll("[data-i18n]").forEach((el) => {
      const key = el.getAttribute("data-i18n");
      if (dict[key] !== undefined) el.textContent = dict[key];
    });
    document.querySelectorAll("[data-i18n-html]").forEach((el) => {
      const key = el.getAttribute("data-i18n-html");
      if (dict[key] !== undefined) el.innerHTML = dict[key];
    });
    syncThemeUI();
  }

  themeBtn.addEventListener("click", () => {
    root.setAttribute("data-theme", resolvedDark() ? "light" : "dark");
    syncThemeUI();
  });

  if (window.matchMedia) {
    window.matchMedia("(prefers-color-scheme: dark)").addEventListener("change", syncThemeUI);
  }

  langBtn.addEventListener("click", () => {
    applyLang(currentLang === "pt" ? "en" : "pt");
  });

  document.querySelectorAll(".win-tab").forEach((btn) => {
    btn.addEventListener("click", () => {
      currentScreen = btn.getAttribute("data-screen");
      document.querySelectorAll(".win-tab").forEach((b) => {
        const active = b === btn;
        b.classList.toggle("active", active);
        b.setAttribute("aria-selected", active ? "true" : "false");
      });
      previewImg.setAttribute("data-shot", currentScreen);
      syncShots();
    });
  });

  document.querySelectorAll(".inst-tab").forEach((btn) => {
    btn.addEventListener("click", () => {
      const target = btn.getAttribute("data-install");
      document.querySelectorAll(".inst-tab").forEach((b) => {
        const active = b === btn;
        b.classList.toggle("active", active);
        b.setAttribute("aria-selected", active ? "true" : "false");
      });
      document.querySelectorAll(".install-pane").forEach((pane) => {
        pane.classList.toggle("active", pane.id === "pane-" + target);
      });
    });
  });

  document.querySelectorAll(".copy-btn").forEach((btn) => {
    btn.addEventListener("click", async () => {
      const codeEl = document.getElementById(btn.getAttribute("data-copy"));
      if (!codeEl) return;
      try {
        await navigator.clipboard.writeText(codeEl.textContent.trim());
        btn.textContent = extra[currentLang].btnCopied;
        setTimeout(() => {
          btn.textContent = strings[currentLang].btnCopy;
        }, 1600);
      } catch (_) {}
    });
  });

  document.querySelectorAll(".viewport-zoom").forEach((btn) => {
    btn.addEventListener("click", () => {
      const img = btn.querySelector("img");
      lightboxImg.src = img.src;
      lightboxImg.alt = img.alt;
      lightbox.hidden = false;
    });
  });

  lightboxClose.addEventListener("click", () => {
    lightbox.hidden = true;
  });

  lightbox.addEventListener("click", (e) => {
    if (e.target === lightbox) lightbox.hidden = true;
  });

  document.addEventListener("keydown", (e) => {
    if (e.key === "Escape" && !lightbox.hidden) lightbox.hidden = true;
  });

  const preferred = (navigator.languages && navigator.languages[0]) || navigator.language || "en";
  applyLang(preferred.toLowerCase().startsWith("pt") ? "pt" : "en");
})();
