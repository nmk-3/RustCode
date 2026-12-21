# Russian Language Pack / Русский языковой пакет

## English

RustCode selects the display language automatically by default. Permission prompts remain in English. This plugin adds a Russian translation of the UI (menus, commands, settings, dialogs, messages). It runs no code and needs no permissions.

### Install

1. Put this folder (`russian-language-pack`) in RustCode's `plugins` folder, or use `Plugins: Install from Folder…` in the Command Palette and pick this folder. It is also included in the distribution's `plugins` folder.
2. Run `Plugins: Reload` (or restart RustCode).

### Select the language

- Command Palette (`Ctrl+Shift+P`) → `Preferences: Configure Display Language` → `Русский`.
- Or open Settings → `Display Language`.
- Choose `English` to go back. The choice is saved as `"display_language": "en"` in `settings.json`.
- With `Automatic`, RustCode uses an installed language pack that matches your system language.

### How it was made

`i18n/ru.json` is a flat JSON object `{ "English text": "Russian translation" }` that covers every key listed in `docs/i18n-keys.json`. The terminology follows the Russian version of VS Code (for example "Проводник", "Расширения", "Проблемы", "Терминал", "Палитра команд", "Параметры", "Система управления версиями", "Зафиксировать", "Извлечь", "Отправить"). Placeholders such as `{name}` and `{count}` are kept exactly as in the keys. Names like RustCode, Rhai, Cargo, Git and PLUGINS.md stay untranslated.

The short marker words (`cannot`, `could not`, `failed`, `error`, `not found`, ...) are translated to word stems that occur in the Russian messages (for example `шибк` matches both "ошибка" and "Ошибка"), because RustCode uses them to pick the notification icon. The permission prompts always stay in English by design (`i18n::LOCKED_KEYS`).

To improve the translation, edit `i18n/ru.json` and run `Plugins: Reload`.

## Русский

По умолчанию RustCode выбирает язык интерфейса автоматически. Этот плагин переводит интерфейс на русский; запросы разрешений остаются на английском. Он не выполняет код и не требует разрешений.

### Установка

1. Поместите эту папку (`russian-language-pack`) в папку `plugins` RustCode или выберите в палитре команд `Plugins: Install from Folder…` и укажите эту папку. В папке `plugins` дистрибутива она уже есть.
2. Выполните `Plugins: Reload` или перезапустите RustCode.

### Выбор языка

- Палитра команд (`Ctrl+Shift+P`) → `Preferences: Configure Display Language` → `Русский`.
- Либо откройте «Параметры» → `Display Language`.
- Чтобы вернуться к английскому, выберите `English`. Выбор сохраняется в `settings.json` как `"display_language": "en"`.
- В режиме `Automatic` RustCode использует установленный языковой пакет, соответствующий языку системы.

### Как это сделано

`i18n/ru.json` — плоский JSON-объект `{ "английский текст": "русский перевод" }`, покрывающий все ключи из `docs/i18n-keys.json`. Терминология соответствует русской версии VS Code («Проводник», «Расширения», «Проблемы», «Терминал», «Палитра команд», «Параметры», «Система управления версиями», «Зафиксировать», «Извлечь», «Отправить»). Заполнители вроде `{name}` и `{count}` сохранены точно как в ключах. RustCode, Rhai, Cargo, Git и PLUGINS.md не переводятся.

Короткие служебные слова (`cannot`, `could not`, `failed`, `error`, `not found` и т. д.) переведены основами слов, встречающимися в русских сообщениях (например, `шибк` подходит и к «ошибка», и к «Ошибка»): по ним RustCode выбирает значок уведомления. Запросы разрешений всегда остаются на английском (`i18n::LOCKED_KEYS`).

Чтобы улучшить перевод, отредактируйте `i18n/ru.json` и выполните `Plugins: Reload`.
