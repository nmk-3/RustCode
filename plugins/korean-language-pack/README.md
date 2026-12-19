# Korean Language Pack / 한국어 언어 팩

## English

A translation-only plugin that shows RustCode in Korean. It runs no code and needs no permissions or approval.

### How to enable

1. Make sure this folder (`korean-language-pack`) is inside RustCode's `plugins` folder (or use "Plugins: Install from Folder…").
2. Run "Preferences: Configure Display Language" from the Command Palette, or open Settings and change "Display Language".
3. Choose "한국어". "Automatic" also picks it when the system language is Korean and the pack is installed.

If the pack is not installed, RustCode falls back to English.

### How it was made

- `i18n/ko.json` is a flat `{"English source string": "translation"}` object. The keys are the English strings used in the code; the full list is `docs/i18n-keys.json`.
- Placeholders such as `{name}` and `{count}` are kept exactly as in the key.
- Wording follows VS Code's Korean terminology (polite 합니다/하세요 style): 탐색기, 소스 제어, 확장, 문제, 터미널, 명령 팔레트, 설정, 작업 영역.
- Security-sensitive strings (permission and trust dialogs) are locked in RustCode and cannot be translated by a pack, so the pack leaves them out.
- The pack was checked against the key list: no missing keys, no extra keys, no placeholder mismatches.

## 한국어

RustCode의 표시 언어를 한국어로 바꾸는, 번역만 담은 플러그인입니다. 코드를 실행하지 않으므로 권한이나 승인이 필요 없습니다.

### 사용 방법

1. 이 폴더(`korean-language-pack`)를 RustCode의 `plugins` 폴더에 넣습니다(또는 "플러그인: 폴더에서 설치…" 사용).
2. 명령 팔레트에서 "기본 설정: 표시 언어 구성"을 실행하거나, 설정에서 "표시 언어"를 변경합니다.
3. "한국어"를 선택합니다. 시스템 언어가 한국어이고 이 팩이 설치되어 있으면 "자동"에서도 선택됩니다.

팩이 설치되어 있지 않으면 영어로 표시됩니다.

### 만든 방법

- `i18n/ko.json`은 `{"영어 원문": "번역"}` 형태의 단순한 JSON 객체입니다. 키는 코드에서 쓰는 영어 문자열이며, 전체 목록은 `docs/i18n-keys.json`에 있습니다.
- `{name}`, `{count}` 같은 자리 표시자는 원문과 똑같이 유지했습니다.
- 용어는 VS Code 한국어판을 따르고 합니다/하세요체를 사용했습니다.
- 권한·신뢰 대화 상자처럼 보안에 관련된 문자열은 RustCode에서 잠겨 있어 팩으로 번역할 수 없으므로 포함하지 않았습니다.
- 키 목록과 대조하여 누락, 초과, 자리 표시자 불일치가 없음을 확인했습니다.
