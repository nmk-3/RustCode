# Spanish Language Pack / Paquete de idioma español

## English

Spanish (`es`) display language for RustCode. It is a translation-only plugin: it runs no code and needs no permissions.

- Enable: install the plugin (Extensions > Install from Folder), then run **Preferences: Configure Display Language** and choose "Español". With the default "Automatic" setting it is picked up when the OS language is Spanish.
- How it was made: `i18n/es.json` maps every English source string (the keys, listed in `docs/i18n-keys.json`) to its translation. Placeholders such as `{name}` and `{count}` are kept as in the key. Terminology follows the Spanish VS Code translation.
- Missing keys fall back to English.

## Español

Idioma de visualización español (`es`) para RustCode. Es un complemento solo de traducciones: no ejecuta código y no necesita permisos.

- Cómo activarlo: instala el complemento (Extensiones > Instalar desde carpeta), ejecuta **Preferencias: Configurar idioma de visualización** y elige "Español". Con el valor predeterminado "Automático" se usa cuando el idioma del sistema es español.
- Cómo se creó: `i18n/es.json` asigna a cada texto original en inglés (las claves, listadas en `docs/i18n-keys.json`) su traducción. Los marcadores como `{name}` y `{count}` se conservan tal como están en la clave. La terminología sigue la traducción al español de VS Code.
- Las claves que falten se muestran en inglés.
