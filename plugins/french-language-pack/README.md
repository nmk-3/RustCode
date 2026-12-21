# French Language Pack / Pack de langue français

## English

RustCode selects the display language automatically by default. Permission prompts remain in English. This plugin adds a French translation of the UI (menus, commands, settings, dialogs, messages), following the terminology of the French version of VS Code. It runs no code and needs no permissions.

### Enable

1. Put this folder (`french-language-pack`) in RustCode's `plugins` folder, or run `Plugins: Install from Folder…` in the Command Palette and pick this folder.
2. Run `Plugins: Reload` (or restart RustCode).
3. Command Palette (`Ctrl+Shift+P`) -> `Preferences: Configure Display Language` -> `Français`. Or open Settings -> `Display Language`.
4. Choose `English` to go back. The choice is saved as `"display_language": "en"` in `settings.json`.

### How it was made

`i18n/fr.json` is a flat `{ "English text": "Translation" }` object. The keys are the English strings of the UI, taken from `docs/i18n-keys.json`; every translatable key is present. Placeholders such as `{name}` and `{count}` are kept exactly. The permission and "trust this folder" prompts always stay in English by design and are not in the file. The words `cannot`, `could not`, `failed`, `error`, `not found`, `unknown`, `invalid`, `no such`, `there is no`, `truncated`, `stopped`, `aborted`, `warning`, `please` and `first` are used to choose the icon of notifications; here they hold the word fragments that the French messages use ("mpossible" matches "Impossible" and "impossible", and so on). The pack was checked with `i18n::audit` (no missing keys, no extra keys, no placeholder mismatch).

## Français

Par défaut, RustCode choisit automatiquement la langue d’affichage. Ce plug-in traduit l’interface en français en suivant la terminologie de VS Code ; les demandes d’autorisation restent en anglais. Il n'exécute aucun code et ne demande aucune permission.

### Activation

1. Placez ce dossier (`french-language-pack`) dans le dossier `plugins` de RustCode, ou exécutez « Plugins : installer depuis un dossier… » (`Plugins: Install from Folder…`) dans la palette de commandes et choisissez ce dossier.
2. Exécutez « Plugins : recharger » (`Plugins: Reload`) ou redémarrez RustCode.
3. Palette de commandes (`Ctrl+Maj+P`) -> « Préférences : configurer la langue d'affichage » -> `Français`. Ou ouvrez les paramètres -> « Langue d'affichage ».
4. Choisissez `English` pour revenir à l'anglais. Le choix est enregistré sous la forme `"display_language": "en"` dans `settings.json`.

### Fabrication

`i18n/fr.json` est un objet JSON plat `{ "texte anglais": "traduction" }`. Les clés sont les textes anglais de l'interface, tirés de `docs/i18n-keys.json` ; toutes les clés traduisibles sont présentes. Les variables comme `{name}` et `{count}` sont conservées à l'identique. Les invites de permission et d'approbation de dossier restent toujours en anglais par conception et ne figurent pas dans le fichier. Les mots-clés `cannot`, `failed`, `error`, etc. servent à choisir l'icône des notifications ; ils contiennent ici des fragments de mots présents dans les messages français.
