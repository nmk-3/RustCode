# Portuguese (Brazil) Language Pack / Português (Brasil)

## English

Displays RustCode in Brazilian Portuguese (`pt-BR`). It is a translation-only plugin: it runs no code and needs no permissions or approval.

### How to enable

1. Put this folder in RustCode's `plugins` folder (or use "Plugins: Install from Folder…").
2. Open the Command Palette and run "Preferences: Configure Display Language" (or choose it in Settings > Display Language).
3. Select "Português (Brasil)".

With the default "Automatic" setting this pack is used when the OS language is Portuguese, or when it is the only language pack installed.

### How it was made

`i18n/pt-BR.json` is a flat object whose keys are the English source strings of the UI (the full list is `docs/i18n-keys.json`) and whose values are the translations. Placeholders such as `{name}` and `{count}` are kept exactly as in the key. Terminology follows Visual Studio Code's Brazilian Portuguese localization (Explorador, Controle do Código-Fonte, Extensões, Problemas, Paleta de Comandos...). Git terms such as commit, branch, push, pull, fetch and stash are kept as commonly used by Brazilian developers. Names such as RustCode, Rhai, PLUGINS.md, Cargo and Git are not translated.

## Português (Brasil)

Exibe o RustCode em português do Brasil (`pt-BR`). É um plugin só de traduções: não executa código e não precisa de permissões nem de aprovação.

### Como ativar

1. Coloque esta pasta na pasta `plugins` do RustCode (ou use "Plugins: Instalar a partir de Pasta…").
2. Abra a Paleta de Comandos e execute "Preferências: Configurar Idioma de Exibição" (ou escolha em Configurações > Idioma de Exibição).
3. Selecione "Português (Brasil)".

Com a opção padrão "Automático", este pacote é usado quando o idioma do sistema é o português ou quando é o único pacote de idioma instalado.

### Como foi feito

`i18n/pt-BR.json` é um objeto simples cujas chaves são os textos originais em inglês da interface (a lista completa está em `docs/i18n-keys.json`) e cujos valores são as traduções. Campos como `{name}` e `{count}` são mantidos exatamente como na chave. A terminologia segue a localização em português do Brasil do Visual Studio Code (Explorador, Controle do Código-Fonte, Extensões, Problemas, Paleta de Comandos...). Termos do Git como commit, branch, push, pull, fetch e stash foram mantidos como os desenvolvedores brasileiros costumam usar. Nomes como RustCode, Rhai, PLUGINS.md, Cargo e Git não são traduzidos.
