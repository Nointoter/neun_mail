# NEUN Mail — статус

Обновлено: 2026-12-25 около 20:45 +05:00 (Asia/Yekaterinburg).

## Кратко

MVP собран: Leptos-интерфейс написан и встроен в Tauri, Windows release и
установщики готовы, универсальный debug APK для Android собран и установлен на
realme RMX3472. На Windows пройден UI smoke на втором мониторе; на Android
WebView-страница загружена и проверена через debug DevTools, но экран телефона
оставался заблокирован, поэтому ручной визуальный smoke на устройстве не
выполнен. Живые IMAP/SMTP, сохранение паролей в keyring и полный сценарий
работы с настоящим ящиком не проверялись.

## Проверки

### Тесты и сборка

- `cargo test -p neun-mail --quiet` — **29 passed, 0 failed** (повторно после
  финальных правок UI, 25.12.2026 ~20:41 +05). Это unit-тесты Rust-бэкенда;
  UI-автотестов нет. Есть 8 предупреждений Rust (deprecated/unused) и
  3 `unused_parens` в WASM-пакете — не ошибки.
- `cargo tauri build` — **exit 0**, release-окно и установщики собраны
  (Windows, ~20:37 +05).
- `cargo tauri android build --debug --apk` — **exit 0**, APK пересобран с
  финальными CSP/UI-правками (~20:39 +05).
- `trunk build` входит в обе Tauri-сборки и проходит; отдельный повторный запуск
  после последних правок не делался. В `index.html` стоит `data-wasm-opt="0"`:
  wasm-opt из Trunk 0.21.14 не принимает вывод Rust 1.100 (bulk-memory и др.).

### Windows: UI smoke на втором мониторе

Окна debug- и release-приложения были перемещены на DISPLAY2 и развёрнуты:
`bounds={x:0,y:1080,width:1920,height:1040}`. Проверено на debug-сборке с
remote debugging и продублировано через UI Automation на release-сборке:

- onboarding «Почта без лишнего шума» отрисовывается, кириллица и вёрстка видны;
- «Добавить аккаунт» открывает модальное окно «Настройки аккаунта» с полями
  имени, адреса, IMAP/SMTP, портов, защиты, логина и пароля;
- `Escape` закрывает модалку; переключатель темы меняет `data-theme` на
  `documentElement` и `.app`, тема сохраняется в `localStorage` и переживает
  перезапуск/пересборку;
- release-приложение запускалось, показывало онбординг, открывало/закрывало
  модалку и переключало тему, после чего окно было закрыто.

Скриншоты (WebView debug-сборки, без элементов рабочего стола):
`reports/windows-smoke-onboarding.png`,
`reports/windows-smoke-light.png`,
`reports/windows-smoke-account-modal.png`.

### Android: realme RMX3472, Android 14 (`fae628fb`)

- `adb install -r -t` универсального APK — **Success**.
- `am start -n ru.neun.mail/.MainActivity` запустил процесс (PID 24080 на момент
  проверки); WebView создан, `logcat` не содержит `FATAL EXCEPTION` и ошибок CSP.
- Телефон был на экране блокировки (`NotificationShade` в фокусе), поэтому
  физический экран/ручной ввод не проверялись. Через adb-forward
  `webview_devtools_remote_24080` открыт DevTools-таргет debug-WebView:
  `title="NEUN Mail"`, `readyState=complete`, онбординг отрисован, ширина
  viewport 360 CSS px; модалка аккаунта открывается программным click, её
  ширина 360 px, закрывается; тема переключается light→dark→light. После
  `Page.reload` DOM снова загружен, кроме двух предупреждений WebView об
  `integrity` для preload, событий-ошибок нет. Скриншоты WebView:
  `reports/android-smoke-onboarding.png`,
  `reports/android-smoke-account-modal.png`.
- APK: `src-tauri/gen/android/app/build/outputs/apk/universal/debug/app-universal-debug.apk`
  (788 001 906 байт, все 4 ABI, debug). Он установлен и остаётся на телефоне;
  приложение было запущено поверх/под lockscreen. Android release APK/AAB с
  подписью не собирался.

## Найденные и исправленные проблемы

- **Пустой экран release-сборки.** CSP не разрешал `WebAssembly.instantiateStreaming`;
  Tauri не добавлял `'unsafe-eval'`. В `src-tauri/tauri.conf.json` добавлено
  `script-src 'self' 'wasm-unsafe-eval'` (без `'unsafe-eval'`). После фикса
  WASM загружается и на Windows, и на Android.
- **Реактивные data-атрибуты.** В Leptos 0.8.20 запись `attr:data-view=…`
  отрисовалась как буквальный атрибут `attr:data-view`. Заменено на
  `data-view=move || ui.view.get()` / `data-theme=…`; проверено, что в DOM
  появляются настоящие `data-view` и `data-theme` (нужно для мобильных
  медиазапросов одной панели).
- **wasm-opt.** Отключён в `index.html` (`data-wasm-opt="0"`), чтобы Trunk
  0.21.14 не падал на wasm-validator.
- **Android-сборка и зависший stdout.** Gradle-демоны наследуют stdout, поэтому
  пайп PowerShell мог не закрываться после уже написанного APK; финальная
  сборка запускалась с перенаправлением вывода в файл и завершилась exit 0.
  Это особенность окружения, не ошибка приложения.

## Артефакты

Из корня `E:\neun\neun_mail`:

- `target\release\neun-mail.exe` — 14 238 720 байт;
- `target\release\bundle\msi\NEUN Mail_0.1.0_x64_en-US.msi` — 5 488 640 байт;
- `target\release\bundle\nsis\NEUN Mail_0.1.0_x64-setup.exe` — 4 020 757 байт;
- Android APK — путь и размер выше.

Артефакты сборки, APK и `target/` не коммитятся (`.gitignore`). Исходники
`src-tauri/gen/android` и Gradle wrapper, напротив, в репозитории.

## Что осталось / ограничения

- Проверить живой IMAP/SMTP на своём тестовом ящике (пользователь упоминал
  настроенную в Thunderbird почту); пароли и настройки из Thunderbird не
  извлекались и не использовались. После этого проверить сохранение/чтение
  пароля в Windows Credential Manager и Android Keystore, реальную отправку,
  вложения, ответы/пересылку, синхронизацию и отображение настоящих писем.
- Разблокировать телефон и пройти ручной Android smoke (онбординг, модалка,
  темы, клавиатура/скролл); сейчас это проверено через WebView DevTools, а не
  глазами на дисплее.
- Подписать Android release и, при необходимости, уменьшить размер APK
  (debug universal содержит все ABI и отладочную информацию).
- Нет UI-автотестов, фоновой синхронизации/IDLE, офлайн-очереди действий,
  OAuth2/Gmail API, Exchange, PGP/S/MIME, календаря, контактов, уведомлений,
  AI и синхронизации устройств. Черновики только локальные; поиск — по
  локальному кэшу; вложения — до 25 МБ/файл и 40 МБ суммарно; Sent APPEND
  best-effort. Внешние HTTP-изображения блокируются и после разрешения.

## Control plane

Проект `project:mail_client`, статус `active`. Итог и следующий шаг записаны в
`note:mail_client_handoff_20261225` и `note:mail_client_result_20261225`.
Журнал делегаций — `reports/delegations.log` (метки времени ранних делегаций
приблизительные, восстановлены при checkpoint).
