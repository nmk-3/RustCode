# German Language Pack / Deutsch

## English

RustCode selects the display language automatically by default. Permission prompts remain in English. This plugin adds a German translation of the UI (menus, commands, settings, dialogs, messages). It runs no code and needs no permissions.

### Enable

1. Put this folder (`german-language-pack`) in RustCode's `plugins` folder, or use `Plugins: Install from Folder…` in the Command Palette and pick this folder. It is also included in the distribution's `plugins` folder.
2. Run `Plugins: Reload` (or restart RustCode).
3. Open the Command Palette (`Ctrl+Shift+P`) -> `Preferences: Configure Display Language` -> `Deutsch`. Or open Settings -> `Display Language`.
4. Choose `English` to go back. The choice is saved as `"display_language": "en"` in `settings.json`.

### How it was made

`i18n/de.json` is a flat JSON object `{ "English text": "German text" }` whose keys are the English strings of the UI (see `docs/i18n-keys.json`). Terminology follows the German VS Code (Explorer, Quellcodeverwaltung, Erweiterungen, Probleme, Befehlspalette, ...). Git terms such as Commit, Push, Pull, Stage and Branch are kept as in VS Code. Placeholders such as `{name}` are kept exactly. The permission and trust prompts are locked to English by RustCode (`i18n::LOCKED_KEYS`) and are intentionally not included. See section 14 of `PLUGINS.md` for how to write your own language pack.

## Deutsch

RustCode wählt die Anzeigesprache standardmäßig automatisch. Dieses Plugin übersetzt die Oberfläche ins Deutsche; Berechtigungsabfragen bleiben auf Englisch. Es führt keinen Code aus und braucht keine Berechtigungen.

### Aktivieren

1. Legen Sie diesen Ordner (`german-language-pack`) in den `plugins`-Ordner von RustCode oder verwenden Sie in der Befehlspalette `Plugins: Aus Ordner installieren…`. Er liegt auch im `plugins`-Ordner der Distribution.
2. Führen Sie `Plugins: Neu laden` aus (oder starten Sie RustCode neu).
3. Befehlspalette (`Ctrl+Shift+P`) -> `Einstellungen: Anzeigesprache konfigurieren` -> `Deutsch`. Oder: Einstellungen -> `Anzeigesprache`.
4. Wählen Sie `English`, um zurückzuwechseln. Die Auswahl wird als `"display_language": "en"` in `settings.json` gespeichert.

### Entstehung

Die Begriffe orientieren sich am deutschen VS Code (Explorer, Quellcodeverwaltung, Erweiterungen, Probleme, Befehlspalette, ...). Git-Begriffe wie Commit, Push, Pull, Stage und Branch bleiben wie in VS Code. Platzhalter wie `{name}` bleiben unverändert. Die Berechtigungs- und Vertrauensdialoge bleiben aus Sicherheitsgründen immer Englisch und sind absichtlich nicht enthalten.
